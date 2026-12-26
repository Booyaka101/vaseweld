"""Generate the G-code cases the Klipper simulation compares.

For each direction it writes four files: the two slicer originals, the splice a
person gets by pasting the two files together in a text editor, and the vaseweld
weld. `run.sh` then feeds all of them to Klipper's own motion planner.
"""

from __future__ import annotations

import argparse
import os
import re
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CUT_Z = 3.0
CUT_LAYER = 15  # Z 3.0 at 0.2 mm layers
SECOND_CUT_Z = 4.6  # layer 23, for the solid base / vase body / solid lid case

PAIRS = {
    "absolute": (
        "klipper_absolute_normal_6mm.gcode",
        "klipper_absolute_vase_6mm.gcode",
    ),
    "relative": ("klipper_normal_6mm.gcode", "klipper_vase_6mm.gcode"),
}

_LAYER_CHANGE = re.compile(r"^\s*;\s*(LAYER_CHANGE|CHANGE_LAYER)\s*$", re.IGNORECASE)


def find_vaseweld() -> str:
    env = os.environ.get("VASEWELD_BIN")
    if env:
        return env
    exe = "vaseweld.exe" if os.name == "nt" else "vaseweld"
    for profile in ("release", "debug"):
        cand = ROOT / "target" / profile / exe
        if cand.is_file():
            return str(cand)
    found = shutil.which("vaseweld")
    if found:
        return found
    raise FileNotFoundError(
        "vaseweld binary not found. Run `cargo build --release` or set VASEWELD_BIN."
    )


def naive_splice(normal_path: Path, vase_path: Path) -> list[str]:
    """What a text editor gives you: keep one file up to the cut, paste the other on."""
    normal_lines = normal_path.read_text(encoding="utf-8").splitlines()
    vase_lines = vase_path.read_text(encoding="utf-8").splitlines()
    normal_starts = [i for i, line in enumerate(normal_lines) if _LAYER_CHANGE.match(line)]
    vase_starts = [i for i, line in enumerate(vase_lines) if _LAYER_CHANGE.match(line)]
    return normal_lines[: normal_starts[CUT_LAYER - 1]] + vase_lines[vase_starts[CUT_LAYER - 1] :]


def run_weld(
    binary: str,
    normal_path: Path,
    vase_path: Path,
    cuts: list[float],
    out_path: Path,
    *,
    vase_first: bool = False,
) -> None:
    argv = [binary, "weld", "--normal", str(normal_path), "--vase", str(vase_path)]
    for cut in cuts:
        argv += ["--at", str(cut)]
    if vase_first:
        argv.append("--vase-first")
    argv += ["-o", str(out_path)]
    proc = subprocess.run(argv, capture_output=True, text=True, encoding="utf-8", errors="replace")
    if proc.returncode != 0:
        raise RuntimeError(f"vaseweld failed ({proc.returncode}): {proc.stderr}")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("-o", "--out", type=Path, default=Path(__file__).parent / "gcode")
    args = ap.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    for stale in args.out.glob("*.gcode"):
        stale.unlink()

    binary = find_vaseweld()

    def report(name: str, path: Path) -> None:
        count = len(path.read_text(encoding="utf-8").splitlines())
        print(f"{name:34s} {count:6d} lines")

    for mode, (normal_name, vase_name) in PAIRS.items():
        normal_path = ROOT / "tests" / "fixtures" / normal_name
        vase_path = ROOT / "tests" / "fixtures" / vase_name
        (args.out / f"1_{mode}_source_normal.gcode").write_bytes(normal_path.read_bytes())
        report(f"1_{mode}_source_normal", args.out / f"1_{mode}_source_normal.gcode")
        (args.out / f"1_{mode}_source_vase.gcode").write_bytes(vase_path.read_bytes())
        report(f"1_{mode}_source_vase", args.out / f"1_{mode}_source_vase.gcode")

        naive = args.out / f"2_{mode}_naive_text_editor.gcode"
        naive.write_text("\n".join(naive_splice(normal_path, vase_path)) + "\n", encoding="utf-8", newline="\n")
        report(f"2_{mode}_naive_text_editor", naive)

        out3 = args.out / f"3_{mode}_vaseweld.gcode"
        run_weld(binary, normal_path, vase_path, [CUT_Z], out3)
        report(f"3_{mode}_vaseweld", out3)

        out4 = args.out / f"4_{mode}_vaseweld_vase_first.gcode"
        run_weld(binary, normal_path, vase_path, [CUT_Z], out4, vase_first=True)
        report(f"4_{mode}_vaseweld_vase_first", out4)

        out5 = args.out / f"5_{mode}_vaseweld_two_cuts.gcode"
        run_weld(binary, normal_path, vase_path, [CUT_Z, SECOND_CUT_Z], out5)
        report(f"5_{mode}_vaseweld_two_cuts", out5)


if __name__ == "__main__":
    main()
