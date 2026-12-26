"""Minimal stdlib G-code reader for sim/ and tools/ development scripts."""

from __future__ import annotations

import math
import re
from dataclasses import dataclass
from pathlib import Path

_LAYER_CHANGE = re.compile(r"^\s*;\s*(LAYER_CHANGE|CHANGE_LAYER)\s*$", re.IGNORECASE)
_Z_MARKER = re.compile(r"^\s*;\s*(?:Z|Z_HEIGHT)\s*:\s*(-?\d*\.?\d+)\s*$", re.IGNORECASE)
_CONFIG_KV = re.compile(r"^\s*;\s*([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*?)\s*$")
_WORD = re.compile(r"([A-Za-z])\s*([-+]?\d*\.?\d+)")
_E_MODE = re.compile(r"^\s*M8([23])\b", re.IGNORECASE)
_G92 = re.compile(r"^\s*G92(?=\s|[A-Za-z]|$)", re.IGNORECASE)

_CONFIG_DELIMITERS = (
    ("; prusaslicer_config = begin", "; prusaslicer_config = end"),
    ("; CONFIG_BLOCK_START", "; CONFIG_BLOCK_END"),
    ("; slic3r_config = begin", "; slic3r_config = end"),
    ("; SuperSlicer_config = begin", "; SuperSlicer_config = end"),
)


@dataclass(slots=True)
class Move:
    cmd: str
    x: float | None = None
    y: float | None = None
    z: float | None = None
    e: float | None = None
    f: float | None = None


@dataclass
class Cursor:
    relative_e: bool
    e_pos: float = 0.0
    x: float | None = None
    y: float | None = None
    retracted: float = 0.0
    f: float | None = None


@dataclass(slots=True)
class Step:
    index: int
    line: str
    kind: str
    delta: float | None
    dist: float


@dataclass(slots=True)
class Layer:
    index: int
    z: float
    start: int
    end: int


@dataclass
class GcodeFile:
    path: Path
    lines: list[str]
    layers: list[Layer]
    header_end: int
    footer_start: int
    config: dict[str, str]
    relative_e: bool

    def layer_lines(self, layer: Layer) -> list[str]:
        return self.lines[layer.start : layer.end]

    def cursor(self) -> Cursor:
        return Cursor(relative_e=self.relative_e)


def _strip_comment(line: str) -> str:
    idx = line.find(";")
    return line if idx < 0 else line[:idx]


def parse_e_mode(line: str) -> bool | None:
    match = _E_MODE.match(_strip_comment(line))
    return match.group(1) == "3" if match else None


def parse_move(line: str) -> Move | None:
    stripped = _strip_comment(line).lstrip()
    if not stripped or stripped[0] not in "Gg":
        return None
    words = _WORD.findall(stripped)
    if not words or words[0][0] not in "Gg":
        return None
    try:
        value = float(words[0][1])
        if not value.is_integer():
            return None
        cmd = f"G{int(value)}"
    except ValueError:
        return None
    if cmd not in ("G0", "G1", "G2", "G3"):
        return None
    move = Move(cmd)
    for letter, number in words[1:]:
        key = letter.upper()
        if key not in ("X", "Y", "Z", "E", "F"):
            continue
        try:
            setattr(move, key.lower(), float(number))
        except ValueError:
            continue
    return move


def _parse_g92_e(line: str) -> float | None:
    code = _strip_comment(line)
    if not _G92.match(code):
        return None
    for letter, number in _WORD.findall(code):
        if letter.upper() == "E":
            try:
                return float(number)
            except ValueError:
                return None
    return None


def walk(lines: list[str], cursor: Cursor):
    for index, line in enumerate(lines):
        mode = parse_e_mode(line)
        if mode is not None:
            cursor.relative_e = mode
            yield Step(index, line, "mode", None, 0.0)
            continue
        reset = _parse_g92_e(line)
        if reset is not None:
            cursor.e_pos = reset
            yield Step(index, line, "other", None, 0.0)
            continue
        move = parse_move(line)
        if move is None:
            yield Step(index, line, "other", None, 0.0)
            continue
        dist = 0.0
        if (move.x is not None or move.y is not None) and None not in (cursor.x, cursor.y):
            dx = (move.x if move.x is not None else cursor.x) - cursor.x
            dy = (move.y if move.y is not None else cursor.y) - cursor.y
            dist = math.hypot(dx, dy)
        if move.x is not None:
            cursor.x = move.x
        if move.y is not None:
            cursor.y = move.y
        if move.f is not None:
            cursor.f = move.f
        delta = None
        if move.e is not None:
            if cursor.relative_e:
                delta = move.e
                cursor.e_pos += move.e
            else:
                delta = round(move.e - cursor.e_pos, 5)
                cursor.e_pos = move.e
            if delta < 0 or dist == 0:
                cursor.retracted -= delta
        yield Step(index, line, "move", delta, dist)


def state_at(gcode: GcodeFile, line_index: int) -> Cursor:
    cursor = Cursor(relative_e=gcode.relative_e)
    for _ in walk(gcode.lines[:line_index], cursor):
        pass
    return cursor


def config_float(config: dict[str, str], key: str, fallback: float) -> float:
    for piece in config.get(key, "").split(","):
        try:
            return float(piece.strip())
        except ValueError:
            continue
    return fallback


def bead_width(area: float, height: float) -> float:
    if height <= 0:
        return 0.0
    return (area + height * height * (1.0 - math.pi / 4.0)) / height


def _parse_config(lines: list[str]) -> tuple[dict[str, str], tuple[int, int] | None]:
    for begin_marker, end_marker in _CONFIG_DELIMITERS:
        begin = end = None
        for i in range(len(lines) - 1, -1, -1):
            stripped = lines[i].strip()
            if end is None and stripped == end_marker:
                end = i
            elif end is not None and stripped == begin_marker:
                begin = i
                break
        if begin is None or end is None:
            continue
        config: dict[str, str] = {}
        for line in lines[begin + 1 : end]:
            match = _CONFIG_KV.match(line)
            if match:
                config[match.group(1)] = match.group(2)
        return config, (begin, end)
    return {}, None


def parse_file(path: str | Path) -> GcodeFile:
    target = Path(path)
    lines = target.read_text(encoding="utf-8", errors="replace").splitlines()
    config, span = _parse_config(lines)
    scan = range(len(lines))
    if span:
        begin, end = span
        scan = range(end + 1, len(lines)) if begin < len(lines) // 2 else range(begin)
    starts = [i for i in scan if _LAYER_CHANGE.match(lines[i])]
    if not starts:
        raise ValueError(f"{target}: no ';LAYER_CHANGE' markers found")
    last_ext = starts[-1]
    for i in range(starts[-1], len(lines)):
        move = parse_move(lines[i])
        if move is not None and move.e is not None:
            last_ext = i
    footer_start = last_ext + 1
    bounds = starts + [footer_start]
    layers: list[Layer] = []
    for i, start in enumerate(starts):
        end = bounds[i + 1]
        z = None
        for line in lines[start : min(start + 6, end)]:
            match = _Z_MARKER.match(line)
            if match:
                z = float(match.group(1))
                break
        if z is None:
            for line in lines[start:end]:
                move = parse_move(line)
                if move is not None and move.z is not None:
                    z = move.z
                    break
        if z is None:
            continue
        if layers and z <= layers[-1].z + 1e-9:
            layers[-1].end = end
            continue
        layers.append(Layer(index=len(layers) + 1, z=z, start=start, end=end))
    header_end = layers[0].start
    rel_e = None
    for line in reversed(lines[:header_end]):
        mode = parse_e_mode(line)
        if mode is not None:
            rel_e = mode
            break
    if rel_e is None:
        rel_e = config.get("use_relative_e_distances", "0").strip() in ("1", "true", "True")
    return GcodeFile(
        path=target,
        lines=lines,
        layers=layers,
        header_end=header_end,
        footer_start=footer_start,
        config=config,
        relative_e=rel_e,
    )
