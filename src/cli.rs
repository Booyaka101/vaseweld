//! Command line entry point for vaseweld.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};

use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::bgcode::{encode_with_thumbnails as encode_bgcode, pick_thumbnails};
use crate::compat::check_compatible;
use crate::error::{Error, Result};
use crate::files::{atomic_write_bytes, atomic_write_text, same_file};
use crate::parser::{parse_file, GcodeFile};
use crate::preflight::check_plate;
use crate::preview::write as write_preview;
use crate::slicer::{
    dropped_supports, find_auto_slicer, infer_flavor_from_path, merged_config, normal_overrides,
    parse_setting, partition_orca_loads, probe_slicer, run_orca_slice, run_slice,
    slicer_display_name, stage_orca_pass, supports_are_on, unrecoverable_vase, version_complaint,
    SlicerFlavor, ORCA_NORMAL_OVERRIDES, ORCA_SPIRAL_OVERRIDES, SPIRAL_VASE_OVERRIDES,
};
use crate::threemf::{detect_project_flavor, is_gcode_3mf, repack_gcode_3mf, selected_plate};
use crate::validate::check as run_check;
use crate::weld::{range_error, weld};
use crate::VERSION;

pub const EXIT_OK: i32 = 0;
pub const EXIT_PROBLEMS: i32 = 1;
pub const EXIT_USAGE: i32 = 2;

const EPILOG: &str = r#"With PrusaSlicer, OrcaSlicer, or BambuStudio installed, one command does it all:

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

  vaseweld weld --normal C:\prints\base.gcode --at 12.4"#;

#[derive(Parser, Debug)]
#[command(
    name = "vaseweld",
    version = VERSION,
    about = "Weld two G-code files sliced from the same plate at a chosen Z height.",
    after_help = EPILOG,
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, ValueEnum)]
enum SlicerChoice {
    Auto,
    Prusa,
    Orca,
    Bambu,
}

impl SlicerChoice {
    fn as_str(self) -> &'static str {
        match self {
            SlicerChoice::Auto => "auto",
            SlicerChoice::Prusa => "prusa",
            SlicerChoice::Orca => "orca",
            SlicerChoice::Bambu => "bambu",
        }
    }
}

#[derive(Args, Debug)]
struct WeldOptions {
    /// Cut height in mm; repeat it to alternate again.
    #[arg(long = "at", required = true, value_name = "Z", allow_hyphen_values = true, value_parser = parse_finite_z)]
    at: Vec<f64>,

    /// Start with the vase part below the first cut instead of the normal part.
    #[arg(long = "vase-first")]
    vase_first: bool,

    /// Flow ratio the vase transition layer ramps up from.
    #[arg(long = "start-flow", value_name = "RATIO", allow_hyphen_values = true)]
    start_flow: Option<f64>,

    /// Flow ratio the last vase layer ramps down to.
    #[arg(long = "finish-flow", value_name = "RATIO", allow_hyphen_values = true)]
    finish_flow: Option<f64>,

    /// Do not retract before the seam travel; the retraction state is still matched.
    #[arg(long = "no-seam-retract")]
    no_seam_retract: bool,

    /// Opt-in arc-length volumetric pressure-advance constant in seconds.
    #[arg(long = "pressure-advance", default_value_t = 0.0, value_name = "SECONDS", allow_hyphen_values = true, value_parser = parse_finite_pa)]
    pressure_advance: f64,

    /// Opt-in tapered scarf-joint Z/E ramp length in mm.
    #[arg(long = "scarf-length", default_value_t = 0.0, value_name = "MM", allow_hyphen_values = true, value_parser = parse_finite_scarf)]
    scarf_length: f64,

    /// Report the plan and write nothing.
    #[arg(long = "dry-run")]
    dry_run: bool,

    /// Weld even if the two files disagree on printer or plate settings.
    #[arg(long = "force")]
    force: bool,

    /// 1-based plate number to read or slice in a multi-plate .3mf / .gcode.3mf.
    #[arg(long = "plate", value_name = "N", value_parser = parse_positive_int)]
    plate: Option<u32>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Splice a normal slice and a spiral vase slice at a Z height.
    Weld {
        /// The non-vase slice (.gcode, .bgcode, .gcode.3mf).
        #[arg(long = "normal")]
        normal: Option<PathBuf>,
        /// The spiral vase slice (.gcode, .bgcode, .gcode.3mf).
        #[arg(long = "vase")]
        vase: Option<PathBuf>,
        /// 1-based plate number to read from --normal (overrides --plate).
        #[arg(long = "normal-plate", value_name = "N", value_parser = parse_positive_int)]
        normal_plate: Option<u32>,
        /// 1-based plate number to read from --vase (overrides --plate).
        #[arg(long = "vase-plate", value_name = "N", value_parser = parse_positive_int)]
        vase_plate: Option<u32>,
        /// File to write (.gcode, .bgcode, or .gcode.3mf).
        #[arg(short = 'o', long = "output")]
        output: Option<PathBuf>,
        /// Trailing hook file passed by a slicer post-processing script.
        gcode: Option<PathBuf>,
        #[command(flatten)]
        opts: WeldOptions,
    },
    /// Slice a project twice with PrusaSlicer, OrcaSlicer, or BambuStudio and weld.
    Auto {
        /// A .3mf project, or any model file the slicer opens (.stl, .obj, .step).
        project: PathBuf,
        /// File to write.
        #[arg(short = 'o', long = "output")]
        output: Option<PathBuf>,
        #[command(flatten)]
        opts: WeldOptions,
        /// Slicer backend to drive.
        #[arg(long = "slicer", value_enum, default_value_t = SlicerChoice::Auto)]
        slicer: SlicerChoice,
        /// A slicer config to slice with (.ini for PrusaSlicer, .json for Orca/Bambu).
        #[arg(long = "load", value_name = "CONFIG")]
        load: Vec<PathBuf>,
        /// Pass one slicer setting (KEY=VALUE) to both passes.
        #[arg(long = "set", value_name = "KEY=VALUE")]
        settings: Vec<String>,
        /// The slicer binary or .app bundle.
        #[arg(long = "slicer-path", value_name = "PATH")]
        slicer_path: Option<PathBuf>,
        /// Run against a slicer version auto is not verified on.
        #[arg(long = "force-slicer-version")]
        force_slicer_version: bool,
        /// Give up on a slicing pass after this many seconds.
        #[arg(long = "slicer-timeout", value_name = "SECONDS", allow_hyphen_values = true, value_parser = parse_positive_finite)]
        slicer_timeout: Option<f64>,
        /// Write the two intermediate slices here instead of a temporary directory.
        #[arg(long = "keep-slices", value_name = "DIR")]
        keep_slices: Option<PathBuf>,
        /// Print each slicer command line and everything it prints.
        #[arg(long = "verbose")]
        verbose: bool,
    },
    /// Draw the toolpath into one self-contained HTML file.
    Preview {
        /// G-code or .gcode.3mf file to draw.
        file: PathBuf,
        /// Defaults to FILE.html.
        #[arg(short = 'o', long = "output")]
        output: Option<PathBuf>,
        /// 1-based plate number to read in a multi-plate .3mf / .gcode.3mf.
        #[arg(long = "plate", value_name = "N", value_parser = parse_positive_int)]
        plate: Option<u32>,
    },
    /// Report the Z ladder so you can pick a cut without guessing.
    Layers {
        /// G-code or .gcode.3mf file to inspect.
        file: PathBuf,
        /// Print every layer, not just the summary.
        #[arg(long = "all")]
        all: bool,
        /// 1-based plate number to read in a multi-plate .3mf / .gcode.3mf.
        #[arg(long = "plate", value_name = "N", value_parser = parse_positive_int)]
        plate: Option<u32>,
    },
    /// Verify Z, extrusion, retractions and the temperature timeline.
    Check {
        /// G-code or .gcode.3mf file to check.
        file: PathBuf,
        /// Print a machine-readable report.
        #[arg(long = "json")]
        json: bool,
        /// 1-based plate number to read in a multi-plate .3mf / .gcode.3mf.
        #[arg(long = "plate", value_name = "N", value_parser = parse_positive_int)]
        plate: Option<u32>,
    },
}

fn parse_finite(text: &str, what: &str, positive: bool) -> std::result::Result<f64, String> {
    let val = text.parse::<f64>().unwrap_or(f64::NAN);
    if !val.is_finite() || (positive && val <= 0.0) {
        return Err(format!("{what}, got '{text}'"));
    }
    Ok(val)
}

fn parse_finite_z(text: &str) -> std::result::Result<f64, String> {
    parse_finite(text, "cut height must be a number of mm", false)
}

fn parse_finite_pa(text: &str) -> std::result::Result<f64, String> {
    parse_finite(
        text,
        "pressure advance must be a finite number of seconds",
        false,
    )
}

fn parse_finite_scarf(text: &str) -> std::result::Result<f64, String> {
    parse_finite(text, "scarf length must be a finite number of mm", false)
}

const MAX_SLICER_TIMEOUT_S: f64 = 86_400.0;

fn parse_positive_finite(text: &str) -> std::result::Result<f64, String> {
    let val = parse_finite(text, "timeout must be a positive number of seconds", true)?;
    if val > MAX_SLICER_TIMEOUT_S {
        return Err(format!(
            "timeout must be at most {MAX_SLICER_TIMEOUT_S} seconds, got '{text}'"
        ));
    }
    Ok(val)
}

fn parse_positive_int(text: &str) -> std::result::Result<u32, String> {
    let val = text.parse::<i64>().unwrap_or(0);
    if val < 1 {
        return Err(format!(
            "plate number must be a positive integer, got '{text}'"
        ));
    }
    u32::try_from(val).map_err(|_| format!("plate number out of range, got '{text}'"))
}

fn validate_flow(name: &str, value: Option<f64>) -> Result<()> {
    if let Some(v) = value {
        if !(0.0..=1.0).contains(&v) {
            return Err(Error::Weld(format!(
                "{name} must be between 0 and 1, got {v}"
            )));
        }
    }
    Ok(())
}

fn validate_transition_options(pressure_advance: f64, scarf_length: f64) -> Result<()> {
    if !(0.0..=2.0).contains(&pressure_advance) {
        return Err(Error::Weld(format!(
            "--pressure-advance must be between 0 and 2 s, got {pressure_advance}"
        )));
    }
    if scarf_length < 0.0 {
        return Err(Error::Weld(format!(
            "--scarf-length must be non-negative, got {scarf_length}"
        )));
    }
    Ok(())
}

fn has_ext(path: &Path, target: &str) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(target))
}

fn reject_unwritable_output(output: &Path, taken: &[(PathBuf, &str)]) -> Result<()> {
    if output.is_dir() {
        return Err(Error::Gcode(format!(
            "{} is a directory. Give -o a file name.",
            output.display()
        )));
    }
    let parent = output.parent().unwrap_or_else(|| Path::new("."));
    let check_parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    if !check_parent.is_dir() {
        return Err(Error::Gcode(format!(
            "{}: cannot write (no such directory {})",
            output.display(),
            check_parent.display()
        )));
    }
    for (p, what) in taken {
        if same_file(output, p) {
            return Err(Error::Gcode(format!(
                "{} is {what}. Give -o a different name.",
                output.display()
            )));
        }
    }
    Ok(())
}

fn resolve_inputs(
    normal: Option<PathBuf>,
    vase: Option<PathBuf>,
    output: Option<PathBuf>,
    gcode: Option<PathBuf>,
) -> Result<(PathBuf, PathBuf, PathBuf)> {
    let (mut n, mut v, mut out) = (normal, vase, output);
    if let Some(hook) = gcode {
        if n.is_some() && v.is_some() {
            return Err(Error::Weld(format!(
                "--normal and --vase are both set, so {} has no role. Drop one of them when a slicer passes the file it just wrote.",
                hook.display()
            )));
        }
        if n.is_none() {
            n = Some(hook.clone());
        } else {
            v = Some(hook.clone());
        }
        if out.is_none() {
            out = Some(hook);
        }
    }
    let (Some(np), Some(vp)) = (n, v) else {
        return Err(Error::Weld(
            "need both slices: pass --normal and --vase, or pass one of them plus the file a slicer post-processing hook hands over as the last argument".into(),
        ));
    };
    let Some(op) = out else {
        return Err(Error::Weld("no destination: pass -o/--output".into()));
    };
    Ok((np, vp, op))
}

fn pick_3mf_template(
    output: &Path,
    normal_path: &Path,
    vase_path: &Path,
) -> Result<Option<PathBuf>> {
    if !has_ext(output, "3mf") {
        return Ok(None);
    }
    if is_gcode_3mf(normal_path) {
        return Ok(Some(normal_path.to_path_buf()));
    }
    if is_gcode_3mf(vase_path) {
        return Ok(Some(vase_path.to_path_buf()));
    }
    Err(Error::Weld(format!(
        "{}: cannot write a .gcode.3mf package without a .gcode.3mf input to use as template. Pass a sliced .gcode.3mf input, or give -o a .gcode name.",
        output.display()
    )))
}

#[allow(clippy::too_many_arguments)]
fn weld_files(
    opts: &WeldOptions,
    out: &mut dyn Write,
    err: &mut dyn Write,
    normal: &GcodeFile,
    vase: &GcodeFile,
    output: &Path,
    template_3mf: Option<&Path>,
    plate: Option<u32>,
) -> Result<i32> {
    if let Err(compat_err) = check_compatible(normal, vase, Some(&opts.at)) {
        if !opts.force {
            return Err(compat_err);
        }
        let _ = writeln!(err, "warning: {compat_err}");
        let _ = writeln!(err, "warning: continuing because --force was given");
    }

    let first_role = if opts.vase_first { "vase" } else { "normal" };
    let result = weld(
        normal,
        vase,
        &opts.at,
        first_role,
        opts.start_flow,
        opts.finish_flow,
        !opts.no_seam_retract,
        opts.pressure_advance,
        opts.scarf_length,
    )?;

    if !opts.dry_run {
        let mut text = result.lines.join(result.newline);
        text.push_str(result.newline);
        if let Some(tpl) = template_3mf {
            repack_gcode_3mf(
                tpl,
                &text,
                output,
                plate.unwrap_or(1),
                result.filament_mm,
                result.filament_g,
            )?;
        } else if has_ext(output, "bgcode") {
            let (first, second) = if opts.vase_first {
                (vase, normal)
            } else {
                (normal, vase)
            };
            let thumbnails = pick_thumbnails(&first.bgcode_thumbnails, &second.bgcode_thumbnails);
            let encoded = encode_bgcode(&text, thumbnails)?;
            atomic_write_bytes(output, &encoded)?;
        } else {
            atomic_write_text(output, &text)?;
        }
    }

    for line in result.summary() {
        let _ = writeln!(out, "{line}");
    }
    let verb = if opts.dry_run { "would write" } else { "wrote" };
    let _ = writeln!(
        out,
        "{verb} {} ({} lines)",
        output.display(),
        result.lines.len()
    );
    for warning in &result.warnings {
        let _ = writeln!(err, "warning: {warning}");
    }
    if !result.stats_removed.is_empty() {
        let _ = writeln!(
            err,
            "note: removed {}, which cannot be recomputed from these two files",
            result.stats_removed.join(" and ")
        );
    }
    if let Ok(dest) = std::env::var("SLIC3R_PP_OUTPUT_NAME") {
        if !dest.is_empty() {
            let _ = writeln!(out, "slicer will save it as {dest}");
        }
    }
    Ok(EXIT_OK)
}

#[allow(clippy::too_many_arguments)]
fn run_weld(
    normal_arg: Option<PathBuf>,
    vase_arg: Option<PathBuf>,
    normal_plate: Option<u32>,
    vase_plate: Option<u32>,
    output_arg: Option<PathBuf>,
    gcode_arg: Option<PathBuf>,
    opts: &WeldOptions,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<i32> {
    validate_flow("--start-flow", opts.start_flow)?;
    validate_flow("--finish-flow", opts.finish_flow)?;
    validate_transition_options(opts.pressure_advance, opts.scarf_length)?;
    let (normal_path, vase_path, output) =
        resolve_inputs(normal_arg, vase_arg, output_arg, gcode_arg)?;
    let eff_normal_plate = normal_plate.or(opts.plate);
    let eff_vase_plate = vase_plate.or(opts.plate);
    let normal = parse_file(&normal_path, eff_normal_plate)?;
    let vase = parse_file(&vase_path, eff_vase_plate)?;
    let template_3mf = pick_3mf_template(&output, &normal_path, &vase_path)?;
    let repack_plate = match template_3mf.as_deref() {
        Some(tpl) => {
            let tpl_plate = if tpl == normal_path.as_path() {
                eff_normal_plate
            } else {
                eff_vase_plate
            };
            Some(selected_plate(tpl, tpl_plate)?)
        }
        None => None,
    };
    weld_files(
        opts,
        out,
        err,
        &normal,
        &vase,
        &output,
        template_3mf.as_deref(),
        repack_plate,
    )
}

fn mode_divergence(normal: &GcodeFile, vase: &GcodeFile, slicer_name: &str) -> Option<String> {
    let key =
        if normal.config.contains_key("spiral_vase") || vase.config.contains_key("spiral_vase") {
            "spiral_vase"
        } else {
            "spiral_mode"
        };
    let (Some(n_val), Some(v_val)) = (normal.config.get(key), vase.config.get(key)) else {
        return None;
    };
    if n_val == "0" && v_val == "1" {
        return None;
    }
    let what = if n_val == "1" && v_val == "0" {
        "the normal pass came out as a vase and the spiral vase pass came out normal".to_string()
    } else {
        let both = if n_val == "1" && v_val == "1" {
            "as a vase"
        } else {
            "with spiral vase off"
        };
        format!("both passes were sliced {both}")
    };
    Some(format!(
        "{what} ({key}={n_val} and {v_val}), so there is nothing to weld. {slicer_name} did not take the override; run with --verbose to see the command line it was given."
    ))
}

fn ladder(gcode: &GcodeFile) -> Vec<f64> {
    gcode.layers.iter().map(|l| l.z).collect()
}

fn ladder_report(gcode: &GcodeFile, name: Option<&str>) -> Vec<String> {
    let zs = ladder(gcode);
    let mut steps = BTreeSet::new();
    for pair in zs.windows(2) {
        let s = ((pair[1] - pair[0]) * 10000.0).round_ties_even() as i64;
        steps.insert(s);
    }
    let owner = name
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| gcode.file_name());
    let mut lines = vec![format!(
        "{owner}: {} layers, Z {:.3} to {:.3}",
        zs.len(),
        zs[0],
        zs.last().unwrap()
    )];
    if steps.len() == 1 {
        let s = *steps.iter().next().unwrap() as f64 / 10000.0;
        lines.push(format!("layer height: {s:.3} mm"));
    } else {
        let min_s = *steps.iter().next().unwrap() as f64 / 10000.0;
        let max_s = *steps.iter().next_back().unwrap() as f64 / 10000.0;
        lines.push(format!(
            "layer height: varies, {min_s:.3} to {max_s:.3} mm. Both slices must match layer Z inside each cut's transition band."
        ));
    }
    lines.push(format!(
        "weldable range: Z {:.3} to {:.3} (layers 2 to {})",
        zs[1],
        zs.last().unwrap(),
        zs.len()
    ));
    lines
}

fn ladder_divergence(
    normal: &GcodeFile,
    vase: &GcodeFile,
    tail: &str,
    slicer_name: &str,
) -> Option<String> {
    let a = ladder(normal);
    let b = ladder(vase);
    if a == b {
        return None;
    }
    let head = "the two slices disagree about layer Z, so welding them would produce a plausible-looking file that does not print. ";
    for (idx, (left, right)) in a.iter().zip(&b).enumerate() {
        if left != right {
            let cause = if supports_are_on(&normal.config) {
                format!(
                    "The normal pass was sliced with support material and the spiral vase pass cannot be, because {slicer_name} refuses that combination, and supports move the layer Zs. Turn supports off for this plate."
                )
            } else {
                "Adaptive or variable layer height does this; match layer Z inside each cut's transition band or slice at a fixed layer height."
                    .to_string()
            };
            return Some(format!(
                "{head}Layer {} is Z {left:.3} in the normal pass and Z {right:.3} in the spiral vase pass. {cause}{tail}",
                idx + 1
            ));
        }
    }
    Some(format!(
        "{head}The normal pass has {} layers and the spiral vase pass {}, agreeing up to the shorter of the two.{tail}",
        a.len(),
        b.len()
    ))
}

fn preliminary_flavor(
    requested: SlicerChoice,
    project_flavor: Option<SlicerFlavor>,
    slicer_path: Option<&Path>,
) -> Option<SlicerFlavor> {
    match requested {
        SlicerChoice::Prusa => Some(SlicerFlavor::Prusa),
        SlicerChoice::Orca => Some(SlicerFlavor::Orca),
        SlicerChoice::Bambu => Some(SlicerFlavor::Bambu),
        SlicerChoice::Auto => {
            project_flavor.or_else(|| slicer_path.and_then(infer_flavor_from_path))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_auto(
    project: PathBuf,
    output_arg: Option<PathBuf>,
    opts: &WeldOptions,
    slicer_choice: SlicerChoice,
    load: &[PathBuf],
    raw_settings: &[String],
    slicer_path_arg: Option<&Path>,
    force_slicer_version: bool,
    slicer_timeout: Option<f64>,
    keep_slices: Option<&Path>,
    verbose: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<i32> {
    validate_flow("--start-flow", opts.start_flow)?;
    validate_flow("--finish-flow", opts.finish_flow)?;
    validate_transition_options(opts.pressure_advance, opts.scarf_length)?;
    let plate = check_plate(&project, opts.plate)?;
    let project_flavor = detect_project_flavor(&project).and_then(|s| match s {
        "prusa" => Some(SlicerFlavor::Prusa),
        "orca" => Some(SlicerFlavor::Orca),
        "bambu" => Some(SlicerFlavor::Bambu),
        _ => None,
    });

    for cfg in load {
        if !cfg.is_file() {
            return Err(Error::Slicer(format!(
                "{}: no such config file. Check --load.",
                cfg.display()
            )));
        }
    }

    let hint_flavor = preliminary_flavor(slicer_choice, project_flavor, slicer_path_arg);
    for item in raw_settings {
        parse_setting(item, hint_flavor)?;
    }

    let (slicer_bin, detected_flavor) =
        find_auto_slicer(slicer_path_arg, project_flavor, slicer_choice.as_str())?;
    let found = probe_slicer(&slicer_bin, detected_flavor, project_flavor)?;
    let mut parsed_settings = Vec::with_capacity(raw_settings.len());
    for item in raw_settings {
        parsed_settings.push(parse_setting(item, Some(found.flavor))?);
    }

    let is_orca_bambu = matches!(found.flavor, SlicerFlavor::Orca | SlicerFlavor::Bambu);
    let default_ext = if is_orca_bambu {
        ".gcode.3mf"
    } else {
        ".gcode"
    };
    let stem = project
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "project".to_string());
    let output = output_arg.unwrap_or_else(|| {
        let fname = format!("{stem}-vaseweld{default_ext}");
        match project.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.join(fname),
            _ => PathBuf::from(fname),
        }
    });
    let mut protected = vec![(project.clone(), "the project itself")];
    for cfg in load {
        protected.push((cfg.clone(), "a --load config"));
    }
    if is_orca_bambu && !load.is_empty() {
        partition_orca_loads(load)?;
    }

    if let Some(complaint) = version_complaint(&found) {
        if complaint.fatal && !force_slicer_version {
            return Err(Error::Slicer(format!(
                "{} Pass --force-slicer-version to run anyway.",
                complaint.message
            )));
        }
        let _ = writeln!(err, "warning: {}", complaint.message);
    }

    let _ = writeln!(
        out,
        "slicer: {} ({})",
        found.path.display(),
        found.version()
    );
    let _ = writeln!(out, "{}", plate.describe());

    let config = merged_config(&project, load);
    for w in [
        unrecoverable_vase(&config, found.flavor),
        dropped_supports(&config, found.flavor),
    ]
    .into_iter()
    .flatten()
    {
        let _ = writeln!(err, "warning: {w}");
    }

    let slicer_name = slicer_display_name(found.flavor);
    let slice_plate = if is_orca_bambu {
        Some(opts.plate.or(plate.plate_id).unwrap_or(1))
    } else {
        None
    };
    let prusa_settings: Vec<String> = parsed_settings
        .iter()
        .map(|(k, v)| format!("--{}={v}", k.replace('_', "-")))
        .collect();
    let user_overrides: BTreeMap<String, String> = parsed_settings.into_iter().collect();

    let _temp_work;
    let workdir = match keep_slices {
        Some(k) => {
            std::fs::create_dir_all(k).map_err(|e| {
                Error::Gcode(format!(
                    "{}: cannot use for --keep-slices ({e})",
                    k.display()
                ))
            })?;
            let _ = writeln!(out, "keeping both slices in {}", k.display());
            k.to_path_buf()
        }
        None => {
            let td = tempfile::Builder::new()
                .prefix("vaseweld-")
                .tempdir()
                .map_err(|e| Error::Gcode(format!("cannot create temp dir ({e})")))?;
            let p = td.path().to_path_buf();
            _temp_work = td;
            p
        }
    };

    let pass_ext = if is_orca_bambu {
        ".gcode.3mf"
    } else {
        ".gcode"
    };
    let normal_path = workdir.join(format!("{stem}-normal{pass_ext}"));
    let vase_path = workdir.join(format!("{stem}-spiral{pass_ext}"));
    reject_unwritable_output(&normal_path, &protected)?;
    reject_unwritable_output(&vase_path, &protected)?;

    let mut out_protected = protected;
    out_protected.push((normal_path.clone(), "where the normal pass goes"));
    out_protected.push((vase_path.clone(), "where the spiral vase pass goes"));
    reject_unwritable_output(&output, &out_protected)?;

    if !is_orca_bambu && has_ext(&output, "3mf") {
        return Err(Error::Weld(format!(
            "{}: PrusaSlicer exports plain G-code, not .gcode.3mf. Give -o a .gcode name, or use --slicer orca/bambu.",
            output.display()
        )));
    }

    let proj_name = project
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| project.display().to_string());

    let stage_td = tempfile::Builder::new()
        .prefix("vaseweld-stage-")
        .tempdir()
        .map_err(|e| Error::Gcode(format!("cannot create staging dir ({e})")))?;

    let mut normal_parsed: Option<GcodeFile> = None;
    let prusa_normal_ov = normal_overrides(&config);
    let prusa_spiral_ov: Vec<String> = SPIRAL_VASE_OVERRIDES
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let mut orca_normal_ov = user_overrides.clone();
    for &(k, v) in ORCA_NORMAL_OVERRIDES {
        orca_normal_ov.insert(k.to_string(), v.to_string());
    }
    let mut orca_spiral_ov = user_overrides;
    for &(k, v) in ORCA_SPIRAL_OVERRIDES {
        orca_spiral_ov.insert(k.to_string(), v.to_string());
    }

    for (step, (dest, label, prusa_ov, orca_ov)) in [
        (&normal_path, "normal", &prusa_normal_ov, &orca_normal_ov),
        (&vase_path, "spiral vase", &prusa_spiral_ov, &orca_spiral_ov),
    ]
    .into_iter()
    .enumerate()
    {
        let _ = writeln!(out, "pass {}/2 {label}", step + 1);
        let _ = out.flush();
        let echo_writer: Option<&mut dyn Write> = if verbose { Some(out) } else { None };
        if is_orca_bambu {
            let (pass_src, settings_files, filament_files) = stage_orca_pass(
                &project,
                stage_td.path(),
                &label.replace(' ', "_"),
                orca_ov,
                load,
            )?;
            run_orca_slice(
                &found,
                &pass_src,
                dest,
                slice_plate.unwrap_or(1),
                &settings_files,
                &filament_files,
                slicer_timeout,
                echo_writer,
            )?;
        } else {
            run_slice(
                &found,
                &project,
                dest,
                prusa_ov,
                load,
                &prusa_settings,
                slicer_timeout,
                echo_writer,
            )?;
        }
        if step == 0 {
            let n = parse_file(dest, slice_plate)?;
            for &req in &opts.at {
                if let Some(msg) = range_error(&n, req, Some(&proj_name)) {
                    return Err(Error::Weld(msg));
                }
            }
            normal_parsed = Some(n);
        }
    }
    drop(stage_td);

    let normal = normal_parsed.expect("normal pass completed");
    let vase = parse_file(&vase_path, slice_plate)?;
    let look = match keep_slices {
        Some(_) => format!(" Both passes are in {}.", workdir.display()),
        None => " Re-run with --keep-slices to look at both passes.".to_string(),
    };
    if let Some(div) = ladder_divergence(&normal, &vase, &look, slicer_name)
        .or_else(|| mode_divergence(&normal, &vase, slicer_name))
    {
        return Err(Error::Weld(div));
    }
    for line in ladder_report(&vase, Some(&proj_name)) {
        let _ = writeln!(out, "{line}");
    }
    let template_3mf = (is_orca_bambu && has_ext(&output, "3mf")).then_some(normal_path.as_path());
    weld_files(
        opts,
        out,
        err,
        &normal,
        &vase,
        &output,
        template_3mf,
        template_3mf.and(slice_plate),
    )
}

fn run_preview(
    file: PathBuf,
    output: Option<PathBuf>,
    plate: Option<u32>,
    out: &mut dyn Write,
) -> Result<i32> {
    let dest = output.unwrap_or_else(|| file.with_extension("html"));
    if same_file(&dest, &file) {
        return Err(Error::Gcode(format!(
            "{} is the G-code file itself. Give -o a different name.",
            dest.display()
        )));
    }
    let written = write_preview(&dest, &file, plate)?;
    let size_kb = std::fs::metadata(&written)
        .map(|m| m.len() as f64 / 1024.0)
        .unwrap_or(0.0);
    let _ = writeln!(
        out,
        "wrote {} ({size_kb:.0} KB), open it in any browser",
        written.display()
    );
    Ok(EXIT_OK)
}

fn run_layers(file: PathBuf, all: bool, plate: Option<u32>, out: &mut dyn Write) -> Result<i32> {
    let gcode = parse_file(&file, plate)?;
    for line in ladder_report(&gcode, None) {
        let _ = writeln!(out, "{line}");
    }
    if all {
        for layer in &gcode.layers {
            let _ = writeln!(out, "  layer {:4}  Z {:.3}", layer.index, layer.z);
        }
    }
    Ok(EXIT_OK)
}

fn run_check_cmd(
    file: PathBuf,
    json: bool,
    plate: Option<u32>,
    out: &mut dyn Write,
) -> Result<i32> {
    let report = run_check(&file, plate)?;
    if json {
        let _ = writeln!(out, "{}", report.to_json_string());
    } else {
        let _ = writeln!(out, "{}", report.summary());
        for problem in &report.problems {
            let _ = writeln!(out, "{problem}");
        }
    }
    Ok(if report.ok() { EXIT_OK } else { EXIT_PROBLEMS })
}

pub fn run_with_args(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let mut full = Vec::with_capacity(args.len() + 1);
    full.push("vaseweld".to_string());
    full.extend(args.iter().cloned());

    let cli = match Cli::try_parse_from(&full) {
        Ok(c) => c,
        Err(e) => {
            if e.use_stderr() {
                let _ = write!(err, "{e}");
                return EXIT_USAGE;
            }
            let _ = write!(out, "{e}");
            return EXIT_OK;
        }
    };

    let result = match cli.command {
        Commands::Weld {
            normal,
            vase,
            normal_plate,
            vase_plate,
            output,
            gcode,
            opts,
        } => run_weld(
            normal,
            vase,
            normal_plate,
            vase_plate,
            output,
            gcode,
            &opts,
            out,
            err,
        ),
        Commands::Auto {
            project,
            output,
            opts,
            slicer,
            load,
            settings,
            slicer_path,
            force_slicer_version,
            slicer_timeout,
            keep_slices,
            verbose,
        } => run_auto(
            project,
            output,
            &opts,
            slicer,
            &load,
            &settings,
            slicer_path.as_deref(),
            force_slicer_version,
            slicer_timeout,
            keep_slices.as_deref(),
            verbose,
            out,
            err,
        ),
        Commands::Preview {
            file,
            output,
            plate,
        } => run_preview(file, output, plate, out),
        Commands::Layers { file, all, plate } => run_layers(file, all, plate, out),
        Commands::Check { file, json, plate } => run_check_cmd(file, json, plate, out),
    };

    match result {
        Ok(code) => code,
        Err(e) => {
            let _ = writeln!(err, "vaseweld: {e}");
            EXIT_USAGE
        }
    }
}
