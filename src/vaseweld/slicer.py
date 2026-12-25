"""Drive PrusaSlicer, OrcaSlicer, or BambuStudio so `auto` can produce both slices itself.

PrusaSlicer takes CLI overrides directly via ``--export-gcode``; OrcaSlicer and
BambuStudio take patched ``Metadata/project_settings.config`` JSON inside a
temporary ``.3mf`` (or patched ``--load-settings`` / ``--load-filaments`` JSON
profiles for bare meshes) and invoke ``--slice <plate> --export-3mf``.

For PrusaSlicer, the spiral vase pass carries the full companion override set
copied from ``src/slic3r/GUI/ConfigManipulation.cpp`` (2.9.6). See
SPIRAL_VASE_OVERRIDES.
"""

from __future__ import annotations

import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import zipfile
import zlib
from collections.abc import Iterable
from dataclasses import dataclass
from pathlib import Path
from typing import Literal, NamedTuple

from .threemf import (
    ORCA_PROJECT_CONFIG,
    ThreemfError,
    patch_orca_project_3mf,
    read_orca_project_config,
)

SlicerFlavor = Literal["prusa", "orca", "bambu"]
SLICER_FLAVORS: tuple[SlicerFlavor, ...] = ("prusa", "orca", "bambu")

DOWNLOAD_URL = "https://www.prusa3d.com/prusaslicer/"

# Copied from PrusaSlicer 2.9.6 src/slic3r/GUI/ConfigManipulation.cpp:158-163, the only
# place this set is authoritative. Against 2.9.6 the three keys libslic3r already forces
# in DynamicPrintConfig::normalize_fdm (perimeters, top_solid_layers, fill_density) are
# redundant; support_material and support_material_enforce_layers stop
# PrintConfig's validate() refusing the slice outright when the user's profile enables
# them; thin_walls is the one key nothing upstream corrects, and leaving it on moves the
# toolpath. Passing all six keeps us right whichever of those PrusaSlicer changes.
SPIRAL_VASE_OVERRIDES = (
    "--spiral-vase=1",
    "--perimeters=1",
    "--top-solid-layers=0",
    "--fill-density=0",
    "--support-material=0",
    "--support-material-enforce-layers=0",
    "--thin-walls=0",
)

# Without this the normal pass inherits spiral_vase from the project or the --load ini, and
# a plate saved with the checkbox already on slices both passes as a vase. The ladders match,
# so nothing downstream notices, and the "solid base" is a single wall.
NORMAL_OVERRIDES = ("--spiral-vase=0",)

# ...but turning the mode off is not always enough. normalize_fdm() forces these five the
# moment it sees spiral_vase, and when spiral_vase arrives through --load it runs before the
# command line overrides land, so --spiral-vase=0 leaves them forced. Measured on 2.9.6: an
# ini holding perimeters=3/top_solid_layers=5/fill_density=20% slices at 1/0/0%, one wall and
# no infill. A 3MF's embedded config is *not* clobbered this way, so for a project these are
# a no-op that hands back what the file already said. Both retraction keys matter: the filament
# one overrides the printer one where it is set, and losing either drops a retraction at every
# layer change. Handing all five back reproduces a plain slice line for line.
# "nil" is how a nullable filament override spells "unset", which is what a profile that never
# mentioned the key had. The rest are 2.9.6's own defaults.
VASE_CLOBBERED = (
    ("perimeters", "3"),
    ("top_solid_layers", "3"),
    ("fill_density", "20%"),
    ("retract_layer_change", "0"),
    ("filament_retract_layer_change", "nil"),
)

# The settings the two passes set themselves, derived from those two tables so this
# cannot drift: the spiral pass owns the vase companion set and the normal pass owns
# the clobbered five plus switching the mode off. A --set on any of them would fight
# one pass or the other, so it is refused rather than silently overridden.
OWNED_SETTINGS = frozenset(key for key, _ in VASE_CLOBBERED) | {
    "spiral_vase",
    "support_material",
    "support_material_enforce_layers",
    "thin_walls",
}

ORCA_SPIRAL_OVERRIDES: dict[str, str] = {
    "spiral_mode": "1",
    "wall_loops": "1",
    "top_shell_layers": "0",
    "sparse_infill_density": "0%",
    "enable_support": "0",
    "detect_thin_wall": "0",
}

ORCA_NORMAL_OVERRIDES: dict[str, str] = {
    "spiral_mode": "0",
}

ORCA_OWNED_SETTINGS: frozenset[str] = frozenset(
    {
        "spiral_mode",
        "wall_loops",
        "top_shell_layers",
        "sparse_infill_density",
        "enable_support",
        "enforce_support_layers",
        "detect_thin_wall",
        "retract_when_changing_layer",
        "filament_retract_when_changing_layer",
    }
)

_SETTING_KEY = re.compile(r"[a-z][a-z0-9_]*")

VERIFIED_SERIES = (2, 9)
REFACTORED_SERIES = (3, 0)

PRINT_CONFIG = "Metadata/Slic3r_PE.config"

_BANNER = re.compile(r"PrusaSlicer-(\d+)\.(\d+)\.(\d+)(\S*)")
_ORCA_BANNER = re.compile(r"OrcaSlicer[- ]v?(\d+)\.(\d+)\.(\d+)([^\s:]*)", re.IGNORECASE)
_BAMBU_BANNER = re.compile(r"BambuStudio[- ]v?(\d+)\.(\d+)\.(\d+)([^\s:]*)", re.IGNORECASE)

_EXE_NAMES = ("prusa-slicer-console.exe", "prusa-slicer", "prusa-slicer.exe", "PrusaSlicer")
# --slicer-path at a .app is the natural thing to try on macOS; the binary is buried in it.
_BUNDLE_BINARY = "Contents/MacOS/PrusaSlicer"
_PROBE_TIMEOUT = 60.0
_NUMBERS = re.compile(r"[0-9]+")
# A project's embedded config uses the G-code footer's "; key = value". An ini does not, and
# there ";" starts a comment, so one regex for both would read commented-out lines as live.
_PROJECT_SETTING = re.compile(r"^;\s*([a-z][a-z0-9_]*)\s*=\s*(.*?)\s*$")
_INI_SETTING = re.compile(r"^([a-z][a-z0-9_]*)\s*=\s*(.*?)\s*$")
_VASE_FINGERPRINT = (
    ("perimeters", ("1",)),
    ("top_solid_layers", ("0",)),
    ("fill_density", ("0", "0%")),
)
_ORCA_VASE_FINGERPRINT = (
    ("wall_loops", ("1",)),
    ("top_shell_layers", ("0",)),
    ("sparse_infill_density", ("0", "0%")),
)


@dataclass(frozen=True)
class _FlavorSpec:
    name: str
    download_url: str
    exe_names: tuple[str, ...]
    bundle_binary: str
    banner_re: re.Pattern[str]
    win_globs: tuple[str, ...]
    win_exes: tuple[str, ...]
    mac_apps: tuple[str, ...]
    linux_paths: tuple[str, ...]
    linux_appimage_glob: str
    win_hint: str
    mac_hint: str
    linux_hint: str


_FLAVOR_SPECS: dict[SlicerFlavor, _FlavorSpec] = {
    "prusa": _FlavorSpec(
        name="PrusaSlicer",
        download_url=DOWNLOAD_URL,
        exe_names=_EXE_NAMES,
        bundle_binary=_BUNDLE_BINARY,
        banner_re=_BANNER,
        win_globs=("Prusa3D/PrusaSlicer*", "PrusaSlicer*"),
        win_exes=("prusa-slicer-console.exe", "prusa-slicer.exe"),
        mac_apps=("PrusaSlicer.app", "Original Prusa Drivers/PrusaSlicer.app"),
        linux_paths=(
            "/usr/bin/prusa-slicer",
            "/usr/local/bin/prusa-slicer",
            "/opt/PrusaSlicer/prusa-slicer",
            "/var/lib/flatpak/exports/bin/com.prusa3d.PrusaSlicer",
            "~/.local/share/flatpak/exports/bin/com.prusa3d.PrusaSlicer",
            "~/.local/bin/prusa-slicer",
        ),
        linux_appimage_glob="PrusaSlicer*.AppImage",
        win_hint="prusa-slicer-console.exe",
        mac_hint=f"PrusaSlicer.app, or the {_BUNDLE_BINARY} inside it",
        linux_hint="prusa-slicer",
    ),
    "orca": _FlavorSpec(
        name="OrcaSlicer",
        download_url="https://github.com/OrcaSlicer/OrcaSlicer/releases",
        exe_names=("orca-slicer.exe", "orca-slicer", "OrcaSlicer"),
        bundle_binary="Contents/MacOS/OrcaSlicer",
        banner_re=_ORCA_BANNER,
        win_globs=("OrcaSlicer*",),
        win_exes=("orca-slicer.exe",),
        mac_apps=("OrcaSlicer.app",),
        linux_paths=(
            "/usr/bin/orca-slicer",
            "/usr/local/bin/orca-slicer",
            "/opt/OrcaSlicer/orca-slicer",
            "/var/lib/flatpak/exports/bin/io.github.softfever.OrcaSlicer",
            "~/.local/share/flatpak/exports/bin/io.github.softfever.OrcaSlicer",
            "~/.local/bin/orca-slicer",
        ),
        linux_appimage_glob="OrcaSlicer*.AppImage",
        win_hint="orca-slicer.exe",
        mac_hint="OrcaSlicer.app, or the Contents/MacOS/OrcaSlicer inside it",
        linux_hint="orca-slicer",
    ),
    "bambu": _FlavorSpec(
        name="BambuStudio",
        download_url="https://github.com/bambulab/BambuStudio/releases",
        exe_names=("bambu-studio.exe", "bambu-studio", "BambuStudio"),
        bundle_binary="Contents/MacOS/BambuStudio",
        banner_re=_BAMBU_BANNER,
        win_globs=("Bambu Studio*", "BambuStudio*"),
        win_exes=("bambu-studio.exe",),
        mac_apps=("BambuStudio.app",),
        linux_paths=(
            "/usr/bin/bambu-studio",
            "/usr/local/bin/bambu-studio",
            "/opt/BambuStudio/bambu-studio",
            "/var/lib/flatpak/exports/bin/com.bambulab.BambuStudio",
            "~/.local/share/flatpak/exports/bin/com.bambulab.BambuStudio",
            "~/.local/bin/bambu-studio",
        ),
        linux_appimage_glob="Bambu_Studio*.AppImage",
        win_hint="bambu-studio.exe",
        mac_hint="BambuStudio.app, or the Contents/MacOS/BambuStudio inside it",
        linux_hint="bambu-studio",
    ),
}


class SlicerError(Exception):
    """A slicer binary is missing, is the wrong version, or refused to slice."""


@dataclass(frozen=True)
class Slicer:
    """A located slicer binary and whatever it says about itself."""

    path: Path
    banner: str
    release: tuple[int, int, int] | None = None
    suffix: str = ""
    flavor: SlicerFlavor = "prusa"

    @property
    def version(self) -> str:
        if self.release is None:
            return "unknown version"
        return ".".join(str(n) for n in self.release) + self.suffix

    @property
    def series(self) -> tuple[int, int] | None:
        return None if self.release is None else self.release[:2]


def slicer_display_name(flavor: SlicerFlavor) -> str:
    return _FLAVOR_SPECS[flavor].name


def _newest_first(paths: Iterable[Path]) -> list[Path]:
    """Install dirs and AppImages, newest first. String order puts 2.9.6 above 2.10.0."""

    def version(path: Path) -> list[int]:
        return [int(n) for n in _NUMBERS.findall(path.name)]

    return sorted(paths, key=version, reverse=True)


def _windows_candidates(flavor: SlicerFlavor = "prusa") -> list[Path]:
    spec = _FLAVOR_SPECS[flavor]
    # joined only when it is set, because os.path.join("", "Programs") globs the working directory
    local = os.environ.get("LOCALAPPDATA", "")
    roots = [
        os.environ.get("ProgramFiles", r"C:\Program Files"),
        os.environ.get("ProgramFiles(x86)", r"C:\Program Files (x86)"),
        os.environ.get("ProgramW6432", ""),
        os.path.join(local, "Programs") if local else "",
    ]
    found: list[Path] = []
    for root in roots:
        if not root:
            continue
        base = Path(root)
        for pattern in spec.win_globs:
            for directory in _newest_first(base.glob(pattern)):
                for exe in spec.win_exes:
                    found.append(directory / exe)
    return found


def _macos_candidates(flavor: SlicerFlavor = "prusa") -> list[Path]:
    spec = _FLAVOR_SPECS[flavor]
    apps = [Path("/Applications"), Path.home() / "Applications"]
    return [base / name / spec.bundle_binary for base in apps for name in spec.mac_apps]


def _linux_candidates(flavor: SlicerFlavor = "prusa") -> list[Path]:
    spec = _FLAVOR_SPECS[flavor]
    home = Path.home()
    fixed = [Path(p).expanduser() for p in spec.linux_paths]
    images = _newest_first((home / "Applications").glob(spec.linux_appimage_glob))
    return fixed + list(images)


def _platform_candidates(flavor: SlicerFlavor) -> list[Path]:
    if sys.platform == "win32":
        found = _windows_candidates(flavor)
    elif sys.platform == "darwin":
        found = _macos_candidates(flavor)
    else:
        found = _linux_candidates(flavor)
    return list(dict.fromkeys(found))


def slicer_candidates() -> list[Path]:
    """Standard PrusaSlicer install locations for this platform, most likely first."""
    return _platform_candidates("prusa")


def slicer_candidates_for(flavor: SlicerFlavor) -> list[Path]:
    """Standard install locations for ``flavor`` on this platform, most likely first."""
    if flavor == "prusa":
        return slicer_candidates()
    return _platform_candidates(flavor)


def _binary_hint(flavor: SlicerFlavor = "prusa") -> str:
    spec = _FLAVOR_SPECS[flavor]
    if sys.platform == "win32":
        return spec.win_hint
    if sys.platform == "darwin":
        return spec.mac_hint
    return spec.linux_hint


def _find_in_dir(directory: Path, flavor: SlicerFlavor) -> Path | None:
    spec = _FLAVOR_SPECS[flavor]
    for name in (spec.bundle_binary, *spec.exe_names):
        candidate = directory / name
        if candidate.is_file():
            return candidate
    return None


def find_slicer(explicit: Path | str | None = None, *, flavor: SlicerFlavor = "prusa") -> Path:
    """Locate a slicer binary of ``flavor``: --slicer-path, then PATH, then install dirs."""
    spec = _FLAVOR_SPECS[flavor]
    if explicit is not None:
        path = Path(explicit)
        if path.is_dir():
            matched = _find_in_dir(path, flavor)
            if matched is not None:
                return matched
            raise SlicerError(
                f"{path} is a directory with no {spec.name} binary in it. "
                f"Point --slicer-path at {_binary_hint(flavor)}."
            )
        if not path.is_file():
            raise SlicerError(f"{path}: no such file. Check --slicer-path.")
        return path

    for name in spec.exe_names:
        found = shutil.which(name)
        if found:
            return Path(found)

    for candidate in slicer_candidates_for(flavor):
        if candidate.is_file():
            return candidate

    raise SlicerError(
        f"{spec.name} not found. Pass --slicer-path, or install it from {spec.download_url}"
    )


def infer_flavor_from_path(path: Path) -> SlicerFlavor | None:
    """Best-effort flavor guess from a binary or .app path name."""
    lowered = str(path.name).lower()
    if "orca" in lowered:
        return "orca"
    if "bambu" in lowered:
        return "bambu"
    if "prusa" in lowered:
        return "prusa"
    return None


def _auto_flavor_order(project_flavor: SlicerFlavor | None) -> tuple[SlicerFlavor, ...]:
    if project_flavor == "prusa":
        return ("prusa",)
    if project_flavor == "orca":
        return ("orca", "bambu")
    if project_flavor == "bambu":
        return ("bambu", "orca")
    return SLICER_FLAVORS


def find_auto_slicer(
    explicit: Path | str | None = None,
    *,
    project_flavor: SlicerFlavor | None = None,
    requested: str = "auto",
) -> tuple[Path, SlicerFlavor | None]:
    """Locate a slicer for `auto`, honouring ``--slicer`` and project flavor."""
    if requested != "auto":
        flavor: SlicerFlavor = requested  # type: ignore[assignment]
        return find_slicer(explicit, flavor=flavor), flavor

    if explicit is not None:
        path = Path(explicit)
        if path.is_dir():
            order: list[SlicerFlavor] = []
            if project_flavor is not None:
                order.append(project_flavor)
            for candidate_flavor in SLICER_FLAVORS:
                if candidate_flavor not in order:
                    order.append(candidate_flavor)
            for candidate_flavor in order:
                matched = _find_in_dir(path, candidate_flavor)
                if matched is not None:
                    return matched, candidate_flavor
            primary = project_flavor or "prusa"
            spec = _FLAVOR_SPECS[primary]
            raise SlicerError(
                f"{path} is a directory with no {spec.name} binary in it. "
                f"Point --slicer-path at {_binary_hint(primary)}."
            )
        if not path.is_file():
            raise SlicerError(f"{path}: no such file. Check --slicer-path.")
        return path, None

    order_tuple = _auto_flavor_order(project_flavor)
    last_error: SlicerError | None = None
    for candidate_flavor in order_tuple:
        try:
            return find_slicer(None, flavor=candidate_flavor), candidate_flavor
        except SlicerError as exc:
            last_error = exc
    if len(order_tuple) == 1 and last_error is not None:
        raise last_error
    names = ", ".join(_FLAVOR_SPECS[f].name for f in order_tuple)
    raise SlicerError(
        f"No supported slicer ({names}) found. Pass --slicer-path, or install one first."
    )


def _capture(argv: list[str], timeout: float | None) -> subprocess.CompletedProcess:
    """Run a slicer binary headless. All callers need the same stdin and decoding."""
    return subprocess.run(
        argv,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        stdin=subprocess.DEVNULL,
        timeout=timeout,
    )


def _match_banner(
    text: str, flavor: SlicerFlavor
) -> tuple[tuple[int, int, int], str] | None:
    match = _FLAVOR_SPECS[flavor].banner_re.search(text)
    if match is None:
        return None
    release = (int(match.group(1)), int(match.group(2)), int(match.group(3)))
    return release, match.group(4)


def probe_slicer(
    path: Path,
    flavor: SlicerFlavor | None = "prusa",
    *,
    fallback_flavor: SlicerFlavor | None = None,
) -> Slicer:
    """Read the version banner from ``--help``."""
    try:
        done = _capture([str(path), "--help"], _PROBE_TIMEOUT)
    except subprocess.TimeoutExpired:
        target_name = _FLAVOR_SPECS[flavor].name if flavor else "a supported slicer"
        raise SlicerError(
            f"{path} did not answer --help within {_PROBE_TIMEOUT:g}s. "
            f"Check --slicer-path points at {target_name}."
        ) from None
    except OSError as exc:
        raise SlicerError(f"{path}: cannot run it ({exc.strerror or exc})") from exc

    combined = done.stdout + "\n" + done.stderr
    banner = ""
    for line in combined.splitlines():
        if line.strip():
            banner = line.strip()
            break

    if flavor is not None:
        matched = _match_banner(combined, flavor)
        if matched is None:
            return Slicer(path=path, banner=banner, flavor=flavor)
        release, suffix = matched
        return Slicer(path=path, banner=banner, release=release, suffix=suffix, flavor=flavor)

    for candidate in SLICER_FLAVORS:
        matched = _match_banner(combined, candidate)
        if matched is not None:
            release, suffix = matched
            return Slicer(
                path=path, banner=banner, release=release, suffix=suffix, flavor=candidate
            )
    inferred = infer_flavor_from_path(path) or fallback_flavor or "prusa"
    return Slicer(path=path, banner=banner, flavor=inferred)


class VersionComplaint(NamedTuple):
    """Why this build is not one `auto` is verified on, and whether that stops us."""

    message: str
    fatal: bool


def version_complaint(found: Slicer) -> VersionComplaint | None:
    """The one line to print when this build is not a version `auto` is verified on."""
    if found.flavor != "prusa":
        if found.release is not None:
            return None
        # Windows GUI-subsystem builds of OrcaSlicer/BambuStudio print nothing to --help.
        if not found.banner and sys.platform == "win32":
            return None
        spec = _FLAVOR_SPECS[found.flavor]
        said = f"it said {found.banner!r}" if found.banner else "it printed nothing"
        return VersionComplaint(
            f"{found.path} does not identify itself as {spec.name} ({said}).",
            fatal=True,
        )

    if found.release is None:
        return VersionComplaint(_unidentified(found), fatal=True)
    if found.release[:2] >= REFACTORED_SERIES:
        return VersionComplaint(
            f"PrusaSlicer {found.version} rewrote its command line argument parsing "
            f'(3.0.0-alpha11: "The whole code for parsing and evaluating the command line '
            f'arguments was completely refactored"), so vaseweld auto is unverified there.',
            fatal=True,
        )
    if found.series != VERIFIED_SERIES:
        verified = f"{VERIFIED_SERIES[0]}.{VERIFIED_SERIES[1]}.x"
        side = "older than" if found.series < VERIFIED_SERIES else "newer than"
        return VersionComplaint(
            f"PrusaSlicer {found.version} is {side} the {verified} "
            "that vaseweld auto is verified against.",
            fatal=False,
        )
    return None


def _unidentified(found: Slicer) -> str:
    said = f"it said {found.banner!r}" if found.banner else "it printed nothing"
    hint = ""
    # prusa-slicer.exe is a GUI subsystem binary: it runs, says nothing, and looks broken.
    if sys.platform == "win32" and found.path.name.lower() == "prusa-slicer.exe":
        hint = " On Windows, point --slicer-path at prusa-slicer-console.exe instead."
    return (
        f"{found.path} does not identify itself as PrusaSlicer ({said}). "
        f"vaseweld auto drives PrusaSlicer "
        f"{VERIFIED_SERIES[0]}.{VERIFIED_SERIES[1]}.x only.{hint}"
    )


def _flatten_json_config(data: dict[str, object]) -> dict[str, str]:
    flat: dict[str, str] = {}
    for key, value in data.items():
        if isinstance(value, list):
            if value:
                flat[key] = str(value[0])
        elif value is not None:
            flat[key] = str(value)
    return flat


def print_config(path: Path) -> dict[str, str]:
    """The print settings a project or a --load config carries. Empty if it carries none."""
    try:
        suffix = path.suffix.lower()
        if suffix == ".3mf":
            with zipfile.ZipFile(path) as archive:
                names = set(archive.namelist())
                if PRINT_CONFIG in names:
                    text = archive.read(PRINT_CONFIG).decode("utf-8", errors="replace")
                    found = (_PROJECT_SETTING.match(line) for line in text.splitlines())
                    return {m.group(1): m.group(2) for m in found if m}
                if ORCA_PROJECT_CONFIG in names:
                    return _flatten_json_config(read_orca_project_config(path))
                return {}
        if suffix == ".json":
            data = json.loads(path.read_text(encoding="utf-8"))
            return _flatten_json_config(data) if isinstance(data, dict) else {}
        text = path.read_text(encoding="utf-8", errors="replace")
    except (
        zipfile.BadZipFile,
        NotImplementedError,
        RuntimeError,
        OSError,
        ValueError,
        zlib.error,
        EOFError,
        ThreemfError,
    ):
        return {}
    found = (_INI_SETTING.match(line) for line in text.splitlines())
    return {m.group(1): m.group(2) for m in found if m}


def merged_config(source: Path, load: tuple[Path, ...] = ()) -> dict[str, str]:
    """What the slicer will end up loading. Each --load wins over the project."""
    # only a 3MF carries settings, and a bare mesh is megabytes of geometry worth not reading
    config = print_config(source) if source.suffix.lower() == ".3mf" else {}
    for cfg_path in load:
        config.update(print_config(cfg_path))
    return config


def _is_on(value: str | None) -> bool:
    return (value or "0").strip().lower() not in ("", "0", "false", "nil")


def supports_are_on(config: dict[str, str]) -> bool:
    """True when any Prusa, Orca, or Bambu support-generation setting is enabled."""
    return any(
        _is_on(config.get(key))
        for key in (
            "support_material",
            "support_material_enforce_layers",
            "enable_support",
            "enforce_support_layers",
        )
    )


def dropped_supports(config: dict[str, str], *, flavor: SlicerFlavor = "prusa") -> str | None:
    """Warn that the spiral pass loses the supports this profile asks for, before slicing twice."""
    if not supports_are_on(config):
        return None
    name = _FLAVOR_SPECS[flavor].name
    return (
        f"this profile has support material on. {name} refuses to slice spiral vase with "
        "supports at all, so the spiral pass is sliced without them. Supports also move the layer "
        "Zs, and the two passes have to agree on those, so this plate will probably be refused "
        "after both passes have run. Turn supports off, or pass a profile with --load that has."
    )


def normal_overrides(config: dict[str, str]) -> tuple[str, ...]:
    """Turn spiral vase off for the normal pass, and put back what normalize_fdm ate.

    Not gated on spiral vase being on in the merged config, because normalize runs as each
    --load is read: `--load vase.ini --load off.ini` still slices at 1/0/0%, and the merged
    config says the mode is off. What goes back is the config's own value, falling back to
    the default an unnamed key resolves to anyway, so when nothing turned the mode on this
    is a longer command line and the same G-code.
    """
    restored = tuple(
        f"--{key.replace('_', '-')}={config.get(key) or default}" for key, default in VASE_CLOBBERED
    )
    return NORMAL_OVERRIDES + restored


def unrecoverable_vase(config: dict[str, str], *, flavor: SlicerFlavor = "prusa") -> str | None:
    """Warn when the config *is* the vase set, so the base can only be a single wall.

    Deliberately not gated on spiral_vase/spiral_mode being on: a --load config that only
    turns the mode off leaves the settings exactly as they were, and that is the case worth
    warning about.
    """
    fingerprint = _VASE_FINGERPRINT if flavor == "prusa" else _ORCA_VASE_FINGERPRINT
    if any(config.get(key) not in vase for key, vase in fingerprint):
        return None
    name = _FLAVOR_SPECS[flavor].name
    return (
        "the settings coming in are the spiral vase set, one perimeter and no top layers or "
        "infill. A project saved with spiral vase switched on no longer records what it had "
        "before. The normal pass can only be sliced the way these read, which is a single wall "
        f"with no infill. Untick Spiral Vase in {name} and save the project again, or pass "
        "a normal profile with --load."
    )


def parse_setting(item: str, *, flavor: SlicerFlavor | None = "prusa") -> tuple[str, str]:
    """Validate and normalize ``KEY=VALUE`` for ``--set``, refusing pass-owned keys."""
    key, sep, value = item.partition("=")
    key = key.strip().replace("-", "_").lower()
    value = value.strip()
    if not sep or not key or not value:
        raise SlicerError(f"--set {item}: expected KEY=VALUE, like --set layer_height=0.25")
    name = _FLAVOR_SPECS[flavor].name if flavor is not None else "slicer"
    if not _SETTING_KEY.fullmatch(key):
        raise SlicerError(f"--set {item}: {key!r} is not a {name} setting name")
    if flavor is not None:
        owned = OWNED_SETTINGS if flavor == "prusa" else ORCA_OWNED_SETTINGS
        if key in owned:
            raise SlicerError(
                f"--set {item}: {key} is one of the settings the two passes have to own between "
                "them, because spiral vase mode and its companions are applied per pass. Set it "
                "in the profile, or in a --load config, rather than with --set."
            )
    return key, value


def setting_flag(item: str) -> str:
    """Turn ``layer_height=0.25`` into ``--layer-height=0.25``, refusing what auto owns.

    The key is taken in either spelling, underscore or dash, because the config
    block and the G-code footer say ``layer_height`` while the command line says
    ``--layer-height`` and a user meeting the flag halfway should not be refused.
    """
    key, value = parse_setting(item, flavor="prusa")
    return f"--{key.replace('_', '-')}={value}"


def partition_orca_loads(load: tuple[Path, ...]) -> tuple[list[Path], list[Path], list[Path]]:
    """Split Orca/Bambu ``--load`` JSON files into ``(machines, processes, filaments)``."""
    machines: list[Path] = []
    processes: list[Path] = []
    filaments: list[Path] = []
    for cfg_path in load:
        try:
            data = json.loads(cfg_path.read_text(encoding="utf-8"))
        except (OSError, UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise SlicerError(
                f"{cfg_path}: OrcaSlicer/BambuStudio --load expects a JSON profile ({exc})"
            ) from exc
        if not isinstance(data, dict):
            raise SlicerError(f"{cfg_path}: expected a JSON object in profile")
        kind = str(data.get("type", "")).strip().lower()
        if kind == "filament" or (
            not kind and ("filament_settings_id" in data or "filament_type" in data)
        ):
            filaments.append(cfg_path)
        elif kind == "machine" or (
            not kind and ("printer_model" in data or "machine_start_gcode" in data)
        ):
            machines.append(cfg_path)
        else:
            processes.append(cfg_path)
    return machines, processes, filaments


def _write_patched_json(
    src_json: Path | None, dst_json: Path, label: str, overrides: dict[str, str]
) -> Path:
    if src_json is not None:
        data = json.loads(src_json.read_text(encoding="utf-8"))
    else:
        data = {"type": "process", "from": "User", "name": f"vaseweld_{label}"}
    for key, value in overrides.items():
        existing = data.get(key)
        if isinstance(existing, list):
            data[key] = [value] * max(1, len(existing))
        else:
            data[key] = value
    dst_json.write_text(json.dumps(data, indent=4, sort_keys=True) + "\n", encoding="utf-8")
    return dst_json


def stage_orca_pass(
    source: Path,
    stagedir: Path,
    label: str,
    overrides: dict[str, str],
    load: tuple[Path, ...] = (),
) -> tuple[Path, tuple[Path, ...], tuple[Path, ...]]:
    """Prepare the patched `.3mf` and/or JSON profiles for one Orca/Bambu pass."""
    machines, processes, filaments = partition_orca_loads(load) if load else ([], [], [])
    if source.suffix.lower() == ".3mf":
        staged_3mf = stagedir / f"{source.stem}-{label}.3mf"
        patch_orca_project_3mf(source, staged_3mf, overrides)
        if processes:
            patched_proc = _write_patched_json(
                processes[-1], stagedir / f"{source.stem}-{label}-process.json", label, overrides
            )
            settings_files = tuple([*machines, *processes[:-1], patched_proc])
        else:
            settings_files = tuple(machines)
        return staged_3mf, settings_files, tuple(filaments)

    patched_proc = _write_patched_json(
        processes[-1] if processes else None,
        stagedir / f"{source.stem}-{label}-process.json",
        label,
        overrides,
    )
    settings_files = tuple([*machines, *processes[:-1], patched_proc])
    return source, settings_files, tuple(filaments)


def slicer_argv(
    found: Slicer,
    source: Path,
    destination: Path,
    *,
    overrides: tuple[str, ...] = (),
    load: tuple[Path, ...] = (),
    settings: tuple[str, ...] = (),
) -> list[str]:
    """The exact command line one PrusaSlicer pass runs. Asserted verbatim by the tests."""
    argv = [str(found.path), "--export-gcode"]
    for config in load:
        argv += ["--load", str(config)]
    argv += list(overrides)
    argv += list(settings)
    argv += ["--output", str(destination), str(source)]
    return argv


def orca_slicer_argv(
    found: Slicer,
    source: Path,
    destination: Path,
    *,
    plate: int = 1,
    settings_files: tuple[Path, ...] = (),
    filament_files: tuple[Path, ...] = (),
) -> list[str]:
    """The exact command line one OrcaSlicer / BambuStudio pass runs."""
    argv = [str(found.path), "--slice", str(plate)]
    if settings_files:
        argv += ["--load-settings", ";".join(str(p) for p in settings_files)]
    if filament_files:
        argv += ["--load-filaments", ";".join(str(p) for p in filament_files)]
    argv += ["--export-3mf", str(destination), str(source)]
    return argv


def quoted(argv: list[str]) -> str:
    """A command line the user can paste back into their own shell."""
    if sys.platform == "win32":
        return subprocess.list2cmdline(argv)
    return shlex.join(argv)


def _execute_slice(
    found: Slicer,
    source: Path,
    destination: Path,
    argv: list[str],
    *,
    timeout: float | None = None,
    echo: "object" = None,
) -> Path:
    if echo is not None:
        print(f"  $ {quoted(argv)}", file=echo)
    # A leftover from an earlier --keep-slices run is not evidence of success.
    try:
        destination.unlink(missing_ok=True)
    except OSError as exc:
        raise SlicerError(f"{destination}: cannot replace it ({exc.strerror or exc})") from exc
    name = _FLAVOR_SPECS[found.flavor].name
    try:
        done = _capture(argv, timeout)
    except subprocess.TimeoutExpired:
        raise SlicerError(
            f"{name} did not finish within {timeout:g}s. "
            "Raise --slicer-timeout, or slice by hand and use `vaseweld weld`."
        ) from None
    except OSError as exc:
        raise SlicerError(f"{found.path}: cannot run it ({exc.strerror or exc})") from exc

    if echo is not None:
        for stream in (done.stdout, done.stderr):
            for line in stream.splitlines():
                if line.strip():
                    print(f"  {line.rstrip()}", file=echo)

    # Slicers can exit 0 after an error (e.g. out-of-volume) and write nothing,
    # so the return code alone cannot tell us whether a pass worked.
    if done.returncode != 0 or not destination.is_file():
        raise SlicerError(_slice_failure_message(found, source, done))
    return destination


def run_slice(
    found: Slicer,
    source: Path,
    destination: Path,
    *,
    overrides: tuple[str, ...] = (),
    load: tuple[Path, ...] = (),
    settings: tuple[str, ...] = (),
    timeout: float | None = None,
    echo: "object" = None,
) -> Path:
    """Run one PrusaSlicer pass. Require both a successful exit and a generated file."""
    argv = slicer_argv(
        found, source, destination, overrides=overrides, load=load, settings=settings
    )
    return _execute_slice(found, source, destination, argv, timeout=timeout, echo=echo)


def run_orca_slice(
    found: Slicer,
    source: Path,
    destination: Path,
    *,
    plate: int = 1,
    settings_files: tuple[Path, ...] = (),
    filament_files: tuple[Path, ...] = (),
    timeout: float | None = None,
    echo: "object" = None,
) -> Path:
    """Run one OrcaSlicer / BambuStudio pass exporting a sliced ``.gcode.3mf``."""
    argv = orca_slicer_argv(
        found,
        source,
        destination,
        plate=plate,
        settings_files=settings_files,
        filament_files=filament_files,
    )
    return _execute_slice(found, source, destination, argv, timeout=timeout, echo=echo)


def _slice_failure_message(found: Slicer, source: Path, done: subprocess.CompletedProcess) -> str:
    name = _FLAVOR_SPECS[found.flavor].name
    detail = _last_meaningful_line(done.stderr) or _last_meaningful_line(done.stdout)
    status = "failed" if done.returncode != 0 else "produced no G-code"
    head = f"{name} {status} for {source.name} (exit {done.returncode})"
    if not detail:
        return f"{head}. It printed nothing; run {found.path} on the file by hand to see why."
    return f"{head}: {detail}"


def _last_meaningful_line(text: str) -> str:
    """The slicer's reason is the last non-progress line it printed."""
    for line in reversed(text.splitlines()):
        line = line.strip()
        if line and not re.match(r"^\d+\s*=>", line):
            return line
    return ""
