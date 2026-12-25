"""Unit and CLI integration tests for .gcode.3mf containers and OrcaSlicer/BambuStudio auto."""

from __future__ import annotations

import hashlib
import json
import xml.etree.ElementTree as ET
import zipfile

import pytest

import vaseweld.slicer
import vaseweld.threemf
from conftest import (
    _FAKE_THUMBNAIL,
    _replace_member,
    corrupt_member,
    example,
    fixture,
    orca_project_3mf,
    sliced_gcode_3mf,
)
from vaseweld.cli import EXIT_OK, EXIT_USAGE, main
from vaseweld.parser import GcodeError, parse_file
from vaseweld.preflight import PreflightError, check_plate, inspect_plate
from vaseweld.slicer import (
    ORCA_SPIRAL_OVERRIDES,
    Slicer,
    _linux_candidates,
    _macos_candidates,
    _windows_candidates,
    find_auto_slicer,
    find_slicer,
    probe_slicer,
    version_complaint,
)
from vaseweld.threemf import (
    ORCA_MODEL_CONFIG,
    ORCA_PROJECT_CONFIG,
    ORCA_SLICE_INFO,
    ThreemfError,
    detect_project_flavor,
    extract_plate_gcode,
    is_gcode_3mf,
    list_plates,
    patch_orca_project_3mf,
    repack_gcode_3mf,
)


def _run(argv: list[str], capsys) -> tuple[int, list[str], list[str]]:
    code = main(argv)
    captured = capsys.readouterr()
    return code, captured.out.splitlines(), captured.err.splitlines()


# ---------------------------------------------------------------------------
# threemf.py unit tests
# ---------------------------------------------------------------------------


def test_is_gcode_3mf_distinguishes_sliced_project_raw_and_corrupt(tmp_path):
    sliced = sliced_gcode_3mf(
        tmp_path, "sliced.gcode.3mf", {1: fixture("orcaslicer_normal_40mm.gcode")}
    )
    project = orca_project_3mf(tmp_path, "unsliced.3mf")
    corrupt = tmp_path / "corrupt.gcode.3mf"
    corrupt.write_bytes(b"PK\x03\x04not-actually-a-zip")

    assert is_gcode_3mf(sliced)
    assert not is_gcode_3mf(project)
    assert not is_gcode_3mf(fixture("orcaslicer_normal_40mm.gcode"))
    assert not is_gcode_3mf(fixture("binary_6mm.bgcode"))
    assert not is_gcode_3mf(corrupt)
    assert not is_gcode_3mf(tmp_path / "missing.gcode.3mf")
    assert not is_gcode_3mf(tmp_path)


def test_detect_project_flavor_identifies_prusa_orca_bambu_and_generic(tmp_path):
    orca = orca_project_3mf(tmp_path, "orca.3mf", flavor="orca")
    bambu = orca_project_3mf(tmp_path, "bambu.3mf", flavor="bambu")
    generic = tmp_path / "generic.3mf"
    with zipfile.ZipFile(generic, "w") as zf:
        zf.writestr("3D/3dmodel.model", "<model/>")

    assert detect_project_flavor(fixture("cylinder_6mm.3mf")) == "prusa"
    assert detect_project_flavor(orca) == "orca"
    assert detect_project_flavor(bambu) == "bambu"
    assert detect_project_flavor(generic) is None
    assert detect_project_flavor(example("cylinder_6mm.stl")) is None


def test_list_and_extract_single_and_multi_plate_gcode_3mf(tmp_path):
    single_plate_2 = sliced_gcode_3mf(
        tmp_path, "only_p2.gcode.3mf", {2: fixture("orcaslicer_normal_40mm.gcode")}
    )
    assert list_plates(single_plate_2) == [2]
    assert "OrcaSlicer" in extract_plate_gcode(single_plate_2)

    multi = sliced_gcode_3mf(
        tmp_path,
        "multi.gcode.3mf",
        {
            1: fixture("orcaslicer_normal_40mm.gcode"),
            2: fixture("orcaslicer_vase_40mm.gcode"),
        },
    )
    assert list_plates(multi) == [1, 2]
    with pytest.raises(ThreemfError, match=r"multiple plates \(1, 2\)"):
        extract_plate_gcode(multi)
    with pytest.raises(GcodeError, match=r"multiple plates \(1, 2\)"):
        parse_file(multi)

    p2 = parse_file(multi, plate=2)
    assert p2.config.get("spiral_mode") == "1"
    with pytest.raises(GcodeError, match=r"plate 9 not found.*1, 2"):
        parse_file(multi, plate=9)


def test_unsliced_3mf_without_plate_gcode_raises_clear_error(tmp_path):
    project = orca_project_3mf(tmp_path, "project.3mf")
    with pytest.raises(GcodeError, match="no sliced plate G-code found"):
        parse_file(project)


def test_repack_gcode_3mf_updates_gcode_md5_slice_info_and_preserves_members(tmp_path):
    template = sliced_gcode_3mf(
        tmp_path,
        "template.gcode.3mf",
        {1: fixture("bambustudio_normal_40mm.gcode")},
        flavor="bambu",
        metadata_style=True,
    )
    out = tmp_path / "repacked.gcode.3mf"
    welded_text = "; welded gcode\nG90\nM83\nG1 X10 Y10 E0.5\n"

    repack_gcode_3mf(template, welded_text, out, plate=1, filament_mm=12345.0, filament_g=36.75)

    expected_bytes = welded_text.encode("utf-8")
    expected_md5 = hashlib.md5(expected_bytes).hexdigest().upper()
    assert len(expected_md5) == 32 and expected_md5 == expected_md5.upper()

    with zipfile.ZipFile(out) as archive:
        names = set(archive.namelist())
        assert {
            "[Content_Types].xml",
            "_rels/.rels",
            "3D/3dmodel.model",
            ORCA_MODEL_CONFIG,
            ORCA_PROJECT_CONFIG,
            "Metadata/plate_1.png",
            "Metadata/plate_1.gcode",
            "Metadata/plate_1.gcode.md5",
            ORCA_SLICE_INFO,
        } <= names
        assert archive.read("Metadata/plate_1.png") == _FAKE_THUMBNAIL
        assert archive.read("Metadata/plate_1.gcode") == expected_bytes
        assert archive.read("Metadata/plate_1.gcode.md5").decode("ascii") == expected_md5

        root = ET.fromstring(archive.read(ORCA_SLICE_INFO).decode("utf-8"))
        plate_elem = root.find("plate")
        assert plate_elem is not None
        metas = {m.get("key"): m.get("value") for m in plate_elem.findall("metadata")}
        assert metas["used_m"] == "12.35"
        assert metas["used_g"] == "36.75"
        assert metas["weight"] == "36.75"
        filament = plate_elem.find("filament")
        assert filament is not None
        assert filament.get("used_m") == "12.35"
        assert filament.get("used_g") == "36.75"

    # No leftover sibling temporary files.
    assert not list(tmp_path.glob(".vaseweld-*"))


def test_repack_gcode_3mf_in_place_replaces_atomically(tmp_path):
    target = sliced_gcode_3mf(
        tmp_path, "inplace.gcode.3mf", {1: fixture("orcaslicer_normal_40mm.gcode")}
    )
    repack_gcode_3mf(target, "; replaced\n", target, plate=1)
    with zipfile.ZipFile(target) as archive:
        assert archive.read("Metadata/plate_1.gcode") == b"; replaced\n"
        assert archive.read("Metadata/plate_1.gcode.md5").decode("ascii") == (
            hashlib.md5(b"; replaced\n").hexdigest().upper()
        )
        assert archive.read("Metadata/plate_1.png") == _FAKE_THUMBNAIL


def test_patch_orca_project_3mf_patches_json_and_preserves_list_shape(tmp_path):
    src = orca_project_3mf(
        tmp_path,
        "src.3mf",
        settings={
            "spiral_mode": "0",
            "wall_loops": "3",
            "retract_when_changing_layer": ["1"],
        },
    )
    dst = tmp_path / "patched.3mf"
    patch_orca_project_3mf(
        src,
        dst,
        {"spiral_mode": "1", "wall_loops": "1", "retract_when_changing_layer": "0"},
    )
    with zipfile.ZipFile(dst) as archive:
        cfg = json.loads(archive.read(ORCA_PROJECT_CONFIG).decode("utf-8"))
        assert cfg["spiral_mode"] == "1"
        assert cfg["wall_loops"] == "1"
        assert cfg["retract_when_changing_layer"] == ["0"]
        assert archive.read("Metadata/plate_1.png") == _FAKE_THUMBNAIL


def test_corrupt_zip_corrupt_deflate_and_zip_bomb_guards(tmp_path, monkeypatch):
    bad = tmp_path / "not_a_zip.gcode.3mf"
    bad.write_text("not a zip at all", encoding="utf-8")
    with pytest.raises(GcodeError, match="not a readable 3MF"):
        parse_file(bad)

    damaged = sliced_gcode_3mf(
        tmp_path, "damaged.gcode.3mf", {1: fixture("orcaslicer_normal_40mm.gcode")}
    )
    corrupt_member(damaged, "Metadata/plate_1.gcode")
    with pytest.raises(GcodeError, match="corrupt 3MF member"):
        parse_file(damaged)

    bomb = sliced_gcode_3mf(
        tmp_path, "bomb.gcode.3mf", {1: "G1 X1 Y1 E0.1\n" * 2000}
    )
    monkeypatch.setattr(vaseweld.threemf, "MAX_GCODE_BYTES", 4096)
    with pytest.raises(GcodeError, match="too large"):
        parse_file(bomb)

    # High compression ratio guard (zip bomb with tiny compressed payload).
    zeros = tmp_path / "zeros.gcode.3mf"
    with zipfile.ZipFile(zeros, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("Metadata/plate_1.gcode", b"\x00" * (5 * 1024 * 1024))
    monkeypatch.setattr(vaseweld.threemf, "MAX_GCODE_BYTES", 64 * 1024 * 1024)
    with pytest.raises(GcodeError, match="suspicious compression ratio"):
        parse_file(zeros)


def test_corrupt_project_json_raises_threemf_error(tmp_path):
    project = orca_project_3mf(tmp_path, "bad_json.3mf")
    _replace_member(project, ORCA_PROJECT_CONFIG, "{not valid json")
    with pytest.raises(ThreemfError, match="invalid JSON"):
        patch_orca_project_3mf(project, tmp_path / "out.3mf", {"spiral_mode": "1"})


# ---------------------------------------------------------------------------
# Preflight for Orca/Bambu Metadata/model_settings.config
# ---------------------------------------------------------------------------


def test_preflight_orca_single_multi_object_extruder_and_plates(tmp_path):
    ok = orca_project_3mf(tmp_path, "ok.3mf")
    plate = check_plate(ok)
    assert (plate.objects, plate.instances, plate.plate_id) == (1, 1, 1)
    assert plate.extruders == frozenset({1})

    two_copies = orca_project_3mf(tmp_path, "copies.3mf", plates={1: ["1", "1"]})
    with pytest.raises(PreflightError, match="2 copies of one object"):
        check_plate(two_copies)

    two_objects = orca_project_3mf(
        tmp_path,
        "two_objs.3mf",
        objects=[
            ("1", 1, [("1", "normal_part", 1)]),
            ("2", 1, [("2", "normal_part", 1)]),
        ],
        plates={1: ["1", "2"]},
    )
    with pytest.raises(PreflightError, match="2 objects"):
        check_plate(two_objects)

    multi_ext = orca_project_3mf(
        tmp_path,
        "multi_ext.3mf",
        objects=[("1", 1, [("1", "normal_part", 1), ("2", "normal_part", 2)])],
        plates={1: ["1"]},
    )
    with pytest.raises(PreflightError, match="extruders 1, 2"):
        check_plate(multi_ext)

    # Modifier part on extruder 2 does NOT lay plastic, so single material still passes.
    modifier_ext = orca_project_3mf(
        tmp_path,
        "modifier.3mf",
        objects=[("1", 1, [("1", "normal_part", 1), ("2", "modifier_part", 2)])],
        plates={1: ["1"]},
    )
    assert check_plate(modifier_ext).extruders == frozenset({1})

    # Multi-plate project: refused without --plate; plate 1 passes even if plate 2 has 2 objects.
    multi_plate = orca_project_3mf(
        tmp_path,
        "multi_plate.3mf",
        objects=[
            ("1", 1, [("1", "normal_part", 1)]),
            ("2", 2, [("2", "normal_part", 2)]),
        ],
        plates={1: ["1"], 2: ["1", "2"]},
    )
    with pytest.raises(PreflightError, match=r"multiple plates \(1, 2\)"):
        check_plate(multi_plate)
    assert check_plate(multi_plate, plate=1).extruders == frozenset({1})
    with pytest.raises(PreflightError, match="2 objects"):
        check_plate(multi_plate, plate=2)

    empty_plate = orca_project_3mf(tmp_path, "empty.3mf", plates={1: []})
    with pytest.raises(PreflightError, match="nothing on it set to print"):
        check_plate(empty_plate)

    malformed = orca_project_3mf(tmp_path, "malformed.3mf")
    _replace_member(malformed, ORCA_MODEL_CONFIG, "<config><unclosed>")
    with pytest.raises(PreflightError, match="not a readable 3MF"):
        inspect_plate(malformed)


# ---------------------------------------------------------------------------
# CLI subcommands on .gcode.3mf (weld, check, layers, preview)
# ---------------------------------------------------------------------------


def test_cli_weld_check_layers_preview_roundtrip_on_gcode_3mf(tmp_path, capsys):
    normal_3mf = sliced_gcode_3mf(
        tmp_path, "normal.gcode.3mf", {1: fixture("orcaslicer_normal_40mm.gcode")}
    )
    vase_3mf = sliced_gcode_3mf(
        tmp_path, "vase.gcode.3mf", {1: fixture("orcaslicer_vase_40mm.gcode")}
    )
    hybrid_3mf = tmp_path / "hybrid.gcode.3mf"

    code, stdout, _ = _run(
        [
            "weld",
            "--normal",
            str(normal_3mf),
            "--vase",
            str(vase_3mf),
            "--at",
            "12.4",
            "-o",
            str(hybrid_3mf),
        ],
        capsys,
    )
    assert code == EXIT_OK
    assert hybrid_3mf.is_file()
    assert stdout[-1].startswith(f"wrote {hybrid_3mf} (")

    # Verify MD5 and preserved thumbnail inside output .gcode.3mf
    with zipfile.ZipFile(hybrid_3mf) as archive:
        gcode_bytes = archive.read("Metadata/plate_1.gcode")
        md5_stored = archive.read("Metadata/plate_1.gcode.md5").decode("ascii")
        assert md5_stored == hashlib.md5(gcode_bytes).hexdigest().upper()
        assert archive.read("Metadata/plate_1.png") == _FAKE_THUMBNAIL

    # check, check --json, layers, and preview all read hybrid.gcode.3mf directly
    code, out_lines, _ = _run(["check", str(hybrid_3mf)], capsys)
    assert code == EXIT_OK
    assert out_lines[0].startswith("OK: ")

    code, out_lines, _ = _run(["check", str(hybrid_3mf), "--json"], capsys)
    assert code == EXIT_OK
    assert json.loads("\n".join(out_lines))["ok"] is True

    code, out_lines, _ = _run(["layers", str(hybrid_3mf)], capsys)
    assert code == EXIT_OK
    assert "200 layers" in out_lines[0]

    html_out = tmp_path / "hybrid.html"
    code, _, _ = _run(["preview", str(hybrid_3mf), "-o", str(html_out)], capsys)
    assert code == EXIT_OK
    assert "<canvas" in html_out.read_text(encoding="utf-8")


def test_cli_weld_refuses_3mf_output_when_neither_input_is_3mf(tmp_path, capsys):
    out = tmp_path / "bad.gcode.3mf"
    code, _, stderr = _run(
        [
            "weld",
            "--normal",
            str(fixture("orcaslicer_normal_40mm.gcode")),
            "--vase",
            str(fixture("orcaslicer_vase_40mm.gcode")),
            "--at",
            "12.4",
            "-o",
            str(out),
        ],
        capsys,
    )
    assert code == EXIT_USAGE
    assert "without a .gcode.3mf input" in stderr[0]
    assert not out.exists()


def test_cli_weld_can_output_plain_gcode_from_gcode_3mf_inputs(tmp_path, capsys):
    normal_3mf = sliced_gcode_3mf(
        tmp_path, "normal.gcode.3mf", {1: fixture("orcaslicer_normal_40mm.gcode")}
    )
    vase_3mf = sliced_gcode_3mf(
        tmp_path, "vase.gcode.3mf", {1: fixture("orcaslicer_vase_40mm.gcode")}
    )
    plain = tmp_path / "hybrid.gcode"
    code, _, _ = _run(
        [
            "weld",
            "--normal",
            str(normal_3mf),
            "--vase",
            str(vase_3mf),
            "--at",
            "12.4",
            "-o",
            str(plain),
        ],
        capsys,
    )
    assert code == EXIT_OK
    assert not is_gcode_3mf(plain)
    assert "; vaseweld " in plain.read_text(encoding="utf-8")


def test_cli_multi_plate_selection_for_check_layers_preview_and_weld(tmp_path, capsys):
    normal_multi = sliced_gcode_3mf(
        tmp_path,
        "normal_multi.gcode.3mf",
        {
            1: fixture("bambustudio_normal_40mm.gcode"),
            2: fixture("orcaslicer_normal_40mm.gcode"),
        },
    )
    vase_multi = sliced_gcode_3mf(
        tmp_path,
        "vase_multi.gcode.3mf",
        {
            1: fixture("bambustudio_vase_40mm.gcode"),
            2: fixture("orcaslicer_vase_40mm.gcode"),
        },
    )
    # Without --plate, all subcommands refuse with available plates listed.
    for cmd in (["check", str(normal_multi)], ["layers", str(normal_multi)]):
        code, _, stderr = _run(cmd, capsys)
        assert code == EXIT_USAGE
        assert "multiple plates (1, 2)" in stderr[0]

    # With --plate 2, weld repacks plate 2 while leaving plate 1 intact.
    out = tmp_path / "welded_p2.gcode.3mf"
    code, _, _ = _run(
        [
            "weld",
            "--normal",
            str(normal_multi),
            "--vase",
            str(vase_multi),
            "--plate",
            "2",
            "--at",
            "12.4",
            "-o",
            str(out),
        ],
        capsys,
    )
    assert code == EXIT_OK
    with zipfile.ZipFile(out) as archive:
        assert archive.read("Metadata/plate_1.gcode") == fixture(
            "bambustudio_normal_40mm.gcode"
        ).read_bytes()
        p2_bytes = archive.read("Metadata/plate_2.gcode")
        assert b"; vaseweld " in p2_bytes
        assert archive.read("Metadata/plate_2.gcode.md5").decode("ascii") == (
            hashlib.md5(p2_bytes).hexdigest().upper()
        )

    code, out_lines, _ = _run(["check", str(out), "--plate", "2"], capsys)
    assert code == EXIT_OK
    assert out_lines[0].startswith("OK: ")


# ---------------------------------------------------------------------------
# CLI `auto` for OrcaSlicer & BambuStudio
# ---------------------------------------------------------------------------


def test_auto_orca_slices_two_passes_patches_json_and_repacks_gcode_3mf(
    fake_orca_slicer, tmp_path, capsys
):
    project = orca_project_3mf(
        tmp_path,
        "vase_orca.3mf",
        flavor="orca",
        settings={
            "spiral_mode": "1",
            "wall_loops": "3",
            "top_shell_layers": "5",
            "sparse_infill_density": "25%",
        },
    )
    out = tmp_path / "vase-hybrid.gcode.3mf"
    code, stdout, _ = _run(
        [
            "auto",
            str(project),
            "--slicer-path",
            str(fake_orca_slicer.path),
            "--at",
            "12.4",
            "--set",
            "layer_height=0.2",
            "-o",
            str(out),
        ],
        capsys,
    )
    assert code == EXIT_OK
    assert stdout[0] == f"slicer: {fake_orca_slicer.path} (2.4.2)"
    assert stdout[2:4] == ["pass 1/2 normal", "pass 2/2 spiral vase"]
    assert out.is_file()

    # Check exact CLI invocations and patched project_settings.config per pass
    normal_argv, spiral_argv = fake_orca_slicer.slices
    assert normal_argv[:3] == [str(fake_orca_slicer.path), "--slice", "1"]
    assert "--export-3mf" in normal_argv
    assert spiral_argv[:3] == [str(fake_orca_slicer.path), "--slice", "1"]
    assert "--export-3mf" in spiral_argv

    normal_cfg, spiral_cfg = fake_orca_slicer.patched_configs
    assert normal_cfg["spiral_mode"] == "0"
    assert normal_cfg["wall_loops"] == "3"
    assert normal_cfg["top_shell_layers"] == "5"
    assert normal_cfg["sparse_infill_density"] == "25%"
    assert normal_cfg["layer_height"] == "0.2"

    for key, expected in ORCA_SPIRAL_OVERRIDES.items():
        assert spiral_cfg[key] == expected
    assert spiral_cfg["layer_height"] == "0.2"

    # Output .gcode.3mf validates cleanly with fresh MD5 and preserved thumbnail
    with zipfile.ZipFile(out) as archive:
        raw = archive.read("Metadata/plate_1.gcode")
        assert archive.read("Metadata/plate_1.gcode.md5").decode("ascii") == (
            hashlib.md5(raw).hexdigest().upper()
        )
        assert archive.read("Metadata/plate_1.png") == _FAKE_THUMBNAIL

    code, checked, _ = _run(["check", str(out)], capsys)
    assert code == EXIT_OK
    assert checked[0].startswith("OK: ")


def test_auto_bambu_slices_and_defaults_to_gcode_3mf_output(fake_bambu_slicer, tmp_path, capsys):
    project = orca_project_3mf(tmp_path, "vase_bambu.3mf", flavor="bambu")
    code, stdout, _ = _run(
        [
            "auto",
            str(project),
            "--slicer",
            "bambu",
            "--slicer-path",
            str(fake_bambu_slicer.path),
            "--at",
            "12.4",
        ],
        capsys,
    )
    assert code == EXIT_OK
    assert stdout[0] == f"slicer: {fake_bambu_slicer.path} (2.8.2.61)"
    default_out = tmp_path / "vase_bambu-vaseweld.gcode.3mf"
    assert default_out.is_file()
    code, checked, _ = _run(["check", str(default_out)], capsys)
    assert code == EXIT_OK
    assert checked[0].startswith("OK: ")


def test_auto_orca_multi_plate_with_explicit_plate_flag(fake_orca_slicer, tmp_path, capsys):
    project = orca_project_3mf(
        tmp_path,
        "multi.3mf",
        objects=[
            ("1", 1, [("1", "normal_part", 1)]),
            ("2", 1, [("2", "normal_part", 1)]),
        ],
        plates={1: ["1", "2"], 2: ["2"]},
    )
    out = tmp_path / "plate2.gcode.3mf"
    code, _, _ = _run(
        [
            "auto",
            str(project),
            "--slicer-path",
            str(fake_orca_slicer.path),
            "--plate",
            "2",
            "--at",
            "12.4",
            "-o",
            str(out),
        ],
        capsys,
    )
    assert code == EXIT_OK
    for argv in fake_orca_slicer.slices:
        assert argv[1:3] == ["--slice", "2"]
    assert list_plates(out) == [2]
    code, checked, _ = _run(["check", str(out), "--plate", "2"], capsys)
    assert code == EXIT_OK
    assert checked[0].startswith("OK: ")


def test_auto_orca_bare_stl_forwards_load_settings_and_load_filaments(
    fake_orca_slicer, tmp_path, capsys
):
    machine = tmp_path / "machine.json"
    machine.write_text(
        json.dumps({"type": "machine", "printer_model": "Ender-3"}), encoding="utf-8"
    )
    process = tmp_path / "process.json"
    process.write_text(
        json.dumps({"type": "process", "wall_loops": "3", "sparse_infill_density": "20%"}),
        encoding="utf-8",
    )
    filament = tmp_path / "filament.json"
    filament.write_text(
        json.dumps({"type": "filament", "filament_type": ["PLA"]}), encoding="utf-8"
    )
    out = tmp_path / "stl_out.gcode.3mf"

    code, _, _ = _run(
        [
            "auto",
            str(example("cylinder_6mm.stl")),
            "--slicer",
            "orca",
            "--slicer-path",
            str(fake_orca_slicer.path),
            "--load",
            str(machine),
            "--load",
            str(process),
            "--load",
            str(filament),
            "--at",
            "12.4",
            "-o",
            str(out),
        ],
        capsys,
    )
    assert code == EXIT_OK
    normal_argv, spiral_argv = fake_orca_slicer.slices
    assert "--load-settings" in normal_argv
    assert "--load-filaments" in normal_argv
    assert normal_argv[normal_argv.index("--load-filaments") + 1] == str(filament)
    assert str(machine) in normal_argv[normal_argv.index("--load-settings") + 1]
    assert normal_argv[-1] == str(example("cylinder_6mm.stl"))
    assert fake_orca_slicer.patched_configs[0]["spiral_mode"] == "0"
    assert fake_orca_slicer.patched_configs[0]["wall_loops"] == "3"
    assert fake_orca_slicer.patched_configs[1]["spiral_mode"] == "1"
    assert fake_orca_slicer.patched_configs[1]["wall_loops"] == "1"


@pytest.mark.parametrize(
    "item",
    [
        "spiral_mode=1",
        "wall_loops=3",
        "top_shell_layers=4",
        "sparse_infill_density=20%",
        "enable_support=1",
        "detect_thin_wall=1",
    ],
)
def test_auto_orca_refuses_owned_set_keys_before_slicing(
    fake_orca_slicer, tmp_path, capsys, item
):
    project = orca_project_3mf(tmp_path, "vase.3mf")
    code, _, stderr = _run(
        [
            "auto",
            str(project),
            "--slicer-path",
            str(fake_orca_slicer.path),
            "--set",
            item,
            "--at",
            "12.4",
            "-o",
            str(tmp_path / "out.gcode.3mf"),
        ],
        capsys,
    )
    assert code == EXIT_USAGE
    assert "own between" in stderr[0]
    assert fake_orca_slicer.calls == []


def test_auto_orca_warns_on_unrecoverable_vase_and_supports(fake_orca_slicer, tmp_path, capsys):
    project = orca_project_3mf(
        tmp_path,
        "vase_only.3mf",
        settings={
            "spiral_mode": "1",
            "wall_loops": "1",
            "top_shell_layers": "0",
            "sparse_infill_density": "0%",
            "enable_support": "1",
        },
    )
    code, _, stderr = _run(
        [
            "auto",
            str(project),
            "--slicer-path",
            str(fake_orca_slicer.path),
            "--at",
            "12.4",
            "-o",
            str(tmp_path / "out.gcode.3mf"),
        ],
        capsys,
    )
    assert code == EXIT_OK
    joined = "\n".join(stderr)
    assert "Untick Spiral Vase in OrcaSlicer" in joined
    assert "OrcaSlicer refuses to slice spiral vase with supports" in joined


def test_auto_orca_keep_slices_and_collision_guards(fake_orca_slicer, tmp_path, capsys):
    project = orca_project_3mf(tmp_path, "vase.3mf")
    kept = tmp_path / "slices"

    # Output colliding with project .3mf is refused before slicing
    code, _, stderr = _run(
        [
            "auto",
            str(project),
            "--slicer-path",
            str(fake_orca_slicer.path),
            "--at",
            "12.4",
            "-o",
            str(project),
        ],
        capsys,
    )
    assert code == EXIT_USAGE
    assert "is the project itself" in stderr[0]
    assert fake_orca_slicer.slices == []

    # Output colliding with kept normal .gcode.3mf is refused before slicing
    code, _, stderr = _run(
        [
            "auto",
            str(project),
            "--slicer-path",
            str(fake_orca_slicer.path),
            "--keep-slices",
            str(kept),
            "--at",
            "12.4",
            "-o",
            str(kept / "vase-normal.gcode.3mf"),
        ],
        capsys,
    )
    assert code == EXIT_USAGE
    assert "is where the normal pass goes" in stderr[0]
    assert fake_orca_slicer.slices == []

    # Distinct output beside kept slices succeeds and leaves both .gcode.3mf passes
    code, _, _ = _run(
        [
            "auto",
            str(project),
            "--slicer-path",
            str(fake_orca_slicer.path),
            "--keep-slices",
            str(kept),
            "--at",
            "12.4",
            "-o",
            str(kept / "hybrid.gcode.3mf"),
        ],
        capsys,
    )
    assert code == EXIT_OK
    assert sorted(p.name for p in kept.iterdir()) == [
        "hybrid.gcode.3mf",
        "vase-normal.gcode.3mf",
        "vase-spiral.gcode.3mf",
    ]


def test_auto_orca_detects_same_mode_divergence(fake_orca_slicer, tmp_path, capsys):
    project = orca_project_3mf(tmp_path, "vase.3mf")
    fake_orca_slicer.normal = fake_orca_slicer.vase
    code, _, stderr = _run(
        [
            "auto",
            str(project),
            "--slicer-path",
            str(fake_orca_slicer.path),
            "--at",
            "12.4",
            "-o",
            str(tmp_path / "out.gcode.3mf"),
        ],
        capsys,
    )
    assert code == EXIT_USAGE
    assert "spiral_mode=1 and 1" in stderr[0]


def test_slicer_discovery_and_windows_silent_orca_gui_binary(tmp_path, monkeypatch):
    # macOS .app bundle resolution for OrcaSlicer and BambuStudio
    orca_bin = tmp_path / "OrcaSlicer.app" / "Contents" / "MacOS" / "OrcaSlicer"
    orca_bin.parent.mkdir(parents=True)
    orca_bin.write_text("#!/bin/sh\n", encoding="utf-8")
    assert find_slicer(tmp_path / "OrcaSlicer.app", flavor="orca") == orca_bin

    bambu_bin = tmp_path / "BambuStudio.app" / "Contents" / "MacOS" / "BambuStudio"
    bambu_bin.parent.mkdir(parents=True)
    bambu_bin.write_text("#!/bin/sh\n", encoding="utf-8")
    assert find_slicer(tmp_path / "BambuStudio.app", flavor="bambu") == bambu_bin

    # Windows candidate discovery for Orca and Bambu
    (tmp_path / "OrcaSlicer").mkdir()
    (tmp_path / "Bambu Studio").mkdir()
    monkeypatch.setenv("ProgramFiles", str(tmp_path))
    for other in ("ProgramFiles(x86)", "ProgramW6432", "LOCALAPPDATA"):
        monkeypatch.setenv(other, "")
    assert any(p.name == "orca-slicer.exe" for p in _windows_candidates("orca"))
    assert any(p.name == "bambu-studio.exe" for p in _windows_candidates("bambu"))
    assert any("OrcaSlicer.app" in str(p) for p in _macos_candidates("orca"))
    assert any("bambu-studio" in str(p) for p in _linux_candidates("bambu"))

    # Windows GUI subsystem binary prints nothing to --help -> accepted for orca/bambu
    monkeypatch.setattr(vaseweld.slicer.sys, "platform", "win32")
    silent_orca = Slicer(path=tmp_path / "orca-slicer.exe", banner="", release=None, flavor="orca")
    assert version_complaint(silent_orca) is None

    # Wrong banner for requested flavor -> fatal complaint
    wrong = Slicer(
        path=tmp_path / "prusa.exe", banner="PrusaSlicer-2.9.6", release=None, flavor="orca"
    )
    complaint = version_complaint(wrong)
    assert complaint is not None and complaint.fatal
    assert "does not identify itself as OrcaSlicer" in complaint.message

    # find_auto_slicer picks flavor matching project_flavor first
    monkeypatch.setattr(
        vaseweld.slicer.shutil,
        "which",
        lambda name: str(bambu_bin) if name == "bambu-studio" else None,
    )
    path, flavor = find_auto_slicer(None, project_flavor="bambu", requested="auto")
    assert path == bambu_bin and flavor == "bambu"


def test_probe_slicer_parses_orca_banner(fake_orca_slicer):
    orca = probe_slicer(fake_orca_slicer.path, flavor="orca")
    assert orca.flavor == "orca"
    assert orca.release == (2, 4, 2)
    assert orca.version == "2.4.2"


def test_probe_slicer_parses_bambu_banner(fake_bambu_slicer):
    bambu = probe_slicer(fake_bambu_slicer.path, flavor="bambu")
    assert bambu.flavor == "bambu"
    assert bambu.release == (2, 8, 2)
    assert bambu.version == "2.8.2.61"


@pytest.mark.parametrize("bad_plate", ["0", "-1", "abc"])
def test_cli_rejects_invalid_plate_number(tmp_path, bad_plate):
    sample = sliced_gcode_3mf(
        tmp_path, "sample.gcode.3mf", {1: fixture("orcaslicer_normal_40mm.gcode")}
    )
    with pytest.raises(SystemExit) as raised:
        main(["check", str(sample), "--plate", bad_plate])
    assert raised.value.code == EXIT_USAGE


def test_auto_orca_rejects_non_json_load_profile_before_slicing(
    fake_orca_slicer, tmp_path, capsys
):
    project = orca_project_3mf(tmp_path, "vase.3mf")
    ini = tmp_path / "bad.ini"
    ini.write_text("layer_height = 0.2\n", encoding="utf-8")
    code, _, stderr = _run(
        [
            "auto",
            str(project),
            "--slicer",
            "orca",
            "--slicer-path",
            str(fake_orca_slicer.path),
            "--load",
            str(ini),
            "--at",
            "12.4",
            "-o",
            str(tmp_path / "out.gcode.3mf"),
        ],
        capsys,
    )
    assert code == EXIT_USAGE
    assert "expects a JSON profile" in stderr[0]
    assert fake_orca_slicer.slices == []


def test_cli_weld_in_place_hook_on_gcode_3mf(tmp_path, capsys):
    normal_3mf = sliced_gcode_3mf(
        tmp_path, "normal.gcode.3mf", {1: fixture("orcaslicer_normal_40mm.gcode")}
    )
    vase_3mf = sliced_gcode_3mf(
        tmp_path, "vase_hook.gcode.3mf", {1: fixture("orcaslicer_vase_40mm.gcode")}
    )
    code, _, _ = _run(
        ["weld", "--normal", str(normal_3mf), "--at", "12.4", str(vase_3mf)],
        capsys,
    )
    assert code == EXIT_OK
    with zipfile.ZipFile(vase_3mf) as archive:
        raw = archive.read("Metadata/plate_1.gcode")
        assert b"; vaseweld " in raw
        assert archive.read("Metadata/plate_1.gcode.md5").decode("ascii") == (
            hashlib.md5(raw).hexdigest().upper()
        )


def test_cli_weld_3mf_output_reports_missing_corrupt_or_unsliced_input(tmp_path, capsys):
    vase = fixture("orcaslicer_vase_40mm.gcode")
    out = tmp_path / "out.gcode.3mf"

    code, _, stderr = _run(
        [
            "weld",
            "--normal",
            str(tmp_path / "missing.gcode.3mf"),
            "--vase",
            str(vase),
            "--at",
            "12.4",
            "-o",
            str(out),
        ],
        capsys,
    )
    assert code == EXIT_USAGE
    assert "no such file" in stderr[0]

    corrupt = tmp_path / "corrupt.gcode.3mf"
    corrupt.write_bytes(b"PK\x03\x04corrupted")
    code, _, stderr = _run(
        ["weld", "--normal", str(corrupt), "--vase", str(vase), "--at", "12.4", "-o", str(out)],
        capsys,
    )
    assert code == EXIT_USAGE
    assert "not a readable 3MF" in stderr[0]

    unsliced = orca_project_3mf(tmp_path, "unsliced.3mf")
    code, _, stderr = _run(
        ["weld", "--normal", str(unsliced), "--vase", str(vase), "--at", "12.4", "-o", str(out)],
        capsys,
    )
    assert code == EXIT_USAGE
    assert "no sliced plate G-code found" in stderr[0]


def test_auto_bare_stl_defers_owned_key_check_until_slicer_flavor_is_known(
    fake_orca_slicer, tmp_path, capsys
):
    custom_bin = tmp_path / "bin" / "my-slicer.exe"
    custom_bin.write_text("stand-in\n", encoding="utf-8")
    fake_orca_slicer.path = custom_bin
    out = tmp_path / "out.gcode.3mf"

    # thin_walls is Prusa-owned, not Orca-owned; a bare STL with an opaque binary name
    # must not be rejected as a PrusaSlicer setting before --help reveals OrcaSlicer.
    code, _, _ = _run(
        [
            "auto",
            str(example("cylinder_6mm.stl")),
            "--slicer-path",
            str(custom_bin),
            "--set",
            "thin_walls=0",
            "--at",
            "12.4",
            "-o",
            str(out),
        ],
        capsys,
    )
    assert code == EXIT_OK
    assert fake_orca_slicer.patched_configs[0]["thin_walls"] == "0"

    # An Orca-owned key is still refused after probe_slicer, before either slicing pass runs.
    fake_orca_slicer.calls.clear()
    code, _, stderr = _run(
        [
            "auto",
            str(example("cylinder_6mm.stl")),
            "--slicer-path",
            str(custom_bin),
            "--set",
            "wall_loops=3",
            "--at",
            "12.4",
            "-o",
            str(tmp_path / "blocked.gcode.3mf"),
        ],
        capsys,
    )
    assert code == EXIT_USAGE
    assert "own between" in stderr[0]
    assert fake_orca_slicer.slices == []
