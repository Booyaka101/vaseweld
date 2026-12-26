"""Run the whole thing end to end and leave a folder you can show someone.

Drives the compiled `vaseweld` binary against the committed example slices:

    cargo build --release
    python sim/demo.py

It writes the welded G-code, checks it, and builds the interactive previews. The
Klipper simulation is a separate step because it needs Docker; see sim/README.md.
"""

from __future__ import annotations

import argparse
import os
import re
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EXAMPLES = ROOT / "examples"

CASES = [
    (
        "vase-above",
        "a solid base with the vase starting at Z=6.2, just under the belly",
        [6.2],
        "normal",
    ),
    (
        "vase-below",
        "a vase body with a solid lid from Z=30.2, so the neck and lip are solid",
        [30.2],
        "vase",
    ),
    (
        "base-vase-lid",
        "a solid base, a spiral body from Z=6.2, and a solid neck and lip from Z=30.2",
        [6.2, 30.2],
        "normal",
    ),
]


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


def run_cli(binary: str, argv: list[str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [binary, *argv],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("-o", "--out", type=Path, default=ROOT / "docs" / "demo")
    args = ap.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)

    binary = find_vaseweld()
    ver_proc = run_cli(binary, ["--version"])
    version = ver_proc.stdout.strip().split()[-1] if ver_proc.stdout.strip() else "unknown"
    print(f"vaseweld {version}: welding the two slices in examples/\n")

    normal_path = EXAMPLES / "vase_normal_40mm.gcode"
    vase_path = EXAMPLES / "vase_spiral_40mm.gcode"
    shutil.copy2(normal_path, args.out / normal_path.name)
    shutil.copy2(vase_path, args.out / vase_path.name)
    for label, p in (("normal slice", normal_path), ("vase slice", vase_path)):
        info = run_cli(binary, ["layers", str(p)]).stdout.splitlines()
        m = re.search(r"(\d+) layers, Z ([0-9.]+) to ([0-9.]+)", info[0]) if info else None
        if m:
            print(f"  {label}: {m.group(1)} layers, Z {m.group(2)} to {m.group(3)}")
    print()

    written = []
    for name, blurb, cuts, first_role in CASES:
        print(f"{name}: {blurb}")
        gcode = args.out / f"{name}.gcode"
        argv = ["weld", "--normal", str(normal_path), "--vase", str(vase_path)]
        for cut in cuts:
            argv += ["--at", str(cut)]
        if first_role == "vase":
            argv.append("--vase-first")
        argv += ["-o", str(gcode)]
        weld_proc = run_cli(binary, argv)
        if weld_proc.returncode != 0:
            raise RuntimeError(f"weld failed for {name}: {weld_proc.stderr}")
        for line in weld_proc.stdout.splitlines():
            if not line.startswith("wrote "):
                print(f"    {line}")

        chk_proc = run_cli(binary, ["check", str(gcode)])
        ok = chk_proc.returncode == 0
        for line in chk_proc.stdout.splitlines():
            print(f"    {line}")

        page = args.out / f"{name}.html"
        pv_proc = run_cli(binary, ["preview", str(gcode), "-o", str(page)])
        if pv_proc.returncode != 0:
            raise RuntimeError(f"preview failed for {name}: {pv_proc.stderr}")
        print(f"    preview: {page.name} ({page.stat().st_size / 1024:.0f} KB)\n")
        written.append((name, blurb, page.name, gcode.name, ok))

    (args.out / "samples.html").write_text(_index(written, version), encoding="utf-8")
    print(f"open {args.out / 'samples.html'}")


def _index(cases: list[tuple[str, str, str, str, bool]], version: str) -> str:
    cards = "".join(
        f'<a class="card" href="{page}"><h2>{name}</h2><p>{blurb}</p>'
        f'<p class="ok">{"vaseweld check: OK" if ok else "vaseweld check: FAILED"}</p>'
        f'<p class="raw">G-code: {gcode}</p></a>'
        for name, blurb, page, gcode, ok in cases
    )
    return _INDEX.replace("__CARDS__", cards).replace("__VERSION__", version)


_INDEX = """<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>vaseweld demo</title>
<style>
  :root { color-scheme: light dark; }
  * { box-sizing: border-box; }
  body { margin: 0 auto; padding: 32px 20px; max-width: 780px;
         font: 15px/1.6 system-ui, sans-serif; background: #fafaf9; color: #3c3c41; }
  h1 { font-size: 21px; margin: 0 0 4px; }
  .sub { color: #85858c; margin: 0 0 26px; }
  .card { display: block; text-decoration: none; color: inherit; border: 1px solid #e6e6e3;
          border-radius: 8px; padding: 14px 16px; margin-bottom: 12px; background: #fff; }
  .card:hover { border-color: #c9c9c4; }
  h2 { font-size: 16px; margin: 0 0 4px; }
  p { margin: 0; }
  .ok { color: #3f8f4f; font-size: 13px; margin-top: 6px; }
  .raw { color: #9a9aa0; font-size: 12px; }
  code { background: #f0f0ec; padding: 1px 5px; border-radius: 4px; font-size: 13px; }
  @media (prefers-color-scheme: dark) {
    body { background: #17171a; color: #dcdce0; }
    .card { background: #1f1f23; border-color: #34343a; }
    .card:hover { border-color: #4a4a52; }
    code { background: #2a2a30; }
  }
</style>
<h1>vaseweld __VERSION__</h1>
<p class="sub">Three welds of the same pair of slices, each drawn from its real G-code.
Open one and drag the slider past a weld, or <a href="./">open the live WASM browser weld tool</a>.</p>
__CARDS__
<p class="sub" style="margin-top:22px">Rebuild all of this from a fresh clone with
<code>cargo build --release</code> and <code>python sim/demo.py</code>.</p>
<p class="sub">These three use the two slices committed to the repo. With PrusaSlicer 2.9.x,
OrcaSlicer, or BambuStudio installed, <code>vaseweld auto vase.3mf --at 6.2 -o hybrid.gcode</code>
does both slicing passes and the weld in one command, so you never handle the intermediate files.</p>
</html>
"""


if __name__ == "__main__":
    main()
