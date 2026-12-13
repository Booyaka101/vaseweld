"""The standalone vaseweld.py is generated; it must not drift from src/vaseweld/."""

from __future__ import annotations

import ast
import json
import subprocess
import sys
import textwrap
from pathlib import Path

from conftest import fixture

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
