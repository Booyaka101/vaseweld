"""Refuse to weld two files that were not sliced from the same plate.

Everything here is checked before a single line is written, so a mismatch costs
the user a message rather than a failed print.
"""

from __future__ import annotations

import math
import re
from collections.abc import Sequence
from dataclasses import dataclass

from .parser import (
    GcodeFile,
    Layer,
    config_float,
    find_objects_info,
    parse_move,
    state_at,
    strip_comment,
    walk,
)

# Quoted verbatim from PrusaSlicer's own validator (Print::validate).
SINGLE_MATERIAL_MSG = (
    "The Spiral Vase option can only be used when printing single material objects."
)
SINGLE_OBJECT_MSG = (
    "Only a single object may be printed at a time in Spiral Vase mode. "
    'Either remove all but the last object, or enable sequential mode by "complete_objects".'
)

COMPARED_FIELDS = (
    "layer_height",
    "first_layer_height",
    "nozzle_diameter",
    "filament_diameter",
    "bed_shape",
    "printer_model",
)

_TOOL = re.compile(r"^\s*T(\d+)\s*$")
_SKIRT_TYPE = re.compile(r"^\s*;\s*TYPE:\s*(.*?)\s*$", re.IGNORECASE)
_POLYGON = re.compile(r'"polygon"\s*:\s*\[(.*?)\]\]', re.DOTALL)
_PLACEMENT_TOLERANCE_MM = 0.05
_Z_TOLERANCE_MM = 0.005
_NON_LAYER_HEIGHT_FIELDS = tuple(field for field in COMPARED_FIELDS if field != "layer_height")


class CompatError(Exception):
    """The two files cannot be welded. The message names the offending field."""


@dataclass(frozen=True)
class Footprint:
    min_x: float
    min_y: float
    max_x: float
    max_y: float

    def differs_from(self, other: "Footprint", tolerance: float) -> bool:
        return any(
            abs(a - b) > tolerance
            for a, b in zip(
                (self.min_x, self.min_y, self.max_x, self.max_y),
                (other.min_x, other.min_y, other.max_x, other.max_y),
            )
        )

    def __str__(self) -> str:
        return f"X {self.min_x:.3f}-{self.max_x:.3f}, Y {self.min_y:.3f}-{self.max_y:.3f}"


def normalise(field: str, value: str) -> str:
    """Collapse the formatting differences between slicers (``0.200`` vs ``0.2``)."""
    value = value.strip()
    if field == "bed_shape":
        parts = []
        for point in value.split(","):
            coords = point.strip().split("x")
            try:
                parts.append("x".join(f"{float(c):g}" for c in coords))
            except ValueError:
                parts.append(point.strip())
        return ",".join(parts)
    pieces = []
    for piece in value.split(","):
        piece = piece.strip()
        try:
            pieces.append(f"{float(piece):g}")
        except ValueError:
            pieces.append(piece)
    return ",".join(pieces)


def tools_used(gcode: GcodeFile) -> set[int]:
    """Tool indices actually selected in the print body."""
    tools: set[int] = set()
    for line in gcode.lines[gcode.header_end : gcode.footer_start]:
        code, _ = strip_comment(line)
        match = _TOOL.match(code)
        if match:
            tools.add(int(match.group(1)))
    return tools or {0}


def first_layer_footprint(gcode: GcodeFile) -> Footprint | None:
    """Bounding box of the object extrusions on layer 1, skirt and brim excluded."""
    layer = gcode.layers[0]
    cursor = state_at(gcode, layer.start)
    section = ""
    xs: list[float] = []
    ys: list[float] = []
    for step in walk(gcode.layer_lines(layer), cursor):
        marker = _SKIRT_TYPE.match(step.line)
        if marker:
            section = marker.group(1).lower()
        move = parse_move(step.line)
        if move is None:
            continue
        if step.delta is None or step.delta <= 0:
            continue
        if move.x is None and move.y is None:
            continue
        if "skirt" in section or "brim" in section:
            continue
        if cursor.x is not None and cursor.y is not None:
            xs.append(cursor.x)
            ys.append(cursor.y)
    if not xs:
        return None
    return Footprint(min(xs), min(ys), max(xs), max(ys))


def object_polygons(gcode: GcodeFile) -> list[str] | None:
    """Rounded object outlines from ``objects_info``, if the slicer wrote them."""
    info = find_objects_info(gcode.lines, gcode.config)
    if not info:
        return None
    polygons = []
    for body in _POLYGON.findall(info):
        points = re.findall(r"-?\d*\.?\d+", body)
        polygons.append(",".join(f"{float(p):.2f}" for p in points))
    return sorted(polygons) or None


def _label(gcode: GcodeFile) -> str:
    return gcode.path.name


def _snap_layer(gcode: GcodeFile, cut_z: float) -> Layer | None:
    """Return the highest layer at or below ``cut_z`` when ``cut_z`` is in weldable range."""
    if not math.isfinite(cut_z) or len(gcode.layers) < 2:
        return None
    lowest, highest = gcode.layers[1].z, gcode.layers[-1].z
    if not (lowest - 1e-9 <= cut_z <= highest + 1e-9):
        return None
    return [layer for layer in gcode.layers if layer.z <= cut_z + 1e-9][-1]


def local_layer_height(gcode: GcodeFile, cut_z: float) -> float | None:
    """Actual layer step immediately below the layer snapped to ``cut_z``."""
    layer = _snap_layer(gcode, cut_z)
    if layer is not None and layer.index >= 2:
        return layer.z - gcode.layers[layer.index - 2].z
    configured = config_float(gcode.config, "layer_height", 0.0)
    return configured if configured > 0 else None


def transition_band(gcode: GcodeFile, cut_z: float, half_width: float) -> list[float]:
    """Layer Z values falling inside the transition band ``[cut_z - h, cut_z + h]``."""
    low = cut_z - half_width - _Z_TOLERANCE_MM
    high = cut_z + half_width + _Z_TOLERANCE_MM
    return [layer.z for layer in gcode.layers if low <= layer.z <= high]


def _format_zs(zs: Sequence[float]) -> str:
    return "[" + ", ".join(f"{z:.3f}" for z in zs) + "]"


def check_transition_band_compatible(
    a: GcodeFile, b: GcodeFile, cut_zs: Sequence[float]
) -> None:
    """Enforce Z-ladder compatibility inside ``[cut_z - h, cut_z + h]`` for every cut.

    Adaptive or variable layer heights outside the transition band are permitted so
    slicers can vary layer height away from the weld without blocking the splice.
    """
    cfg_a, cfg_b = a.config.get("layer_height"), b.config.get("layer_height")
    cfg_detail = ""
    if cfg_a is not None and cfg_b is not None and normalise("layer_height", cfg_a) != normalise(
        "layer_height", cfg_b
    ):
        cfg_detail = f" (configured layer_height: {_label(a)} = {cfg_a!r}, {_label(b)} = {cfg_b!r})"

    for cut_z in cut_zs:
        snap_a, snap_b = _snap_layer(a, cut_z), _snap_layer(b, cut_z)
        if snap_a is None and snap_b is None:
            continue
        if snap_a is None or snap_b is None:
            missing = a if snap_a is None else b
            present = b if snap_a is None else a
            snap_present = snap_b if snap_a is None else snap_a
            assert snap_present is not None
            raise CompatError(
                f"transition-band 'layer_height' / Z-ladder mismatch at Z={cut_z:.3f}: "
                f"{_label(present)} snaps to Z={snap_present.z:.3f} while {_label(missing)} "
                f"has no layer at Z={cut_z:.3f} (range Z {missing.layers[0].z:.3f} to "
                f"{missing.layers[-1].z:.3f}){cfg_detail}. "
                "Both files must span the weld transition band."
            )
        if abs(snap_a.z - snap_b.z) > _Z_TOLERANCE_MM:
            raise CompatError(
                f"transition-band 'layer_height' / Z-ladder mismatch at Z={cut_z:.3f}: "
                f"{_label(a)} snaps to Z={snap_a.z:.3f} while {_label(b)} snaps to "
                f"Z={snap_b.z:.3f}{cfg_detail}. "
                "Layer heights must match inside the weld transition band."
            )

        h_a = snap_a.z - a.layers[snap_a.index - 2].z
        h_b = snap_b.z - b.layers[snap_b.index - 2].z
        half_width = max(h_a, h_b)
        center = snap_a.z
        band_a = transition_band(a, center, half_width)
        band_b = transition_band(b, center, half_width)
        if len(band_a) != len(band_b) or any(
            abs(za - zb) > _Z_TOLERANCE_MM for za, zb in zip(band_a, band_b)
        ):
            raise CompatError(
                f"transition-band 'layer_height' / Z-ladder mismatch around Z={center:.3f} "
                f"(band [{center - half_width:.3f}, {center + half_width:.3f}]): "
                f"{_label(a)} has {_format_zs(band_a)}, {_label(b)} has {_format_zs(band_b)}"
                f"{cfg_detail}. "
                "Layer heights must match inside the weld transition band."
            )


def check_compatible(
    a: GcodeFile, b: GcodeFile, *, cut_zs: Sequence[float] | None = None
) -> None:
    """Raise CompatError unless the two files describe the same single-material plate.

    When ``cut_zs`` is supplied, global ``layer_height`` matching is relaxed in favor
    of strict Z-ladder compatibility inside each cut's transition band
    ``[cut_z - h, cut_z + h]``, permitting adaptive layer heights outside the band.
    """
    for gcode in (a, b):
        tools = tools_used(gcode)
        if len(tools) > 1:
            raise CompatError(
                f"{_label(gcode)} uses {len(tools)} extruders "
                f"(tools {', '.join('T' + str(t) for t in sorted(tools))}). "
                f"{SINGLE_MATERIAL_MSG}"
            )
        if gcode.object_instances is not None and gcode.object_instances > 1:
            raise CompatError(
                f"{_label(gcode)} contains {gcode.object_instances} object instances. "
                f"{SINGLE_OBJECT_MSG}"
            )

    if cut_zs:
        check_transition_band_compatible(a, b, cut_zs)

    fields = _NON_LAYER_HEIGHT_FIELDS if cut_zs else COMPARED_FIELDS
    for key in fields:
        left, right = a.config.get(key), b.config.get(key)
        if left is None and right is None:
            continue
        if left is None or right is None:
            present, missing = (a, b) if right is None else (b, a)
            raise CompatError(
                f"config mismatch on '{key}': {_label(present)} sets it, "
                f"{_label(missing)} does not. Re-slice both files from the same project."
            )
        if normalise(key, left) != normalise(key, right):
            raise CompatError(
                f"config mismatch on '{key}': "
                f"{_label(a)} = {left!r}, {_label(b)} = {right!r}. "
                "Both files must come from the same plate and printer profile."
            )

    count_a, count_b = a.object_instances, b.object_instances
    if count_a is not None and count_b is not None and count_a != count_b:
        raise CompatError(
            f"config mismatch on 'object instance count': "
            f"{_label(a)} has {count_a}, {_label(b)} has {count_b}."
        )

    polygons_a, polygons_b = object_polygons(a), object_polygons(b)
    if polygons_a and polygons_b and polygons_a != polygons_b:
        raise CompatError(
            f"config mismatch on 'object placement': the object outlines in "
            f"{_label(a)} and {_label(b)} differ. Do not move or rescale the object "
            "between the two slices."
        )

    footprint_a, footprint_b = first_layer_footprint(a), first_layer_footprint(b)
    if footprint_a is None or footprint_b is None:
        return
    if footprint_a.differs_from(footprint_b, _PLACEMENT_TOLERANCE_MM):
        raise CompatError(
            f"config mismatch on 'object placement': first layer covers {footprint_a} "
            f"in {_label(a)} but {footprint_b} in {_label(b)}. "
            "Do not move or rescale the object between the two slices."
        )
