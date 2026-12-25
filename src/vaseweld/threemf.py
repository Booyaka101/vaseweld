"""Read, patch, and repack OrcaSlicer / BambuStudio .3mf and .gcode.3mf containers.

A sliced ``.gcode.3mf`` is a ZIP archive holding the project geometry and
settings alongside ``Metadata/plate_<N>.gcode``, its uppercase hex MD5 in
``Metadata/plate_<N>.gcode.md5``, thumbnails, and ``Metadata/slice_info.config``.
Everything here uses Python's standard library only.
"""

from __future__ import annotations

import hashlib
import json
import re
import xml.etree.ElementTree as ET
import zipfile
import zlib
from pathlib import Path

from .files import atomic_write_via

ORCA_PROJECT_CONFIG = "Metadata/project_settings.config"
ORCA_MODEL_CONFIG = "Metadata/model_settings.config"
ORCA_SLICE_INFO = "Metadata/slice_info.config"

_PRUSA_CONFIG_MEMBERS = ("Metadata/Slic3r_PE.config", "Metadata/Slic3r_PE_model.config")
_TMF_MODEL_FILE = "3D/3dmodel.model"
_ZIP_SIGNATURES = (b"PK\x03\x04", b"PK\x05\x06", b"PK\x07\x08")
_ZIP_ERRORS = (
    zipfile.BadZipFile,
    NotImplementedError,
    RuntimeError,
    OSError,
    zlib.error,
    EOFError,
)
_PLATE_GCODE_RE = re.compile(r"^Metadata/plate_(\d+)\.gcode$")

_TMF_CHUNK = 1 << 20  # 1 MiB streaming chunk
MAX_CONFIG_BYTES = 16 * 1024 * 1024  # 16 MiB cap for JSON/XML metadata members
MAX_GCODE_BYTES = 256 * 1024 * 1024  # 256 MiB cap for extracted plate G-code
MAX_ARCHIVE_BYTES = 512 * 1024 * 1024  # 512 MiB cap for total copied archive payload
_MAX_ZIP_RATIO = 200.0
_RATIO_GUARD_MIN_BYTES = 4 * 1024 * 1024  # only enforce ratio check on members > 4 MiB


class ThreemfError(Exception):
    """A .3mf or .gcode.3mf container could not be read, patched, or repacked."""


def is_zip_magic(raw: bytes) -> bool:
    """True when ``raw`` starts with a ZIP local-header, EOCD, or spanned signature."""
    return len(raw) >= 4 and raw[:4] in _ZIP_SIGNATURES


def _open_3mf(path: Path) -> zipfile.ZipFile:
    try:
        return zipfile.ZipFile(path)
    except _ZIP_ERRORS as exc:
        raise ThreemfError(f"{path}: not a readable 3MF ({exc})") from exc


def _check_ratio_guard(info: zipfile.ZipInfo, label: str) -> None:
    if (
        info.file_size > _RATIO_GUARD_MIN_BYTES
        and info.compress_size > 0
        and (info.file_size / info.compress_size) > _MAX_ZIP_RATIO
    ):
        raise ThreemfError(
            f"{label}{info.filename}: suspicious compression ratio "
            f"({info.file_size} bytes from {info.compress_size} compressed)"
        )


def read_zip_member_bytes(
    archive: zipfile.ZipFile,
    name: str,
    *,
    max_bytes: int,
    label: str = "",
) -> bytes:
    """Read one ZIP member with header and streaming uncompressed-size guards."""
    try:
        info = archive.getinfo(name)
    except KeyError as exc:
        raise ThreemfError(f"{label}missing archive member {name}") from exc

    if info.file_size > max_bytes:
        raise ThreemfError(
            f"{label}{name} is too large ({info.file_size} bytes, limit {max_bytes})"
        )
    _check_ratio_guard(info, label)

    chunks: list[bytes] = []
    total = 0
    try:
        with archive.open(info) as stream:
            while True:
                chunk = stream.read(min(_TMF_CHUNK, max_bytes - total + 1))
                if not chunk:
                    break
                total += len(chunk)
                if total > max_bytes:
                    raise ThreemfError(
                        f"{label}{name} exceeds size limit ({max_bytes} bytes)"
                    )
                chunks.append(chunk)
    except _ZIP_ERRORS as exc:
        raise ThreemfError(f"{label}corrupt 3MF member {name} ({exc})") from exc
    return b"".join(chunks)


def _plate_numbers_in(archive: zipfile.ZipFile) -> list[int]:
    plates = {
        int(match.group(1))
        for name in archive.namelist()
        if (match := _PLATE_GCODE_RE.match(name)) and int(match.group(1)) > 0
    }
    return sorted(plates)


def is_gcode_3mf(path: Path | str) -> bool:
    """True when ``path`` is a readable ZIP containing at least one plate G-code entry."""
    target = Path(path)
    if not target.is_file():
        return False
    try:
        with target.open("rb") as stream:
            if not is_zip_magic(stream.read(4)):
                return False
        with zipfile.ZipFile(target) as archive:
            return bool(_plate_numbers_in(archive))
    except _ZIP_ERRORS:
        return False


def list_plates(path: Path | str) -> list[int]:
    """Return sorted 1-based plate numbers that have ``Metadata/plate_<N>.gcode``."""
    target = Path(path)
    with _open_3mf(target) as archive:
        return _plate_numbers_in(archive)


def _resolve_plate(plates: list[int], plate: int | None, path: Path) -> int:
    if not plates:
        raise ThreemfError(
            f"{path.name}: no sliced plate G-code found (expected Metadata/plate_<N>.gcode). "
            "Slice the project first, or pass it to `vaseweld auto`."
        )
    if plate is None:
        if len(plates) == 1:
            return plates[0]
        listed = ", ".join(str(n) for n in plates)
        raise ThreemfError(
            f"{path.name} contains multiple plates ({listed}). Pass --plate N to select one."
        )
    if plate not in plates:
        listed = ", ".join(str(n) for n in plates)
        raise ThreemfError(
            f"{path.name}: plate {plate} not found (available plates: {listed})"
        )
    return plate


def selected_plate(path: Path | str, plate: int | None = None) -> int:
    """Resolve the single plate number to read or repack for a ``.gcode.3mf``."""
    target = Path(path)
    return _resolve_plate(list_plates(target), plate, target)


def extract_plate_gcode(path: Path | str, plate: int | None = None) -> str:
    """Extract UTF-8 G-code for ``plate`` (or the sole plate) from a ``.gcode.3mf``."""
    target = Path(path)
    with _open_3mf(target) as archive:
        chosen = _resolve_plate(_plate_numbers_in(archive), plate, target)
        member = f"Metadata/plate_{chosen}.gcode"
        raw = read_zip_member_bytes(
            archive, member, max_bytes=MAX_GCODE_BYTES, label=f"{target.name}: "
        )
    return raw.decode("utf-8", errors="replace")


def read_orca_project_config(path: Path | str) -> dict[str, object]:
    """Read ``Metadata/project_settings.config`` JSON from a 3MF, or ``{}`` if absent."""
    target = Path(path)
    with _open_3mf(target) as archive:
        if ORCA_PROJECT_CONFIG not in archive.namelist():
            return {}
        raw = read_zip_member_bytes(
            archive, ORCA_PROJECT_CONFIG, max_bytes=MAX_CONFIG_BYTES, label=f"{target.name}: "
        )
    try:
        data = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise ThreemfError(
            f"{target.name}: invalid JSON in {ORCA_PROJECT_CONFIG} ({exc})"
        ) from exc
    if not isinstance(data, dict):
        raise ThreemfError(f"{target.name}: {ORCA_PROJECT_CONFIG} must be a JSON object")
    return data


def _peek_model_header(archive: zipfile.ZipFile, limit: int = 8192) -> str:
    if _TMF_MODEL_FILE not in archive.namelist():
        return ""
    try:
        with archive.open(_TMF_MODEL_FILE) as stream:
            return stream.read(limit).decode("utf-8", errors="replace")
    except _ZIP_ERRORS:
        return ""


def detect_project_flavor(path: Path | str) -> str | None:
    """Return ``'prusa'``, ``'orca'``, ``'bambu'``, or ``None`` for a project file."""
    target = Path(path)
    if target.suffix.lower() != ".3mf" or not target.is_file():
        return None
    try:
        with target.open("rb") as stream:
            if not is_zip_magic(stream.read(4)):
                return None
        with zipfile.ZipFile(target) as archive:
            names = set(archive.namelist())
            has_orca_meta = ORCA_PROJECT_CONFIG in names or ORCA_MODEL_CONFIG in names
            has_prusa_meta = any(member in names for member in _PRUSA_CONFIG_MEMBERS)
            if has_prusa_meta and not has_orca_meta:
                return "prusa"
            if not has_orca_meta:
                return None
            header = _peek_model_header(archive).lower()
            if "bambustudio" in header or "bambu studio" in header:
                return "bambu"
            if "orcaslicer" in header or "orca slicer" in header:
                return "orca"
            if ORCA_PROJECT_CONFIG in names:
                try:
                    raw = read_zip_member_bytes(
                        archive, ORCA_PROJECT_CONFIG, max_bytes=MAX_CONFIG_BYTES
                    )
                    cfg = json.loads(raw.decode("utf-8"))
                except (ThreemfError, UnicodeDecodeError, json.JSONDecodeError):
                    cfg = {}
                if isinstance(cfg, dict):
                    model = str(cfg.get("printer_model", "")).lower()
                    preset = str(cfg.get("printer_settings_id", "")).lower()
                    if "bambu" in model or "@bbl" in preset:
                        return "bambu"
            return "orca"
    except _ZIP_ERRORS:
        return None


def _rewrite_3mf_archive(
    src: Path,
    dst: Path,
    replacements: dict[str, bytes],
    *,
    max_total_bytes: int = MAX_ARCHIVE_BYTES,
) -> None:
    """Copy a 3MF ZIP atomically to ``dst``, replacing or adding ``replacements``."""
    # Validate readability before touching the destination directory.
    with _open_3mf(src):
        pass

    def _populate(temporary: Path) -> None:
        written: set[str] = set()
        total_copied = 0
        with _open_3mf(src) as src_archive, zipfile.ZipFile(
            temporary, "w", compression=zipfile.ZIP_DEFLATED
        ) as dst_archive:
            for info in src_archive.infolist():
                if info.filename in replacements:
                    out_info = zipfile.ZipInfo(info.filename, date_time=info.date_time)
                    out_info.compress_type = zipfile.ZIP_DEFLATED
                    dst_archive.writestr(out_info, replacements[info.filename])
                    written.add(info.filename)
                    continue

                if info.is_dir():
                    dst_archive.writestr(
                        zipfile.ZipInfo(info.filename, date_time=info.date_time), b""
                    )
                    continue

                _check_ratio_guard(info, f"{src.name}: ")
                if info.file_size > max_total_bytes - total_copied:
                    raise ThreemfError(
                        f"{src.name}: uncompressed archive payload exceeds "
                        f"{max_total_bytes} bytes"
                    )

                out_info = zipfile.ZipInfo(info.filename, date_time=info.date_time)
                out_info.compress_type = (
                    info.compress_type
                    if info.compress_type in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED)
                    else zipfile.ZIP_DEFLATED
                )
                try:
                    with src_archive.open(info, "r") as reader, dst_archive.open(
                        out_info, "w"
                    ) as writer:
                        while True:
                            chunk = reader.read(_TMF_CHUNK)
                            if not chunk:
                                break
                            total_copied += len(chunk)
                            if total_copied > max_total_bytes:
                                raise ThreemfError(
                                    f"{src.name}: uncompressed archive payload exceeds "
                                    f"{max_total_bytes} bytes"
                                )
                            writer.write(chunk)
                except _ZIP_ERRORS as exc:
                    raise ThreemfError(
                        f"{src.name}: corrupt 3MF member {info.filename} ({exc})"
                    ) from exc

            for name, payload in replacements.items():
                if name not in written:
                    dst_archive.writestr(name, payload, compress_type=zipfile.ZIP_DEFLATED)

    atomic_write_via(dst, _populate)


def _update_slice_info(
    raw_xml: bytes,
    plate: int,
    filament_mm: float | None,
    filament_g: float | None,
) -> bytes | None:
    """Update filament totals on ``plate`` inside ``Metadata/slice_info.config``."""
    if filament_mm is None and filament_g is None:
        return None
    try:
        root = ET.fromstring(raw_xml.decode("utf-8", errors="replace"))
    except ET.ParseError:
        return None

    plates = root.findall("plate")
    target_plate = None
    for elem in plates:
        for meta in elem.findall("metadata"):
            if meta.get("key") == "index" and meta.get("value") == str(plate):
                target_plate = elem
                break
        if target_plate is not None:
            break
    if target_plate is None and len(plates) == 1:
        target_plate = plates[0]
    if target_plate is None:
        return None

    used_m = f"{filament_mm / 1000.0:.2f}" if filament_mm is not None else None
    used_g = f"{filament_g:.2f}" if filament_g is not None else None
    changed = False

    for meta in target_plate.findall("metadata"):
        key = meta.get("key")
        if key == "used_m" and used_m is not None:
            meta.set("value", used_m)
            changed = True
        elif key in ("used_g", "weight") and used_g is not None:
            meta.set("value", used_g)
            changed = True

    filaments = target_plate.findall("filament")
    if len(filaments) == 1:
        filament = filaments[0]
        if used_m is not None and "used_m" in filament.attrib:
            filament.set("used_m", used_m)
            changed = True
        if used_g is not None and "used_g" in filament.attrib:
            filament.set("used_g", used_g)
            changed = True

    if not changed:
        return None
    body = ET.tostring(root, encoding="unicode")
    return f'<?xml version="1.0" encoding="UTF-8"?>\n{body}\n'.encode()


def repack_gcode_3mf(
    template_3mf: Path | str,
    welded_text: str,
    dest_path: Path | str,
    plate: int = 1,
    filament_mm: float | None = None,
    filament_g: float | None = None,
) -> Path:
    """Repack ``template_3mf`` with welded plate G-code, fresh MD5, and slice_info totals."""
    src = Path(template_3mf)
    dst = Path(dest_path)
    gcode_bytes = welded_text.encode("utf-8")
    # OrcaSlicer and BambuStudio format plate_<N>.gcode.md5 with "%02X" (bbs_3mf.cpp).
    md5_hex = hashlib.md5(gcode_bytes).hexdigest().upper()

    replacements: dict[str, bytes] = {
        f"Metadata/plate_{plate}.gcode": gcode_bytes,
        f"Metadata/plate_{plate}.gcode.md5": md5_hex.encode("ascii"),
    }

    with _open_3mf(src) as archive:
        if ORCA_SLICE_INFO in archive.namelist():
            raw_info = read_zip_member_bytes(
                archive, ORCA_SLICE_INFO, max_bytes=MAX_CONFIG_BYTES, label=f"{src.name}: "
            )
            updated = _update_slice_info(raw_info, plate, filament_mm, filament_g)
            if updated is not None:
                replacements[ORCA_SLICE_INFO] = updated

    _rewrite_3mf_archive(src, dst, replacements)
    return dst


def patch_orca_project_3mf(
    src_3mf: Path | str,
    dst_3mf: Path | str,
    overrides: dict[str, object],
) -> Path:
    """Copy ``src_3mf`` to ``dst_3mf`` with ``overrides`` applied to project_settings.config."""
    src = Path(src_3mf)
    dst = Path(dst_3mf)
    config = read_orca_project_config(src)
    for key, value in overrides.items():
        existing = config.get(key)
        if isinstance(existing, list) and not isinstance(value, list):
            config[key] = [value] * max(1, len(existing))
        else:
            config[key] = value
    payload = (json.dumps(config, indent=4, sort_keys=True) + "\n").encode("utf-8")
    _rewrite_3mf_archive(src, dst, {ORCA_PROJECT_CONFIG: payload})
    return dst
