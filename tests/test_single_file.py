"""The standalone vaseweld.py is generated; it must not drift from src/vaseweld/."""

from __future__ import annotations

import ast
import hashlib
import json
import os
import subprocess
import sys
import textwrap
import zipfile
from pathlib import Path

from conftest import fixture, orca_project_3mf, sliced_gcode_3mf

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))

from build_single_file import MODULES, build  # noqa: E402


def _run_both(
    standalone_args: list[str], package_args: list[str] | None = None
) -> tuple[subprocess.CompletedProcess[str], subprocess.CompletedProcess[str]]:
    if package_args is None:
        package_args = standalone_args
    standalone = subprocess.run(
        [sys.executable, str(ROOT / "vaseweld.py"), *standalone_args],
        capture_output=True,
        text=True,
        check=False,
    )
    package = subprocess.run(
        [sys.executable, "-m", "vaseweld.cli", *package_args],
        capture_output=True,
        text=True,
        cwd=ROOT / "src",
        check=False,
    )
    return standalone, package


def test_standalone_file_is_up_to_date():
    expected = build(ROOT / "src" / "vaseweld")
    actual = (ROOT / "vaseweld.py").read_text(encoding="utf-8")
    assert actual == expected, "run: python tools/build_single_file.py"


def test_standalone_file_produces_identical_output(tmp_path):
    args = [
        "weld",
        "--normal",
        str(fixture("prusaslicer_normal_6mm.gcode")),
        "--vase",
        str(fixture("prusaslicer_vase_6mm.gcode")),
        "--at",
        "3.0",
    ]
    standalone_out = tmp_path / "standalone.gcode"
    package_out = tmp_path / "package.gcode"

    first, second = _run_both([*args, "-o", str(standalone_out)], [*args, "-o", str(package_out)])
    assert first.returncode == 0, first.stderr
    assert second.returncode == 0, second.stderr

    assert standalone_out.read_bytes() == package_out.read_bytes()
    assert first.stdout.replace(str(standalone_out), "") == second.stdout.replace(
        str(package_out), ""
    )


def test_standalone_json_report_matches_the_package():
    standalone, package = _run_both(
        ["check", str(fixture("prusaslicer_normal_6mm.gcode")), "--json"]
    )
    assert standalone.returncode == package.returncode == 0
    assert json.loads(standalone.stdout) == json.loads(package.stdout)


def test_standalone_preview_matches_the_package(tmp_path):
    standalone_html = tmp_path / "standalone.html"
    package_html = tmp_path / "package.html"
    args = ["preview", str(fixture("prusaslicer_normal_6mm.gcode"))]

    standalone, package = _run_both(
        [*args, "-o", str(standalone_html)], [*args, "-o", str(package_html)]
    )
    assert standalone.returncode == 0, standalone.stderr
    assert package.returncode == 0, package.stderr

    html = standalone_html.read_text(encoding="utf-8")
    assert "<canvas" in html
    assert standalone_html.read_bytes() == package_html.read_bytes()
    assert standalone.stdout.replace(str(standalone_html), "") == package.stdout.replace(
        str(package_html), ""
    )


def test_build_preserves_import_aliases(tmp_path):
    pkg = tmp_path / "pkg"
    pkg.mkdir()
    for mod in MODULES:
        (pkg / f"{mod}.py").write_text("", encoding="utf-8")

    (pkg / "__init__.py").write_text('__version__ = "0.0.0"\n', encoding="utf-8")
    (pkg / "preview.py").write_text(
        textwrap.dedent(
            """\
            import json as json_mod
            import os.path as osp
            from html import escape as escape_html
            from pathlib import Path, PurePath as PP
            from . import __version__ as pkg_version

            def render_sample(raw: str) -> list[str]:
                return [
                    json_mod.dumps(raw),
                    osp.basename("a/b"),
                    escape_html(raw),
                    str(Path(".")),
                    f"{PP('x')}:{pkg_version}",
                ]
            """
        ),
        encoding="utf-8",
    )
    (pkg / "cli.py").write_text(
        textwrap.dedent(
            """\
            def main() -> int:
                print(json_mod.dumps(render_sample("<a>")))
                return 0
            """
        ),
        encoding="utf-8",
    )

    built = build(pkg)
    ast.parse(built)
    assert "import json as json_mod\n" in built
    assert "import os.path as osp\n" in built
    assert "from html import escape as escape_html\n" in built
    assert "from pathlib import Path, PurePath as PP\n" in built
    assert "pkg_version = __version__\n" in built

    built_py = tmp_path / "built.py"
    built_py.write_text(built, encoding="utf-8")
    run = subprocess.run(
        [sys.executable, str(built_py)], capture_output=True, text=True, check=False
    )
    assert run.returncode == 0, run.stderr
    assert json.loads(run.stdout) == ['"<a>"', "b", "&lt;a&gt;", ".", "x:0.0.0"]


def test_standalone_gcode_3mf_weld_check_and_preview(tmp_path):
    normal_3mf = sliced_gcode_3mf(
        tmp_path, "normal.gcode.3mf", {1: fixture("orcaslicer_normal_40mm.gcode")}
    )
    vase_3mf = sliced_gcode_3mf(
        tmp_path, "vase.gcode.3mf", {1: fixture("orcaslicer_vase_40mm.gcode")}
    )
    standalone_out = tmp_path / "standalone.gcode.3mf"
    package_out = tmp_path / "package.gcode.3mf"
    args = [
        "weld",
        "--normal",
        str(normal_3mf),
        "--vase",
        str(vase_3mf),
        "--at",
        "12.4",
    ]
    first, second = _run_both([*args, "-o", str(standalone_out)], [*args, "-o", str(package_out)])
    assert first.returncode == 0, first.stderr
    assert second.returncode == 0, second.stderr

    chk_s, chk_p = _run_both(["check", str(standalone_out)], ["check", str(package_out)])
    assert chk_s.returncode == chk_p.returncode == 0
    assert chk_s.stdout == chk_p.stdout

    prev_s = tmp_path / "standalone.html"
    prev_p = tmp_path / "package.html"
    p_s, p_p = _run_both(
        ["preview", str(standalone_out), "-o", str(prev_s)],
        ["preview", str(standalone_out), "-o", str(prev_p)],
    )
    assert p_s.returncode == 0, p_s.stderr
    assert p_p.returncode == 0, p_p.stderr
    assert prev_s.read_bytes() == prev_p.read_bytes()


def test_standalone_bgcode_and_scarf_pa_match_package(tmp_path):
    standalone_out = tmp_path / "standalone.bgcode"
    package_out = tmp_path / "package.bgcode"
    args = [
        "weld",
        "--normal",
        str(fixture("binary_6mm.bgcode")),
        "--vase",
        str(fixture("binary_vase_6mm.bgcode")),
        "--at",
        "3.0",
        "--scarf-length",
        "12",
        "--pressure-advance",
        "0.04",
    ]
    first, second = _run_both([*args, "-o", str(standalone_out)], [*args, "-o", str(package_out)])
    assert first.returncode == 0, first.stderr
    assert second.returncode == 0, second.stderr
    assert standalone_out.read_bytes() == package_out.read_bytes()
    assert standalone_out.read_bytes()[:4] == b"GCDE"

    chk_s, chk_p = _run_both(["check", str(standalone_out)], ["check", str(package_out)])
    assert chk_s.returncode == chk_p.returncode == 0
    assert chk_s.stdout == chk_p.stdout


def test_standalone_auto_orca_runs_real_subprocess_slicer(tmp_path):
    """Exercise standalone vaseweld.py auto against a real child-process fake OrcaSlicer."""
    project = orca_project_3mf(tmp_path, "vase_orca.3mf", flavor="orca")
    helper = tmp_path / "fake_orca_runner.py"
    vase_path = str(fixture("orcaslicer_vase_40mm.gcode"))
    normal_path = str(fixture("orcaslicer_normal_40mm.gcode"))
    helper.write_text(
        textwrap.dedent(
            f"""\
            import hashlib, json, sys, zipfile
            from pathlib import Path

            argv = sys.argv[1:]
            if "--help" in argv:
                print("OrcaSlicer-2.4.2: Usage: orca-slicer [ OPTIONS ] [ file.3mf ]")
                raise SystemExit(0)

            plate = int(argv[argv.index("--slice") + 1])
            out_path = Path(argv[argv.index("--export-3mf") + 1])
            src_path = Path(argv[-1])
            with zipfile.ZipFile(src_path) as zf:
                cfg = json.loads(zf.read("Metadata/project_settings.config").decode("utf-8"))
                members = [(info, zf.read(info.filename)) for info in zf.infolist()]
            is_vase = str(cfg.get("spiral_mode", "0")) == "1"
            gcode_src = Path({vase_path!r}) if is_vase else Path({normal_path!r})
            gcode = gcode_src.read_bytes()
            md5 = hashlib.md5(gcode).hexdigest().upper().encode("ascii")
            with zipfile.ZipFile(out_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
                for info, data in members:
                    zf.writestr(info.filename, data)
                zf.writestr(f"Metadata/plate_{{plate}}.gcode", gcode)
                zf.writestr(f"Metadata/plate_{{plate}}.gcode.md5", md5)
            """
        ),
        encoding="utf-8",
    )
    if sys.platform == "win32":
        runner = tmp_path / "orca-slicer.cmd"
        runner.write_text(f'@echo off\r\n"{sys.executable}" "{helper}" %*\r\n', encoding="utf-8")
    else:
        runner = tmp_path / "orca-slicer"
        runner.write_text(f'#!/bin/sh\nexec "{sys.executable}" "{helper}" "$@"\n', encoding="utf-8")
        os.chmod(runner, 0o755)

    out = tmp_path / "vase-hybrid.gcode.3mf"
    run = subprocess.run(
        [
            sys.executable,
            str(ROOT / "vaseweld.py"),
            "auto",
            str(project),
            "--slicer-path",
            str(runner),
            "--at",
            "12.4",
            "-o",
            str(out),
        ],
        capture_output=True,
        text=True,
        check=False,
    )
    assert run.returncode == 0, run.stderr
    assert out.is_file()
    with zipfile.ZipFile(out) as zf:
        raw = zf.read("Metadata/plate_1.gcode")
        stored_md5 = zf.read("Metadata/plate_1.gcode.md5").decode("ascii")
        assert stored_md5 == hashlib.md5(raw).hexdigest().upper()
        assert stored_md5 == stored_md5.upper()

    chk = subprocess.run(
        [sys.executable, str(ROOT / "vaseweld.py"), "check", str(out)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert chk.returncode == 0, chk.stderr
    assert chk.stdout.startswith("OK: ")
