"""Run the whole thing end to end and leave a folder you can show someone.

Drives the compiled `vaseweld` binary against the committed example slices:

    cargo build --release
    python sim/demo.py

It writes the welded G-code, checks it, and builds the interactive previews. The
Klipper simulation is a separate step because it needs Docker; see sim/README.md.
"""

from __future__ import annotations

import argparse
import html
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
        "Solid base with the spiral vase starting at Z=6.2, just under the belly.",
        [6.2],
        "normal",
    ),
    (
        "vase-below",
        "Spiral vase body with a solid lid from Z=30.2, closing the neck and lip.",
        [30.2],
        "vase",
    ),
    (
        "base-vase-lid",
        "Solid base, spiral body from Z=6.2, and solid neck and lip from Z=30.2.",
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
        cuts_label = " ".join(f"--at {c}" for c in cuts)
        if first_role == "vase":
            cuts_label = f"--vase-first {cuts_label}"
        written.append((name, blurb, page.name, gcode.name, ok, cuts_label))

    (args.out / "samples.html").write_text(_index(written, version), encoding="utf-8")
    print(f"open {args.out / 'samples.html'}")


def _index(cases: list[tuple[str, str, str, str, bool, str]], version: str) -> str:
    passed = sum(1 for *_, ok, _ in cases if ok)
    rows = []
    for name, blurb, page, gcode, ok, flags in cases:
        sev = "ok" if ok else "err"
        pill = "CHECK OK" if ok else "CHECK FAIL"
        rows.append(
            f'<div class="sample-row" data-sev="{sev}">'
            f'<div class="sample-copy">'
            f'<div class="sample-top"><h2>{html.escape(name)}</h2>'
            f'<span class="status-pill status-{sev}"><span class="pill-dot"></span>{pill}</span></div>'
            f'<p>{html.escape(blurb)}</p>'
            f'<div class="sample-meta"><span>{html.escape(flags)}</span>'
            f'<span>G-code: <a href="{html.escape(gcode)}">{html.escape(gcode)}</a></span></div>'
            f'</div>'
            f'<div class="sample-actions">'
            f'<a class="bar-btn bar-btn-primary" href="{html.escape(page)}">Open preview</a>'
            f'</div></div>'
        )
    return (
        _INDEX.replace("__CARDS__", "".join(rows))
        .replace("__VERSION__", html.escape(version))
        .replace("__TOTAL__", str(len(cases)))
        .replace("__PASSED__", str(passed))
    )


_INDEX = """<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>vaseweld samples</title>
<style>
  :root {
    color-scheme: light;
    --bg: #f8f8f9;
    --surface: #ffffff;
    --surface-2: #ffffff;
    --surface-subtle: #f1f1f3;
    --surface-hover: #e8e8ec;
    --border: rgba(15, 15, 20, 0.08);
    --border-strong: rgba(15, 15, 20, 0.16);
    --ink: #111113;
    --ink-2: #52525b;
    --ink-3: #71717a;
    --accent: #d94e2a;
    --accent-hover: #c2411f;
    --accent-soft: rgba(217, 78, 42, 0.10);
    --accent-ink: #9f3216;
    --on-accent: #ffffff;
    --forest: #15803d;
    --forest-soft: rgba(21, 128, 61, 0.10);
    --forest-ink: #14532d;
    --crimson: #dc2626;
    --crimson-soft: rgba(220, 38, 38, 0.10);
    --crimson-ink: #991b1b;
    --shadow-sm: 0 1px 2px rgba(15, 15, 20, 0.05);
    --radius-sm: 6px;
    --radius: 10px;
    --topbar-h: 46px;
    --font-ui: system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
    --font-mono: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
    accent-color: var(--accent);
  }
  @media (prefers-color-scheme: dark) {
    :root:not([data-theme="light"]) {
      color-scheme: dark;
      --bg: #0c0c0d;
      --surface: #131315;
      --surface-2: #1a1a1d;
      --surface-subtle: #1f1f23;
      --surface-hover: #27272c;
      --border: rgba(255, 255, 255, 0.08);
      --border-strong: rgba(255, 255, 255, 0.15);
      --ink: #f4f4f6;
      --ink-2: #a1a1aa;
      --ink-3: #7c7c86;
      --accent: #f06a43;
      --accent-hover: #f5805d;
      --accent-soft: rgba(240, 106, 67, 0.14);
      --accent-ink: #ffb39b;
      --on-accent: #0c0c0d;
      --forest: #34d399;
      --forest-soft: rgba(52, 211, 153, 0.13);
      --forest-ink: #a7f3d0;
      --crimson: #f87171;
      --crimson-soft: rgba(248, 113, 113, 0.14);
      --crimson-ink: #fecaca;
      --shadow-sm: 0 1px 2px rgba(0, 0, 0, 0.35), 0 1px 0 rgba(255, 255, 255, 0.04) inset;
    }
  }
  html[data-theme="dark"] {
    color-scheme: dark;
    --bg: #0c0c0d;
    --surface: #131315;
    --surface-2: #1a1a1d;
    --surface-subtle: #1f1f23;
    --surface-hover: #27272c;
    --border: rgba(255, 255, 255, 0.08);
    --border-strong: rgba(255, 255, 255, 0.15);
    --ink: #f4f4f6;
    --ink-2: #a1a1aa;
    --ink-3: #7c7c86;
    --accent: #f06a43;
    --accent-hover: #f5805d;
    --accent-soft: rgba(240, 106, 67, 0.14);
    --accent-ink: #ffb39b;
    --on-accent: #0c0c0d;
    --forest: #34d399;
    --forest-soft: rgba(52, 211, 153, 0.13);
    --forest-ink: #a7f3d0;
    --crimson: #f87171;
    --crimson-soft: rgba(248, 113, 113, 0.14);
    --crimson-ink: #fecaca;
    --shadow-sm: 0 1px 2px rgba(0, 0, 0, 0.35), 0 1px 0 rgba(255, 255, 255, 0.04) inset;
  }
  * { box-sizing: border-box; }
  html, body { margin: 0; padding: 0; }
  body {
    font: 13.5px/1.5 var(--font-ui);
    background: var(--bg);
    color: var(--ink);
    -webkit-font-smoothing: antialiased;
  }
  :focus-visible { outline: 2px solid var(--accent); outline-offset: 1px; }
  .hidden { display: none !important; }
  .mono { font-family: var(--font-mono); font-variant-numeric: tabular-nums; }
  .topbar {
    height: var(--topbar-h); display: flex; align-items: center; justify-content: space-between;
    padding: 0 16px; background: var(--surface); border-bottom: 1px solid var(--border);
  }
  .topbar-left { display: flex; align-items: center; gap: 8px; }
  .brand-mark { width: 16px; height: 16px; color: var(--ink); flex-shrink: 0; }
  .brand-name { font-size: 14.5px; font-weight: 650; letter-spacing: -0.025em; }
  .brand-sep { color: var(--border-strong); font-family: var(--font-mono); font-size: 11px; }
  .brand-sub {
    font-family: var(--font-mono); font-size: 10.5px; font-weight: 600;
    letter-spacing: 0.09em; text-transform: uppercase; color: var(--ink-3);
  }
  .brand-ver {
    font-family: var(--font-mono); font-variant-numeric: tabular-nums; font-size: 10.5px;
    color: var(--ink-3); padding: 1px 5px; border: 1px solid var(--border);
    border-radius: var(--radius-sm); background: var(--surface-subtle);
  }
  .topbar-right { display: flex; align-items: center; gap: 8px; }
  .icon-btn {
    width: 28px; height: 28px; padding: 0; border: 1px solid var(--border);
    border-radius: var(--radius-sm); background: var(--surface); color: var(--ink-2);
    display: inline-flex; align-items: center; justify-content: center; cursor: pointer;
  }
  .icon-btn:hover { color: var(--ink); border-color: var(--border-strong); background: var(--surface-subtle); }
  .metric-bar {
    display: flex; align-items: center; padding: 8px 16px; background: var(--surface);
    border-bottom: 1px solid var(--border); font-family: var(--font-mono);
    font-variant-numeric: tabular-nums; font-size: 11.5px; color: var(--ink-2); overflow-x: auto;
  }
  .metric-seg { display: inline-flex; align-items: baseline; gap: 6px; padding-right: 16px; white-space: nowrap; }
  .metric-seg + .metric-seg { padding-left: 16px; border-left: 1px solid var(--border); }
  .metric-k { font-size: 10px; letter-spacing: 0.08em; text-transform: uppercase; color: var(--ink-3); font-weight: 600; }
  .metric-v { font-weight: 700; color: var(--ink); }
  .metric-ok { color: var(--forest); }
  .wrap { max-width: 820px; margin: 0 auto; padding: 28px 20px 36px; display: flex; flex-direction: column; gap: 18px; }
  h1 { font-size: 20px; font-weight: 650; letter-spacing: -0.025em; margin: 0 0 6px; }
  .sub { color: var(--ink-2); margin: 0; }
  .sub a { color: var(--accent); text-decoration: none; font-weight: 500; }
  .sub a:hover { text-decoration: underline; }
  .sample-ledger {
    background: var(--surface-2); border: 1px solid var(--border);
    border-radius: var(--radius); box-shadow: var(--shadow-sm); overflow: hidden;
  }
  .sample-row {
    display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: 14px; align-items: center;
    padding: 14px 16px; border-bottom: 1px solid var(--border); border-left: 3px solid var(--forest);
  }
  .sample-row[data-sev="err"] { border-left-color: var(--crimson); }
  .sample-row:last-child { border-bottom: 0; }
  .sample-top { display: flex; align-items: center; gap: 9px; flex-wrap: wrap; margin-bottom: 3px; }
  .sample-copy h2 { font-size: 14.5px; font-weight: 650; margin: 0; }
  .sample-copy p { margin: 0; color: var(--ink-2); font-size: 13px; }
  .sample-meta {
    display: flex; flex-wrap: wrap; gap: 6px 14px; margin-top: 6px;
    font-family: var(--font-mono); font-variant-numeric: tabular-nums; font-size: 11px; color: var(--ink-3);
  }
  .sample-meta a { color: var(--ink-2); }
  .status-pill {
    display: inline-flex; align-items: center; gap: 5px; padding: 2px 7px;
    border-radius: var(--radius-sm); font-family: var(--font-mono);
    font-size: 10px; font-weight: 700; letter-spacing: 0.05em;
  }
  .status-ok { background: var(--forest-soft); color: var(--forest-ink); }
  .status-err { background: var(--crimson-soft); color: var(--crimson-ink); }
  .pill-dot { width: 5px; height: 5px; border-radius: 50%; background: currentColor; }
  .bar-btn {
    display: inline-flex; align-items: center; justify-content: center; gap: 5px;
    padding: 5px 11px; border-radius: var(--radius-sm); border: 1px solid var(--border-strong);
    background: var(--surface); color: var(--ink); font-size: 12px; font-weight: 600;
    text-decoration: none; white-space: nowrap; transition: background 0.12s ease, border-color 0.12s ease;
  }
  .bar-btn:hover { background: var(--surface-subtle); }
  .bar-btn-primary { background: var(--accent); border-color: var(--accent); color: var(--on-accent); }
  .bar-btn-primary:hover { background: var(--accent-hover); border-color: var(--accent-hover); }
  .note-box {
    background: var(--surface-2); border: 1px solid var(--border); border-radius: var(--radius);
    padding: 12px 14px; font-size: 12.5px; color: var(--ink-2); display: flex; flex-direction: column; gap: 6px;
  }
  code {
    background: var(--surface-subtle); border: 1px solid var(--border);
    padding: 1px 5px; border-radius: 4px; font-family: var(--font-mono); font-size: 11.5px; color: var(--ink);
  }
  .foot { font-family: var(--font-mono); font-size: 11px; color: var(--ink-3); }
  @media (max-width: 640px) {
    .sample-row { grid-template-columns: 1fr; }
  }
</style>
</head>
<body>
<header class="topbar">
  <div class="topbar-left">
    <svg class="brand-mark" width="16" height="16" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <rect x="0.75" y="0.75" width="14.5" height="14.5" rx="2" stroke="currentColor" stroke-width="1.25"/>
      <rect x="3" y="3" width="5.5" height="5.5" rx="0.75" fill="var(--accent)"/>
      <line x1="10.25" y1="3.5" x2="13" y2="3.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="square"/>
      <line x1="10.25" y1="6.5" x2="13" y2="6.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="square"/>
      <line x1="3" y1="11.5" x2="13" y2="11.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="square"/>
    </svg>
    <span class="brand-name">vaseweld</span>
    <span class="brand-sep" aria-hidden="true">/</span>
    <span class="brand-sub">Samples</span>
    <span class="brand-ver">v__VERSION__</span>
  </div>
  <div class="topbar-right">
    <a class="bar-btn" href="./">Live WASM tool</a>
    <button type="button" class="icon-btn" id="theme-toggle" aria-label="Switch light/dark theme" title="Switch light/dark theme">
      <svg id="icon-sun" class="hidden" width="15" height="15" viewBox="0 0 16 16" fill="none" aria-hidden="true">
        <circle cx="8" cy="8" r="3" stroke="currentColor" stroke-width="1.35"/>
        <path d="M8 1.75v1.5M8 12.75v1.5M1.75 8h1.5M12.75 8h1.5M3.6 3.6l1.05 1.05M11.35 11.35l1.05 1.05M12.4 3.6l-1.05 1.05M4.65 11.35L3.6 12.4" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>
      </svg>
      <svg id="icon-moon" width="15" height="15" viewBox="0 0 16 16" fill="none" aria-hidden="true">
        <path d="M12.75 9.9A5.25 5.25 0 0 1 6.1 3.25a5.5 5.5 0 1 0 6.65 6.65z" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/>
      </svg>
    </button>
  </div>
</header>
<div class="metric-bar">
  <div class="metric-seg"><span class="metric-k">SAMPLES</span><span class="metric-v">__TOTAL__</span></div>
  <div class="metric-seg"><span class="metric-k">CHECKS</span><span class="metric-v metric-ok">__PASSED__/__TOTAL__ OK</span></div>
  <div class="metric-seg"><span class="metric-k">SOURCE</span><span class="metric-v">vase_40mm.stl (0.2 mm)</span></div>
  <div class="metric-seg"><span class="metric-k">OUTPUT E</span><span class="metric-v">relative (M83)</span></div>
</div>
<main class="wrap">
  <div>
    <h1>Static sample welds</h1>
    <p class="sub">Three welds of the same pair of committed slices, each rendered from its real G-code toolpath. Open a preview to scrub across the seam, or launch the <a href="./">live WASM browser weld tool</a>.</p>
  </div>
  <section class="sample-ledger">__CARDS__</section>
  <div class="note-box">
    <div>Rebuild from a fresh clone with <code>cargo build --release</code> and <code>python sim/demo.py</code>.</div>
    <div>With PrusaSlicer 2.9.x, OrcaSlicer, or BambuStudio installed, <code>vaseweld auto vase.3mf --at 6.2 -o hybrid.gcode</code> runs both slicing passes and the weld in one command.</div>
  </div>
  <div class="foot">Christo Bosch / Booyaka101</div>
</main>
<script>
(function () {
  const THEME_KEY = "booyaka:theme";
  function applyTheme(theme) {
    document.documentElement.dataset.theme = theme;
    const dark = theme === "dark";
    document.getElementById("icon-sun").classList.toggle("hidden", !dark);
    document.getElementById("icon-moon").classList.toggle("hidden", dark);
  }
  function initialTheme() {
    try {
      const saved = localStorage.getItem(THEME_KEY);
      if (saved === "light" || saved === "dark") return saved;
    } catch (_) {}
    return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  }
  document.getElementById("theme-toggle").addEventListener("click", () => {
    const next = document.documentElement.dataset.theme === "dark" ? "light" : "dark";
    try { localStorage.setItem(THEME_KEY, next); } catch (_) {}
    applyTheme(next);
  });
  applyTheme(initialTheme());
})();
</script>
</body>
</html>
"""


if __name__ == "__main__":
    main()
