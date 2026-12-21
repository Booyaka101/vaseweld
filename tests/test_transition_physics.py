"""Quantitative verification of opt-in scarf-joint Z/E ramp and volumetric pressure advance."""

from __future__ import annotations

import sys
from pathlib import Path

import pytest

from conftest import weld_argv
from vaseweld.cli import EXIT_OK, EXIT_USAGE, main
from vaseweld.parser import parse_file, parse_move, state_at, walk
from vaseweld.validate import check
from vaseweld.weld import WeldError, weld

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "sim"))

from deposit import seam_metrics  # noqa: E402

CUT_Z = 12.4
CUT_LAYER = 62


def _reparse(result, tmp_path: Path, name: str = "welded.gcode"):
    path = tmp_path / name
    path.write_text(
        result.newline.join(result.lines) + result.newline, encoding="utf-8", newline=""
    )
    return parse_file(path)


def _layer_flow_rates(gcode, layer_index: int) -> list[float]:
    layer = gcode.layers[layer_index - 1]
    cursor = state_at(gcode, layer.start)
    return [
        step.delta / step.dist
        for step in walk(gcode.layer_lines(layer), cursor)
        if step.kind == "move" and step.delta is not None and step.delta >= 0 and step.dist > 0
    ]


def test_default_weld_output_is_identical_when_scarf_and_pa_disabled(ps_normal, ps_vase):
    baseline = weld(ps_normal, ps_vase, CUT_Z)
    explicit_zero = weld(ps_normal, ps_vase, CUT_Z, pressure_advance=0.0, scarf_length=0.0)
    assert explicit_zero.lines == baseline.lines
    assert explicit_zero.summary() == baseline.summary()
    assert explicit_zero.ramps == baseline.ramps


def test_sim_deposit_proves_scarf_and_pa_reduce_discontinuity_and_seam_bump(
    ps_normal, ps_vase, tmp_path
):
    baseline = _reparse(weld(ps_normal, ps_vase, CUT_Z), tmp_path, "baseline.gcode")
    scarf_only = _reparse(
        weld(ps_normal, ps_vase, CUT_Z, scarf_length=15.0), tmp_path, "scarf.gcode"
    )
    scarf_pa = _reparse(
        weld(ps_normal, ps_vase, CUT_Z, scarf_length=15.0, pressure_advance=0.04),
        tmp_path,
        "scarf_pa.gcode",
    )

    m_base = seam_metrics(baseline, CUT_LAYER, nozzle_lag=0.04, ramp_in=True)
    m_scarf = seam_metrics(scarf_only, CUT_LAYER, nozzle_lag=0.04, ramp_in=True)
    target_profile = _layer_flow_rates(scarf_only, CUT_LAYER)
    m_scarf_pa = seam_metrics(
        scarf_pa,
        CUT_LAYER,
        nozzle_lag=0.04,
        ramp_in=True,
        target_flows=target_profile,
    )

    # Scarf-joint Z/E ramp sharply cuts both entry flow discontinuity and gap-relative seam bump.
    assert m_scarf.entry_flow_step < m_base.entry_flow_step * 0.25
    assert m_scarf.max_flow_step < m_base.max_flow_step * 0.25
    assert m_scarf.peak_overfill < m_base.peak_overfill * 0.5
    assert m_scarf.mean_early_overfill < m_base.mean_early_overfill * 0.5

    # Arc-length volumetric pressure advance cancels first-order nozzle compliance lag.
    assert m_scarf_pa.lag_tracking_rmse < m_scarf.lag_tracking_rmse * 0.25
    assert m_scarf_pa.max_flow_step < m_base.max_flow_step * 0.25
    assert m_scarf_pa.peak_overfill < m_base.peak_overfill * 0.5


def test_sim_deposit_proves_ramp_out_scarf_and_pa_reduce_exit_discontinuity(
    ps_normal, ps_vase, tmp_path
):
    baseline = _reparse(
        weld(ps_normal, ps_vase, CUT_Z, first_role="vase"), tmp_path, "out_base.gcode"
    )
    scarf_only = _reparse(
        weld(ps_normal, ps_vase, CUT_Z, first_role="vase", scarf_length=15.0),
        tmp_path,
        "out_scarf.gcode",
    )
    scarf_pa = _reparse(
        weld(
            ps_normal,
            ps_vase,
            CUT_Z,
            first_role="vase",
            scarf_length=15.0,
            pressure_advance=0.04,
        ),
        tmp_path,
        "out_scarf_pa.gcode",
    )

    exit_layer = CUT_LAYER - 1
    m_base = seam_metrics(baseline, exit_layer, nozzle_lag=0.04, ramp_in=False)
    m_scarf = seam_metrics(scarf_only, exit_layer, nozzle_lag=0.04, ramp_in=False)
    target_profile = _layer_flow_rates(scarf_only, exit_layer)
    m_scarf_pa = seam_metrics(
        scarf_pa,
        exit_layer,
        nozzle_lag=0.04,
        ramp_in=False,
        target_flows=target_profile,
    )

    assert m_scarf.entry_flow_step < m_base.entry_flow_step * 0.25
    assert m_scarf_pa.lag_tracking_rmse < m_scarf.lag_tracking_rmse * 0.35


@pytest.mark.parametrize("slicer", ["prusa", "orca", "bambu"])
@pytest.mark.parametrize(
    "cuts,first_role",
    [([CUT_Z], "normal"), ([CUT_Z], "vase"), ([CUT_Z, 30.0], "normal")],
)
def test_scarf_and_pa_survive_check_across_slicers_and_directions(
    request, tmp_path, slicer, cuts, first_role
):
    normal = request.getfixturevalue(
        {"prusa": "ps_normal", "orca": "orca_normal", "bambu": "bambu_normal"}[slicer]
    )
    vase = request.getfixturevalue(
        {"prusa": "ps_vase", "orca": "orca_vase", "bambu": "bambu_vase"}[slicer]
    )
    result = weld(
        normal,
        vase,
        cuts,
        first_role=first_role,
        scarf_length=15.0,
        pressure_advance=0.04,
    )
    out = _reparse(result, tmp_path, f"{slicer}_{first_role}.gcode")
    report = check(out.path)
    assert report.ok, " | ".join([report.summary()] + [str(p) for p in report.problems])

    # Confirm the scarf actually modified transition Z coordinates monotonically.
    transition = out.layers[CUT_LAYER - 1 if first_role == "normal" else CUT_LAYER - 2]
    zs = [
        move.z
        for line in out.layer_lines(transition)
        if (move := parse_move(line)) is not None and move.z is not None
    ]
    assert zs == sorted(zs)


def test_cli_accepts_and_reports_scarf_and_pressure_advance(tmp_path, capsys):
    out = tmp_path / "scarf.gcode"
    code = main(
        weld_argv(
            normal="prusaslicer_normal_40mm.gcode",
            vase="prusaslicer_vase_40mm.gcode",
            at="12.4",
            output=out,
            extra=["--scarf-length", "15", "--pressure-advance", "0.04"],
        )
    )
    captured = capsys.readouterr()
    assert code == EXIT_OK
    assert "scarf 15 mm, PA 0.04s" in captured.out
    assert check(out).ok


@pytest.mark.parametrize(
    "kwargs,match",
    [
        ({"pressure_advance": -0.01}, "pressure_advance"),
        ({"pressure_advance": 5.0}, "pressure_advance"),
        ({"pressure_advance": float("nan")}, "pressure_advance"),
        ({"scarf_length": -1.0}, "scarf_length"),
        ({"scarf_length": float("inf")}, "scarf_length"),
    ],
)
def test_invalid_transition_physics_options_are_refused(small_normal, small_vase, kwargs, match):
    with pytest.raises(WeldError, match=match):
        weld(small_normal, small_vase, 3.0, **kwargs)


@pytest.mark.parametrize(
    "flag,value",
    [
        ("--pressure-advance", "-0.1"),
        ("--pressure-advance", "3.0"),
        ("--scarf-length", "-5"),
    ],
)
def test_cli_refuses_out_of_range_transition_physics_flags(tmp_path, capsys, flag, value):
    out = tmp_path / "nope.gcode"
    code = main(weld_argv(output=out, extra=[flag, value]))
    captured = capsys.readouterr()
    assert code == EXIT_USAGE
    assert flag in captured.err
    assert not out.exists()
