"""Command line entry point for vaseweld."""

from __future__ import annotations

import argparse
import json
import math
import os
import sys
import tempfile
from dataclasses import asdict
from pathlib import Path
from typing import Callable

from . import __version__
from .bgcode import BgcodeError, encode as encode_bgcode
from .compat import CompatError, check_compatible
from .files import atomic_write_bytes, atomic_write_text
from .parser import GcodeError, GcodeFile, parse_file
from .preflight import PreflightError, check_plate
from .preview import write as write_preview
from .slicer import (
    ORCA_NORMAL_OVERRIDES,
    ORCA_SPIRAL_OVERRIDES,
    SPIRAL_VASE_OVERRIDES,
    SlicerError,
    SlicerFlavor,
    dropped_supports,
    find_auto_slicer,
    infer_flavor_from_path,
    merged_config,
    normal_overrides,
    parse_setting,
    partition_orca_loads,
    probe_slicer,
    run_orca_slice,
    run_slice,
    slicer_display_name,
    stage_orca_pass,
    supports_are_on,
    unrecoverable_vase,
    version_complaint,
)
from .threemf import (
    ThreemfError,
    detect_project_flavor,
    is_gcode_3mf,
    repack_gcode_3mf,
    selected_plate,
)
from .validate import check as run_check
from .weld import WeldError, range_error, weld

EXIT_OK = 0
EXIT_PROBLEMS = 1
EXIT_USAGE = 2

_EPILOG = r"""With PrusaSlicer, OrcaSlicer, or BambuStudio installed, one command does it all:

  vaseweld auto project.3mf --at 12.4 -o out.gcode
  vaseweld auto vase_orca.3mf --at 6.0 -o vase-hybrid.gcode.3mf

Or slice the same plate twice yourself, once with Spiral Vase off and once on, then:

  vaseweld layers body.gcode
  vaseweld weld --normal base.gcode --vase body.gcode --at 12.4 -o out.gcode
  vaseweld check out.gcode
  vaseweld preview out.gcode

Repeat --at to alternate again, so a solid base, a vase body and a solid lid is:

  vaseweld weld --normal base.gcode --vase body.gcode --at 12.4 --at 30 -o out.gcode

The output always uses relative extrusion (M83). Absolute-E inputs are converted.

As a slicer post-processing script, leave out the side the slicer is producing and
let it append the temporary file path:

  vaseweld weld --normal C:\prints\base.gcode --at 12.4
"""


def _finite(what: str, *, positive: bool = False) -> "Callable[[str], float]":
    """An argparse type that refuses nan, which slips past any pair of one-sided comparisons."""

    def parse(text: str) -> float:
        try:
            value = float(text)
        except ValueError:
            value = math.nan
        if not math.isfinite(value) or (positive and value <= 0):
            raise argparse.ArgumentTypeError(f"{what}, got {text!r}")
        return value

    return parse


def _positive_int(text: str) -> int:
    try:
        value = int(text)
    except ValueError:
        value = 0
    if value < 1:
        raise argparse.ArgumentTypeError(f"plate number must be a positive integer, got {text!r}")
    return value


def _add_plate_option(cmd: argparse.ArgumentParser) -> None:
    cmd.add_argument(
        "--plate",
        type=_positive_int,
        metavar="N",
        help="1-based plate number to read or slice in a multi-plate .3mf / .gcode.3mf",
    )


def _add_weld_options(cmd: argparse.ArgumentParser) -> None:
    """Options that mean the same thing to `weld` and to `auto`."""
    cmd.add_argument(
        "--at",
        required=True,
        type=_finite("cut height must be a number of mm"),
        metavar="Z",
        action="append",
        help="cut height in mm; repeat it to alternate again, so two cuts give a "
        "solid base, a vase body and a solid lid",
    )
    cmd.add_argument(
        "--vase-first",
        action="store_true",
        help="start with the vase part below the first cut instead of the normal part",
    )
    cmd.add_argument(
        "--start-flow",
        type=float,
        metavar="RATIO",
        help="flow ratio the vase transition layer ramps up from "
        "(default: spiral_starting_flow_ratio from the vase file, else 0.8)",
    )
    cmd.add_argument(
        "--finish-flow",
        type=float,
        metavar="RATIO",
        help="flow ratio the last vase layer ramps down to "
        "(default: spiral_finishing_flow_ratio from the vase file, else 0.25)",
    )
    cmd.add_argument(
        "--no-seam-retract",
        action="store_true",
        help="do not retract before the seam travel; the retraction state is still matched",
    )
    cmd.add_argument(
        "--pressure-advance",
        type=_finite("pressure advance must be a finite number of seconds"),
        default=0.0,
        metavar="SECONDS",
        help="opt-in arc-length volumetric pressure-advance constant in seconds across "
        "transition layers (default: 0, disabled)",
    )
    cmd.add_argument(
        "--scarf-length",
        type=_finite("scarf length must be a finite number of mm"),
        default=0.0,
        metavar="MM",
        help="opt-in tapered scarf-joint Z/E ramp length in mm across transition layers "
        "(default: 0, disabled)",
    )
    cmd.add_argument(
        "--dry-run",
        action="store_true",
        help="report the plan and write nothing",
    )
    cmd.add_argument(
        "--force",
        action="store_true",
        help="weld even if the two files disagree on printer or plate settings",
    )
    _add_plate_option(cmd)


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="vaseweld",
        description="Weld two G-code files sliced from the same plate at a chosen Z height.",
        epilog=_EPILOG,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("--version", action="version", version=f"vaseweld {__version__}")
    sub = parser.add_subparsers(dest="command", required=True)

    weld_cmd = sub.add_parser(
        "weld",
        help="splice a normal slice and a vase slice at a Z height",
        description="Splice a normal slice and a spiral vase slice at a Z height.",
    )
    weld_cmd.add_argument(
        "--normal", type=Path, help="the non-vase slice (.gcode, .bgcode, .gcode.3mf)"
    )
    weld_cmd.add_argument(
        "--vase", type=Path, help="the spiral vase slice (.gcode, .bgcode, .gcode.3mf)"
    )
    weld_cmd.add_argument(
        "-o", "--output", type=Path, help="file to write (.gcode, .bgcode, or .gcode.3mf)"
    )
    weld_cmd.add_argument(
        "gcode",
        nargs="?",
        type=Path,
        help="the file a slicer post-processing hook just produced; it takes whichever "
        "of --normal or --vase you left out, and is rewritten in place unless -o is given",
    )
    _add_weld_options(weld_cmd)

    auto_cmd = sub.add_parser(
        "auto",
        help="slice a project twice with PrusaSlicer, OrcaSlicer, or BambuStudio and weld",
        description="Slice one project twice (normal and spiral vase) with PrusaSlicer, "
        "OrcaSlicer, or BambuStudio, and weld them.",
    )
    auto_cmd.add_argument(
        "project",
        type=Path,
        help="a .3mf project, or any model file the slicer opens (.stl, .obj, .step)",
    )
    auto_cmd.add_argument(
        "-o",
        "--output",
        type=Path,
        help="file to write (default: PROJECT-vaseweld.gcode for PrusaSlicer, "
        "PROJECT-vaseweld.gcode.3mf for OrcaSlicer/BambuStudio)",
    )
    _add_weld_options(auto_cmd)
    auto_cmd.add_argument(
        "--slicer",
        choices=("auto", "prusa", "orca", "bambu"),
        default="auto",
        help="slicer backend to drive (default: auto, matching the .3mf project flavor first)",
    )
    auto_cmd.add_argument(
        "--load",
        type=Path,
        action="append",
        metavar="CONFIG",
        help="a slicer config to slice with (.ini for PrusaSlicer, .json for Orca/Bambu); "
        "repeat it to layer several",
    )
    auto_cmd.add_argument(
        "--set",
        dest="settings",
        action="append",
        metavar="KEY=VALUE",
        help="pass one slicer setting to both passes, so changing a number needs no config file; "
        "repeat it to set several. Refused for the settings the two passes own between them",
    )
    auto_cmd.add_argument(
        "--slicer-path",
        type=Path,
        metavar="PATH",
        help="the slicer binary or .app bundle, if it is not on PATH or in a standard install dir",
    )
    auto_cmd.add_argument(
        "--force-slicer-version",
        action="store_true",
        help="run against a slicer version auto is not verified on",
    )
    auto_cmd.add_argument(
        "--slicer-timeout",
        type=_finite("timeout must be a positive number of seconds", positive=True),
        metavar="SECONDS",
        help="give up on a slicing pass after this long (default: wait)",
    )
    auto_cmd.add_argument(
        "--keep-slices",
        type=Path,
        metavar="DIR",
        help="write the two intermediate slices here instead of a temporary directory",
    )
    auto_cmd.add_argument(
        "--verbose",
        action="store_true",
        help="print each slicer command line and everything it prints",
    )

    preview_cmd = sub.add_parser(
        "preview",
        help="write a self-contained HTML page you can open and scrub through",
        description="Draw the toolpath into one HTML file: no server, no dependencies.",
    )
    preview_cmd.add_argument("file", type=Path, help="G-code or .gcode.3mf file to draw")
    preview_cmd.add_argument("-o", "--output", type=Path, help="defaults to FILE.html")
    _add_plate_option(preview_cmd)

    layers_cmd = sub.add_parser(
        "layers",
        help="list the layer heights a file can be cut at",
        description="Report the Z ladder, so you can pick a cut without guessing.",
    )
    layers_cmd.add_argument("file", type=Path, help="G-code or .gcode.3mf file to inspect")
    layers_cmd.add_argument(
        "--all", action="store_true", help="print every layer, not just the summary"
    )
    _add_plate_option(layers_cmd)

    check_cmd = sub.add_parser(
        "check",
        help="verify a G-code file is coherent enough to print",
        description="Verify Z, extrusion, retractions and the temperature timeline.",
    )
    check_cmd.add_argument("file", type=Path, help="G-code or .gcode.3mf file to check")
    check_cmd.add_argument("--json", action="store_true", help="print a machine-readable report")
    _add_plate_option(check_cmd)
    return parser


def _validate_flow(name: str, value: float | None) -> None:
    if value is not None and not 0.0 <= value <= 1.0:
        raise WeldError(f"{name} must be between 0 and 1, got {value}")


def _validate_transition_options(pressure_advance: float, scarf_length: float) -> None:
    if not 0.0 <= pressure_advance <= 2.0:
        raise WeldError(f"--pressure-advance must be between 0 and 2 s, got {pressure_advance}")
    if scarf_length < 0.0:
        raise WeldError(f"--scarf-length must be non-negative, got {scarf_length}")


def _wants_3mf_output(output: Path) -> bool:
    return output.suffix.lower() == ".3mf"


def _wants_bgcode_output(output: Path) -> bool:
    return output.suffix.lower() == ".bgcode"


def _same_file(left: Path, right: Path) -> bool:
    """Recognize existing hard links as well as spellings of a not-yet-written file."""
    try:
        if left.samefile(right):
            return True
    except OSError:
        pass
    spelling = os.path.normcase(os.path.realpath(left))
    return spelling == os.path.normcase(os.path.realpath(right))


def _reject_unwritable_output(output: Path, taken: tuple[tuple[Path, str], ...]) -> None:
    """auto spends two slicing runs before it writes anything, so look at the target first."""
    if output.is_dir():
        raise GcodeError(f"{output} is a directory. Give -o a file name.")
    if not output.parent.is_dir():
        raise GcodeError(f"{output}: cannot write (no such directory {output.parent})")
    for path, what in taken:
        if _same_file(output, path):
            raise GcodeError(f"{output} is {what}. Give -o a different name.")


def _resolve_inputs(args: argparse.Namespace) -> tuple[Path, Path, Path]:
    """Work out the two inputs and the destination, honouring a trailing hook file."""
    normal, vase, output = args.normal, args.vase, args.output
    if args.gcode is not None:
        if normal is not None and vase is not None:
            raise WeldError(
                f"--normal and --vase are both set, so {args.gcode} has no role. "
                "Drop one of them when a slicer passes the file it just wrote."
            )
        if normal is None:
            normal = args.gcode
        else:
            vase = args.gcode
        output = output or args.gcode
    if normal is None or vase is None:
        raise WeldError(
            "need both slices: pass --normal and --vase, or pass one of them plus the "
            "file a slicer post-processing hook hands over as the last argument"
        )
    if output is None:
        raise WeldError("no destination: pass -o/--output")
    return normal, vase, output


def _pick_3mf_template(output: Path, normal_path: Path, vase_path: Path) -> Path | None:
    if not _wants_3mf_output(output):
        return None
    if is_gcode_3mf(normal_path):
        return normal_path
    if is_gcode_3mf(vase_path):
        return vase_path
    raise WeldError(
        f"{output}: cannot write a .gcode.3mf package without a .gcode.3mf input to use "
        "as template. Pass a sliced .gcode.3mf input, or give -o a .gcode name."
    )


def _run_weld(args: argparse.Namespace, out: "object") -> int:
    _validate_flow("--start-flow", args.start_flow)
    _validate_flow("--finish-flow", args.finish_flow)
    _validate_transition_options(args.pressure_advance, args.scarf_length)
    normal_path, vase_path, output = _resolve_inputs(args)
    template_3mf = _pick_3mf_template(output, normal_path, vase_path)
    normal = parse_file(normal_path, plate=args.plate)
    vase = parse_file(vase_path, plate=args.plate)
    repack_plate = selected_plate(template_3mf, args.plate) if template_3mf is not None else None
    return _weld_files(
        args, out, normal, vase, output, template_3mf=template_3mf, plate=repack_plate
    )


def _weld_files(
    args: argparse.Namespace,
    out: "object",
    normal: GcodeFile,
    vase: GcodeFile,
    output: Path,
    *,
    template_3mf: Path | None = None,
    plate: int | None = None,
) -> int:
    """Weld two parsed files and report. Shared by `weld` and `auto`."""
    try:
        check_compatible(normal, vase, cut_zs=args.at)
    except CompatError as exc:
        if not args.force:
            raise
        print(f"warning: {exc}", file=sys.stderr)
        print("warning: continuing because --force was given", file=sys.stderr)

    result = weld(
        normal,
        vase,
        args.at,
        first_role="vase" if args.vase_first else "normal",
        start_flow=args.start_flow,
        finish_flow=args.finish_flow,
        seam_retract=not args.no_seam_retract,
        pressure_advance=args.pressure_advance,
        scarf_length=args.scarf_length,
    )

    if not args.dry_run:
        text = result.newline.join(result.lines) + result.newline
        try:
            if template_3mf is not None:
                repack_gcode_3mf(
                    template_3mf,
                    text,
                    output,
                    plate=plate or 1,
                    filament_mm=result.filament_mm,
                    filament_g=result.filament_g,
                )
            elif _wants_bgcode_output(output):
                atomic_write_bytes(output, encode_bgcode(text))
            else:
                atomic_write_text(output, text, newline="")
        except (OSError, BgcodeError) as exc:
            detail = getattr(exc, "strerror", None) or exc
            raise GcodeError(f"{output}: cannot write ({detail})") from exc

    for line in result.summary():
        print(line, file=out)
    verb = "would write" if args.dry_run else "wrote"
    print(f"{verb} {output} ({len(result.lines)} lines)", file=out)
    for warning in result.warnings:
        print(f"warning: {warning}", file=sys.stderr)
    if result.stats_removed:
        print(
            "note: removed "
            + " and ".join(result.stats_removed)
            + ", which cannot be recomputed from these two files",
            file=sys.stderr,
        )
    destination = os.environ.get("SLIC3R_PP_OUTPUT_NAME")
    if destination:
        print(f"slicer will save it as {destination}", file=out)
    return EXIT_OK


def _mode_divergence(
    normal: GcodeFile, vase: GcodeFile, slicer_name: str = "PrusaSlicer"
) -> str | None:
    """The two passes are meant to differ in exactly one setting. Check the slicer agreed."""
    key = (
        "spiral_vase"
        if "spiral_vase" in normal.config or "spiral_vase" in vase.config
        else "spiral_mode"
    )
    modes = (normal.config.get(key), vase.config.get(key))
    if None in modes or modes == ("0", "1"):
        return None
    if modes == ("1", "0"):
        what = "the normal pass came out as a vase and the spiral vase pass came out normal"
    else:
        both = "as a vase" if modes == ("1", "1") else "with spiral vase off"
        what = f"both passes were sliced {both}"
    return (
        f"{what} ({key}={modes[0]} and {modes[1]}), so there is nothing to weld. "
        f"{slicer_name} did not take the override; run with --verbose to see the command line "
        "it was given."
    )


def _ladder_cause(normal: GcodeFile, slicer_name: str = "PrusaSlicer") -> str:
    """What moved the Zs apart. Supports first: the spiral pass is never sliced with them."""
    if supports_are_on(normal.config):
        return (
            "The normal pass was sliced with support material and the spiral vase pass cannot be, "
            f"because {slicer_name} refuses that combination, and supports move the layer Zs. Turn "
            "supports off for this plate."
        )
    return "Adaptive or variable layer height does this; slice at a fixed layer height."


def _ladder_divergence(
    normal: GcodeFile, vase: GcodeFile, tail: str = "", slicer_name: str = "PrusaSlicer"
) -> str | None:
    """Why these two slices cannot be welded, if their Z ladders are not the same one."""
    a, b = _ladder(normal), _ladder(vase)
    if a == b:
        return None
    head = (
        "the two slices disagree about layer Z, so welding them would produce a "
        "plausible-looking file that does not print. "
    )
    for index, (left, right) in enumerate(zip(a, b), start=1):
        if left != right:
            return (
                f"{head}Layer {index} is Z {left:.3f} in the normal pass and "
                f"Z {right:.3f} in the spiral vase pass. "
                f"{_ladder_cause(normal, slicer_name)}{tail}"
            )
    return (
        f"{head}The normal pass has {len(a)} layers and the spiral vase pass {len(b)}, "
        f"agreeing up to the shorter of the two.{tail}"
    )


class _SliceDir:
    """Where the two passes land: a kept directory, or one that is cleaned up."""

    def __init__(self, keep: Path | None) -> None:
        self._keep = keep
        self._temp: tempfile.TemporaryDirectory | None = None

    def __enter__(self) -> Path:
        if self._keep is not None:
            try:
                self._keep.mkdir(parents=True, exist_ok=True)
            except OSError as exc:
                raise GcodeError(
                    f"{self._keep}: cannot use for --keep-slices ({exc.strerror or exc})"
                ) from exc
            return self._keep
        # a transient file lock on Windows must not turn a finished weld into a traceback
        self._temp = tempfile.TemporaryDirectory(prefix="vaseweld-", ignore_cleanup_errors=True)
        return Path(self._temp.name)

    def __exit__(self, *exc_info) -> None:
        if self._temp is not None:
            self._temp.cleanup()


def _preliminary_flavor(
    requested: str, project_flavor: SlicerFlavor | None, slicer_path: Path | None
) -> SlicerFlavor:
    if requested != "auto":
        return requested  # type: ignore[return-value]
    if project_flavor is not None:
        return project_flavor
    if slicer_path is not None:
        return infer_flavor_from_path(slicer_path) or "prusa"
    return "prusa"


def _run_auto(args: argparse.Namespace, out: "object") -> int:
    _validate_flow("--start-flow", args.start_flow)
    _validate_flow("--finish-flow", args.finish_flow)
    _validate_transition_options(args.pressure_advance, args.scarf_length)
    project: Path = args.project
    # before the default output name is built from it, because "." has no stem to build one from
    plate = check_plate(project, plate=args.plate)
    project_flavor = detect_project_flavor(project)  # type: ignore[assignment]

    load = tuple(args.load or ())
    for config_file in load:
        if not config_file.is_file():
            raise SlicerError(f"{config_file}: no such config file. Check --load.")

    # parsed here, before anything runs, so a bad key or an owned setting costs
    # nothing: both passes would carry it, and a refusal after pass 1 is waste
    raw_settings = tuple(args.settings or ())
    hint_flavor = _preliminary_flavor(args.slicer, project_flavor, args.slicer_path)
    for item in raw_settings:
        parse_setting(item, flavor=hint_flavor)

    slicer_path, detected_flavor = find_auto_slicer(
        args.slicer_path, project_flavor=project_flavor, requested=args.slicer
    )
    found = probe_slicer(slicer_path, flavor=detected_flavor, fallback_flavor=project_flavor)
    parsed_settings = tuple(parse_setting(item, flavor=found.flavor) for item in raw_settings)

    is_orca_bambu = found.flavor in ("orca", "bambu")
    default_ext = ".gcode.3mf" if is_orca_bambu else ".gcode"
    output = args.output or project.with_name(f"{project.stem}-vaseweld{default_ext}")
    protected = (
        (project, "the project itself"),
        *((config_file, "a --load config") for config_file in load),
    )
    if is_orca_bambu and load:
        partition_orca_loads(load)

    complaint = version_complaint(found)
    if complaint is not None:
        if complaint.fatal and not args.force_slicer_version:
            raise SlicerError(f"{complaint.message} Pass --force-slicer-version to run anyway.")
        print(f"warning: {complaint.message}", file=sys.stderr)

    print(f"slicer: {found.path} ({found.version})", file=out)
    print(plate.describe(), file=out)
    echo = out if args.verbose else None

    config = merged_config(project, load)
    for warning in (
        unrecoverable_vase(config, flavor=found.flavor),
        dropped_supports(config, flavor=found.flavor),
    ):
        if warning is not None:
            print(f"warning: {warning}", file=sys.stderr)

    slicer_name = slicer_display_name(found.flavor)
    slice_plate = (args.plate or plate.plate_id or 1) if is_orca_bambu else None
    prusa_settings = tuple(f"--{k.replace('_', '-')}={v}" for k, v in parsed_settings)
    user_overrides = dict(parsed_settings)

    with _SliceDir(args.keep_slices) as workdir:
        # said before the first pass runs, so a pass that fails still says where to look
        if args.keep_slices is not None:
            print(f"keeping both slices in {workdir}", file=out)
        pass_ext = ".gcode.3mf" if is_orca_bambu else ".gcode"
        normal_path = workdir / f"{project.stem}-normal{pass_ext}"
        vase_path = workdir / f"{project.stem}-spiral{pass_ext}"
        for destination in (normal_path, vase_path):
            _reject_unwritable_output(destination, protected)
        # after the workdir exists, because -o inside --keep-slices is a reasonable thing to ask for
        _reject_unwritable_output(
            output,
            (
                *protected,
                (normal_path, "where the normal pass goes"),
                (vase_path, "where the spiral vase pass goes"),
            ),
        )
        if not is_orca_bambu and _wants_3mf_output(output):
            raise WeldError(
                f"{output}: PrusaSlicer exports plain G-code, not .gcode.3mf. "
                "Give -o a .gcode name, or use --slicer orca/bambu."
            )

        normal: GcodeFile | None = None
        with tempfile.TemporaryDirectory(
            prefix="vaseweld-stage-", ignore_cleanup_errors=True
        ) as stage_name:
            stagedir = Path(stage_name)
            passes = (
                (
                    normal_path,
                    "normal",
                    normal_overrides(config),
                    {**user_overrides, **ORCA_NORMAL_OVERRIDES},
                ),
                (
                    vase_path,
                    "spiral vase",
                    SPIRAL_VASE_OVERRIDES,
                    {**user_overrides, **ORCA_SPIRAL_OVERRIDES},
                ),
            )
            for step, (destination, label, prusa_ov, orca_ov) in enumerate(passes, start=1):
                # a pass takes minutes; say so before blocking, even down a pipe
                print(f"pass {step}/2 {label}", file=out, flush=True)
                if is_orca_bambu:
                    assert slice_plate is not None
                    pass_src, settings_files, filament_files = stage_orca_pass(
                        project, stagedir, label.replace(" ", "_"), orca_ov, load=load
                    )
                    run_orca_slice(
                        found,
                        pass_src,
                        destination,
                        plate=slice_plate,
                        settings_files=settings_files,
                        filament_files=filament_files,
                        timeout=args.slicer_timeout,
                        echo=echo,
                    )
                else:
                    run_slice(
                        found,
                        project,
                        destination,
                        overrides=prusa_ov,
                        load=load,
                        settings=prusa_settings,
                        timeout=args.slicer_timeout,
                        echo=echo,
                    )
                if step == 1:
                    # The second pass is minutes away and its ladder has to agree with
                    # this one anyway, so a cut that cannot land should say so now. The
                    # message names the project: the slice it was measured on sits in a
                    # directory that is deleted on the way out of this block.
                    normal = parse_file(destination, plate=slice_plate)
                    for requested in args.at:
                        error = range_error(normal, requested, project.name)
                        if error is not None:
                            raise WeldError(error)

        assert normal is not None
        vase = parse_file(vase_path, plate=slice_plate)
        look = (
            f" Both passes are in {workdir}."
            if args.keep_slices is not None
            else " Re-run with --keep-slices to look at both passes."
        )
        divergence = _ladder_divergence(normal, vase, look, slicer_name) or _mode_divergence(
            normal, vase, slicer_name
        )
        if divergence is not None:
            raise WeldError(divergence)
        for line in _ladder_report(vase, project.name):
            print(line, file=out)
        template_3mf = normal_path if (is_orca_bambu and _wants_3mf_output(output)) else None
        return _weld_files(
            args,
            out,
            normal,
            vase,
            output,
            template_3mf=template_3mf,
            plate=slice_plate if template_3mf is not None else None,
        )


def _run_preview(args: argparse.Namespace, out: "object") -> int:
    destination = args.output or args.file.with_suffix(".html")
    if _same_file(destination, args.file):
        raise GcodeError(f"{destination} is the G-code file itself. Give -o a different name.")
    try:
        written = write_preview(destination, args.file, plate=args.plate)
    except OSError as exc:
        raise GcodeError(f"{destination}: cannot write ({exc.strerror or exc})") from exc
    size = written.stat().st_size / 1024
    print(f"wrote {written} ({size:.0f} KB), open it in any browser", file=out)
    return EXIT_OK


def _ladder(gcode: GcodeFile) -> list[float]:
    return [layer.z for layer in gcode.layers]


def _ladder_report(gcode: GcodeFile, name: str | None = None) -> list[str]:
    """What `layers` prints about a file, minus the per-layer listing."""
    zs = _ladder(gcode)
    steps = {round(b - a, 4) for a, b in zip(zs, zs[1:])}
    lines = [f"{name or gcode.path.name}: {len(zs)} layers, Z {zs[0]:.3f} to {zs[-1]:.3f}"]
    if len(steps) == 1:
        lines.append(f"layer height: {next(iter(steps)):.3f} mm")
    else:
        lines.append(
            f"layer height: varies, {min(steps):.3f} to {max(steps):.3f} mm. "
            "Slice both files at a fixed layer height before welding."
        )
    lines.append(f"weldable range: Z {zs[1]:.3f} to {zs[-1]:.3f} (layers 2 to {len(zs)})")
    return lines


def _run_layers(args: argparse.Namespace, out: "object") -> int:
    gcode = parse_file(args.file, plate=args.plate)
    for line in _ladder_report(gcode):
        print(line, file=out)
    if args.all:
        for layer in gcode.layers:
            print(f"  layer {layer.index:4d}  Z {layer.z:.3f}", file=out)
    return EXIT_OK


def _run_check(args: argparse.Namespace, out: "object") -> int:
    report = run_check(args.file, plate=args.plate)
    if args.json:
        data = {**asdict(report), "path": str(report.path), "ok": report.ok}
        print(json.dumps(data), file=out)
    else:
        print(report.summary(), file=out)
        for problem in report.problems:
            print(problem, file=out)
    return EXIT_OK if report.ok else EXIT_PROBLEMS


def main(argv: list[str] | None = None, out: "object" = None) -> int:
    out = out or sys.stdout
    args = _build_parser().parse_args(argv)
    try:
        if args.command == "weld":
            return _run_weld(args, out)
        if args.command == "auto":
            return _run_auto(args, out)
        if args.command == "layers":
            return _run_layers(args, out)
        if args.command == "preview":
            return _run_preview(args, out)
        return _run_check(args, out)
    except (GcodeError, CompatError, WeldError, PreflightError, SlicerError, ThreemfError) as exc:
        print(f"vaseweld: {exc}", file=sys.stderr)
        return EXIT_USAGE
    except KeyboardInterrupt:
        print("vaseweld: interrupted", file=sys.stderr)
        return EXIT_USAGE


if __name__ == "__main__":
    sys.exit(main())
