from __future__ import annotations

import pytest

from conftest import fixture
from vaseweld.cli import EXIT_OK, main
from vaseweld.compat import (
    CompatError,
    check_compatible,
    check_transition_band_compatible,
    first_layer_footprint,
    local_layer_height,
    normalise,
    transition_band,
)
from vaseweld.parser import parse_file
from vaseweld.validate import check
from vaseweld.weld import weld


def test_matching_pair_is_accepted(ps_normal, ps_vase, orca_normal, orca_vase):
    check_compatible(ps_normal, ps_vase)
    check_compatible(orca_normal, orca_vase)


def test_layer_height_mismatch_names_the_field(small_normal):
    other = parse_file(fixture("mismatch_layerheight_6mm.gcode"))
    with pytest.raises(CompatError) as excinfo:
        check_compatible(small_normal, other)
    assert "'layer_height'" in str(excinfo.value)
    assert "0.3" in str(excinfo.value)


def test_bed_shape_mismatch_names_the_field(ps_normal, orca_vase):
    with pytest.raises(CompatError) as excinfo:
        check_compatible(ps_normal, orca_vase)
    assert "'bed_shape'" in str(excinfo.value)


def test_moved_object_is_refused(small_normal):
    shifted = parse_file(fixture("shifted_placement_1mm.gcode"))
    with pytest.raises(CompatError) as excinfo:
        check_compatible(small_normal, shifted)
    assert "'object placement'" in str(excinfo.value)


def test_two_objects_quote_prusaslicer(small_normal):
    two = parse_file(fixture("two_objects_1mm.gcode"))
    with pytest.raises(CompatError) as excinfo:
        check_compatible(small_normal, two)
    assert "Only a single object may be printed at a time in Spiral Vase mode." in str(
        excinfo.value
    )


def test_second_extruder_quotes_prusaslicer(small_normal, small_vase, tmp_path):
    lines = list(small_normal.lines)
    lines.insert(small_normal.layers[3].start, "T1")
    lines.insert(small_normal.layers[2].start, "T0")
    path = tmp_path / "twotool.gcode"
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    with pytest.raises(CompatError) as excinfo:
        check_compatible(parse_file(path), small_vase)
    assert "The Spiral Vase option can only be used when printing single material objects." in str(
        excinfo.value
    )


def test_normalise_collapses_slicer_number_formatting():
    assert normalise("first_layer_height", "0.200") == normalise("first_layer_height", "0.2")
    assert normalise("nozzle_diameter", "0.40, 0.40") == "0.4,0.4"
    assert normalise("bed_shape", "0x0,220x0") == normalise("bed_shape", "0.000x0,220.0x0.0")


def test_footprint_is_the_object_not_the_skirt(ps_normal, ps_vase):
    normal, vase = first_layer_footprint(ps_normal), first_layer_footprint(ps_vase)
    assert normal is not None and vase is not None
    assert not normal.differs_from(vase, 0.05)
    # The object is a 20 mm cylinder centred on the 200 mm bed.
    assert normal.min_x == pytest.approx(90.0, abs=0.5)
    assert normal.max_x == pytest.approx(110.0, abs=0.5)


def _synthetic_gcode(tmp_path, name: str, zs: list[float], *, layer_height: str = "0.2"):
    lines = ["M83", "G92 E0", "G1 X10 Y10 F1200"]
    for z in zs:
        lines += [
            ";LAYER_CHANGE",
            f";Z:{z:.3f}",
            f"G1 Z{z:.3f} F6000",
            "G1 X20 Y10 E0.5 F1200",
            "G1 X20 Y20 E0.5",
            "G1 X10 Y20 E0.5",
            "G1 X10 Y10 E0.5",
        ]
    lines += [
        "M104 S0",
        "; prusaslicer_config = begin",
        f"; layer_height = {layer_height}",
        "; first_layer_height = 0.2",
        "; nozzle_diameter = 0.4",
        "; filament_diameter = 1.75",
        "; bed_shape = 0x0,200x0,200x200,0x200",
        "; printer_model = MK4",
        "; prusaslicer_config = end",
    ]
    path = tmp_path / name
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    return parse_file(path)


def test_adaptive_layer_heights_outside_transition_band_are_permitted(tmp_path, capsys):
    # Adaptive normal uses 0.30 mm steps below Z=2.6 and above Z=3.2, matching the 0.20 mm
    # uniform vase strictly inside the [2.8, 3.2] transition band around cut Z=3.0.
    adaptive_zs = [0.2, 0.5, 0.8, 1.1, 1.4, 1.7, 2.0, 2.3, 2.6, 2.8, 3.0, 3.2, 3.5, 3.8, 4.1]
    uniform_zs = [round(0.2 * i, 3) for i in range(1, 21)]
    normal = _synthetic_gcode(tmp_path, "adaptive.gcode", adaptive_zs, layer_height="0.3")
    vase = _synthetic_gcode(tmp_path, "uniform.gcode", uniform_zs, layer_height="0.2")

    # Global check without cut_zs still rejects the config layer_height mismatch.
    with pytest.raises(CompatError, match="'layer_height'"):
        check_compatible(normal, vase)

    # Local transition-band check around Z=3.0 permits adaptive layers outside [2.8, 3.2].
    assert local_layer_height(normal, 3.0) == pytest.approx(0.2)
    assert transition_band(normal, 3.0, 0.2) == [2.8, 3.0, 3.2]
    check_compatible(normal, vase, cut_zs=[3.0])

    # End-to-end weld produces zero seam-step warning and validates cleanly.
    result = weld(normal, vase, [3.0])
    assert result.warnings == []

    out = tmp_path / "adaptive_welded.gcode"
    code = main(
        [
            "weld",
            "--normal",
            str(normal.path),
            "--vase",
            str(vase.path),
            "--at",
            "3.0",
            "-o",
            str(out),
        ]
    )
    capsys.readouterr()
    assert code == EXIT_OK
    assert check(out).ok


@pytest.mark.parametrize(
    "bad_zs",
    [
        # Diverges inside band right below cut_z (2.85 vs 2.80)
        [0.2, 0.6, 1.0, 1.4, 1.8, 2.2, 2.6, 2.85, 3.0, 3.2, 3.6],
        # Diverges inside band right above cut_z (3.15 vs 3.20)
        [0.2, 0.6, 1.0, 1.4, 1.8, 2.2, 2.6, 2.8, 3.0, 3.15, 3.6],
        # Snaps to a different Z at cut_z=3.0 (2.95 vs 3.00)
        [0.2, 0.6, 1.0, 1.4, 1.8, 2.2, 2.6, 2.8, 2.95, 3.2, 3.6],
    ],
)
def test_transition_band_mismatch_inside_band_is_strictly_refused(tmp_path, bad_zs):
    uniform_zs = [round(0.2 * i, 3) for i in range(1, 21)]
    normal = _synthetic_gcode(tmp_path, "bad.gcode", bad_zs, layer_height="0.2")
    vase = _synthetic_gcode(tmp_path, "uniform.gcode", uniform_zs, layer_height="0.2")

    with pytest.raises(CompatError, match="transition-band 'layer_height'"):
        check_compatible(normal, vase, cut_zs=[3.0])


def test_multi_cut_transition_band_enforces_every_cut(tmp_path):
    uniform_zs = [round(0.2 * i, 3) for i in range(1, 31)]  # 0.2 .. 6.0
    # Matches inside [2.8, 3.2] and [4.4, 4.8], varies freely outside both bands.
    ok_zs = [0.2, 0.5, 0.8, 1.2, 1.6, 2.0, 2.4, 2.8, 3.0, 3.2, 3.6, 4.0, 4.4, 4.6, 4.8, 5.2, 5.6]
    # Matches at 3.0, diverges at 4.6 (4.45 instead of 4.4).
    bad_second_zs = [
        0.2, 0.5, 0.8, 1.2, 1.6, 2.0, 2.4, 2.8, 3.0, 3.2, 3.6, 4.0, 4.45, 4.6, 4.8, 5.2, 5.6
    ]
    vase = _synthetic_gcode(tmp_path, "vase.gcode", uniform_zs, layer_height="0.2")
    ok_normal = _synthetic_gcode(tmp_path, "ok.gcode", ok_zs, layer_height="0.3")
    bad_normal = _synthetic_gcode(tmp_path, "bad2.gcode", bad_second_zs, layer_height="0.3")

    check_transition_band_compatible(ok_normal, vase, [3.0, 4.6])
    with pytest.raises(CompatError, match="4.600"):
        check_transition_band_compatible(bad_normal, vase, [3.0, 4.6])


def test_empty_cut_zs_falls_back_to_global_layer_height_check(tmp_path):
    normal = _synthetic_gcode(tmp_path, "a.gcode", [0.2, 0.4, 0.6, 0.8, 1.0], layer_height="0.2")
    vase = _synthetic_gcode(tmp_path, "b.gcode", [0.2, 0.5, 0.8, 1.1, 1.4], layer_height="0.3")
    with pytest.raises(CompatError, match="'layer_height'"):
        check_compatible(normal, vase, cut_zs=[])


def test_one_sided_out_of_range_cut_z_is_refused(tmp_path):
    short_normal = _synthetic_gcode(
        tmp_path, "short.gcode", [0.2, 0.4, 0.6, 0.8, 1.0], layer_height="0.2"
    )
    tall_vase = _synthetic_gcode(
        tmp_path,
        "tall.gcode",
        [0.2, 0.4, 0.6, 0.8, 1.0, 1.2, 1.4, 1.6, 1.8, 2.0],
        layer_height="0.2",
    )
    with pytest.raises(CompatError, match="no layer at Z=1.600"):
        check_compatible(short_normal, tall_vase, cut_zs=[1.6])
