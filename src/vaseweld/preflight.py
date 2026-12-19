"""Refuse a plate `auto` cannot weld before spending two slices on it.

`compat.check_compatible` catches the same plates after slicing, from the G-code.
This looks at the project instead, so a two-object plate costs a message rather
than two full slicing runs.

It is a fast fail, not a second validator: a plate that gets past here can still
be refused later. Regions created by modifier volumes or per-volume print
settings are not modelled, only object count, instance count and per-volume
extruder assignment.
"""

from __future__ import annotations

import io
import re
import xml.etree.ElementTree as ET
import zipfile
import zlib
from dataclasses import dataclass
from pathlib import Path

from .compat import SINGLE_MATERIAL_MSG, SINGLE_OBJECT_MSG
from .threemf import MAX_CONFIG_BYTES, ORCA_MODEL_CONFIG, ThreemfError, read_zip_member_bytes

MODEL_CONFIG = "Metadata/Slic3r_PE_model.config"
MODEL_FILE = "3D/3dmodel.model"
_CHUNK = 1 << 20

_OBJECT = re.compile(r'<object\b[^>]*\bid="(\d+)"[^>]*\binstances_count="(\d+)"')
_BUILD_ITEM = re.compile(r'<item\b[^>]*?\bobjectid="(\d+)"[^>]*>')
_UNPRINTABLE = re.compile(r'\bprintable="0"')
_OBJECT_BLOCK = re.compile(r"<object\b.*?(?=<object\b|\Z)", re.S)
_VOLUME_BLOCK = re.compile(r"<volume\b.*?</volume>", re.S)
_EXTRUDER = re.compile(r'<metadata\b[^>]*\bkey="extruder"[^>]*\bvalue="(\d+)"')
_VOLUME_TYPE = re.compile(r'<metadata\b[^>]*\bkey="volume_type"[^>]*\bvalue="(\w+)"')


class PreflightError(Exception):
    """The project cannot be welded. The message says which rule it broke."""


@dataclass(frozen=True)
class Plate:
    """What the project says about the plate, before anything is sliced."""

    path: Path
    objects: int
    instances: int
    extruders: frozenset[int]
    inspected: bool
    plate_id: int | None = None

    def describe(self) -> str:
        if not self.inspected:
            return f"{self.path.name}: single mesh"
        noun = "object" if self.objects == 1 else "objects"
        copies = "" if self.instances == self.objects else f", {self.instances} instances"
        plate_note = f" (plate {self.plate_id})" if self.plate_id is not None else ""
        return f"{self.path.name}: {self.objects} {noun}{copies}{plate_note}"


def _meta_map(element: ET.Element) -> dict[str, str]:
    return {
        meta.attrib["key"]: meta.attrib.get("value", "")
        for meta in element.findall("metadata")
        if "key" in meta.attrib
    }


def _parse_int(value: str | None, default: int = 0) -> int:
    try:
        return int(value or "")
    except ValueError:
        return default


def _inspect_orca_model_config(
    path: Path, config_xml: str, model_build: str, *, plate: int | None
) -> Plate:
    """Inspect OrcaSlicer / BambuStudio ``Metadata/model_settings.config``."""
    try:
        root = ET.fromstring(config_xml)
    except ET.ParseError as exc:
        raise PreflightError(
            f"{path.name}: not a readable 3MF (malformed {ORCA_MODEL_CONFIG}: {exc})"
        ) from exc

    object_extruders: dict[str, set[int]] = {}
    for obj in root.findall("object"):
        obj_id = obj.get("id", "")
        if not obj_id:
            continue
        default_ext = _parse_int(_meta_map(obj).get("extruder")) or 1
        parts = obj.findall("part")
        if not parts:
            object_extruders[obj_id] = {default_ext}
            continue
        used: set[int] = set()
        for part in parts:
            subtype = part.get("subtype", "normal_part")
            if subtype != "normal_part":
                continue
            ext = _parse_int(_meta_map(part).get("extruder")) or default_ext
            used.add(ext)
        object_extruders[obj_id] = used or {default_ext}

    plates_xml = root.findall("plate")
    if plates_xml:
        by_plate: dict[int, list[str]] = {}
        for idx, plate_elem in enumerate(plates_xml, start=1):
            plater_id = _parse_int(_meta_map(plate_elem).get("plater_id"), default=idx)
            obj_ids: list[str] = []
            for inst in plate_elem.findall("model_instance"):
                inst_meta = _meta_map(inst)
                obj_id = inst_meta.get("object_id", "")
                if obj_id:
                    obj_ids.append(obj_id)
            by_plate[plater_id] = obj_ids

        if plate is not None:
            if plate not in by_plate:
                available = ", ".join(str(n) for n in sorted(by_plate))
                raise PreflightError(
                    f"{path.name}: plate {plate} not found (available plates: {available})"
                )
            chosen_plate = plate
        else:
            populated = sorted(pid for pid, items in by_plate.items() if items)
            if len(populated) > 1:
                listed = ", ".join(str(n) for n in populated)
                raise PreflightError(
                    f"{path.name} contains multiple plates ({listed}). "
                    "Pass --plate N to choose one."
                )
            chosen_plate = populated[0] if populated else sorted(by_plate)[0]

        selected_ids = by_plate[chosen_plate]
        used_extruders: set[int] = set()
        for obj_id in selected_ids:
            used_extruders.update(object_extruders.get(obj_id, {1}))
        return Plate(
            path=path,
            objects=len(set(selected_ids)),
            instances=len(selected_ids),
            extruders=frozenset(used_extruders),
            inspected=True,
            plate_id=chosen_plate,
        )

    live = _printable_items(model_build)
    if live is None:
        selected_ids = list(object_extruders)
        objects = len(object_extruders) or 1
        instances = objects
    else:
        selected_ids = live
        instances = len(live)
        objects = len(set(live)) if live else 0
    used_extruders = set()
    for obj_id in selected_ids:
        used_extruders.update(object_extruders.get(obj_id, {1}))
    return Plate(
        path=path,
        objects=objects,
        instances=instances,
        extruders=frozenset(used_extruders),
        inspected=True,
    )


def inspect_plate(path: Path, *, plate: int | None = None) -> Plate:
    """Read object and material counts out of a 3MF. Other formats are single meshes."""
    if not path.exists():
        raise PreflightError(f"{path}: no such file")
    if path.is_dir():
        raise PreflightError(f"{path} is a directory, not a model")
    if path.suffix.lower() != ".3mf":
        return Plate(path=path, objects=1, instances=1, extruders=frozenset(), inspected=False)

    try:
        with zipfile.ZipFile(path) as archive:
            names = set(archive.namelist())
            prusa_config = _read_member(archive, MODEL_CONFIG, names, path.name)
            orca_config = (
                ""
                if prusa_config
                else _read_member(archive, ORCA_MODEL_CONFIG, names, path.name)
            )
            model = _read_build(archive, names)
    except (
        zipfile.BadZipFile,
        NotImplementedError,
        RuntimeError,
        OSError,
        zlib.error,
        EOFError,
        ThreemfError,
    ) as exc:
        raise PreflightError(
            f"{path.name}: not a readable 3MF ({exc}). "
            "Re-save the project from your slicer, or pass the model file instead."
        ) from exc

    if not prusa_config and orca_config:
        return _inspect_orca_model_config(path, orca_config, model, plate=plate)

    grouped = {objectid: int(n) for objectid, n in _OBJECT.findall(prusa_config)}
    live = _printable_items(model)
    if live is None:
        objects = len(grouped) or 1
        instances = sum(grouped.values()) or 1
    else:
        instances = len(live)
        # a copy gets its own <object> in the model, aliased to the first one's mesh, while the
        # config lists it once. So the ids the config names are the objects and the rest are copies
        named = {objectid for objectid in live if objectid in grouped}
        objects = len(named) or len(set(live)) or len(grouped) or 1
    return Plate(
        path=path,
        objects=objects,
        instances=instances,
        extruders=_extruders_used(prusa_config),
        inspected=True,
    )


def _extruders_used(config: str) -> frozenset[int]:
    """The extruders the volumes actually print with, resolved through the object default."""
    used = set()
    for block in (m.group(0) for m in _OBJECT_BLOCK.finditer(config)):
        head = block[: block.find("<volume")]
        # 0 and absent both mean "inherit", at either level, and an object inherits extruder 1.
        # A volume carrying no extruder key at all is the common case: PrusaSlicer only writes
        # one for a volume someone assigned by hand, so dropping those loses the second material.
        default = _extruder(head) or 1
        parts = [v for v in _VOLUME_BLOCK.findall(block) if _is_part(v)]
        used.update(_extruder(volume) or default for volume in parts)
    return frozenset(used)


def _is_part(volume: str) -> bool:
    """Modifiers, blockers, enforcers and negative volumes lay no plastic of their own."""
    found = _VOLUME_TYPE.search(volume)
    return found is None or found.group(1) == "ModelPart"


def _extruder(block: str) -> int:
    found = _EXTRUDER.search(block)
    return int(found.group(1)) if found else 0


def _printable_items(model: str) -> list[str] | None:
    """Object ids of the instances actually set to print, or None if there is no build section.

    A build section with no items in it is an empty plate, not an unreadable one, so it has to
    come back as [] rather than falling through to counting whatever the config still lists.
    """
    if "<build" not in model:
        return None
    items = [(m.group(1), m.group(0)) for m in _BUILD_ITEM.finditer(model)]
    return [objectid for objectid, tag in items if not _UNPRINTABLE.search(tag)]


def _read_build(archive: zipfile.ZipFile, names: set[str]) -> str:
    """The model's <build> section, which is all of it preflight reads.

    Everything above it is the mesh, and a 200 MB one costs about 450 MB of
    memory to hold as text for the sake of a tag at the end of the file.
    """
    if MODEL_FILE not in names:
        return ""
    found = False
    pending = ""
    with archive.open(MODEL_FILE) as raw:
        stream = io.TextIOWrapper(raw, encoding="utf-8", errors="replace")
        while chunk := stream.read(_CHUNK):
            pending += chunk
            if not found:
                start = pending.find("<build")
                if start < 0:
                    # a tag can straddle two chunks, so keep enough to rejoin it
                    pending = pending[-len("</build>") :]
                    continue
                pending = pending[start:]
                found = True
            end = pending.find("</build>")
            if end >= 0:
                return pending[: end + len("</build>")]
    return pending if found else ""


def _read_member(archive: zipfile.ZipFile, name: str, names: set[str], label: str = "") -> str:
    if name not in names:
        return ""
    raw = read_zip_member_bytes(archive, name, max_bytes=MAX_CONFIG_BYTES, label=f"{label}: ")
    return raw.decode("utf-8", errors="replace")


def check_plate(path: Path, *, plate: int | None = None) -> Plate:
    """Raise PreflightError unless this project is a single-material single object."""
    info = inspect_plate(path, plate=plate)
    if info.instances < 1:
        raise PreflightError(
            f"{info.path.name} has nothing on it set to print. "
            "Set the object printable in your slicer and save the project again."
        )
    if info.instances > 1 or info.objects > 1:
        what = (
            f"{info.objects} objects"
            if info.objects > 1
            else f"{info.instances} copies of one object"
        )
        raise PreflightError(
            f"{info.path.name} is a plate with {what}. {SINGLE_OBJECT_MSG} "
            "Slice the plate you actually want to weld, with one object on it."
        )
    if len(info.extruders) > 1:
        used = ", ".join(str(n) for n in sorted(info.extruders))
        raise PreflightError(
            f"{info.path.name} assigns its parts to extruders {used}. {SINGLE_MATERIAL_MSG}"
        )
    return info
