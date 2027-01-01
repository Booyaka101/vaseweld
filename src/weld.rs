//! Splice two sliced files at a layer boundary and ramp the flow across the seam.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

use crate::error::{Error, Result};
use crate::parser::{
    format_e, format_g, parse_e_mode, parse_move, round_to, set_e, set_z, state_at, walk_each,
    Cursor, GcodeFile, Layer, StepKind,
};
use crate::VERSION;

pub const DEFAULT_STARTING_FLOW_RATIO: f64 = 0.8;
pub const DEFAULT_FINISHING_FLOW_RATIO: f64 = 0.25;
const MAX_PRESSURE_ADVANCE_S: f64 = 2.0;
const DEFAULT_FEED_MM_MIN: f64 = 1200.0;

static M73: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*M73\b").expect("valid"));
static M73_P: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bP(\d+)").expect("valid"));
static M73_R: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bR(\d+)").expect("valid"));
static STATS_INFO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*SET_PRINT_STATS_INFO\b").expect("valid"));
static TOTAL_LAYER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(TOTAL_LAYER\s*=\s*)(\d+)").expect("valid"));
static CURRENT_LAYER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(CURRENT_LAYER\s*=\s*)(\d+)").expect("valid"));
static TOTAL_LAYER_COMMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(\s*;\s*total layers? (?:count|number)\s*[:=]\s*)(\d+)").expect("valid")
});
static TIME_COMMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*;\s*estimated .*printing time").expect("valid"));
static FILAMENT_COMMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^\s*;\s*(filament used \[(?:mm|cm3|g)\]|total filament used \[g\]|total filament cost|total filament used for wipe tower \[g\])\s*=",
    )
    .expect("valid")
});
static BAMBU_TOTAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(\s*;\s*total filament (?:length \[mm\]|volume \[cm\^3\]|weight \[g\])\s*:\s*).*$",
    )
    .expect("valid")
});
static BAMBU_TIME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*;\s*model printing time\s*:").expect("valid"));
static DURATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:(\d+)d\s*)?(?:(\d+)h\s*)?(?:(\d+)m\s*)?(?:(\d+)s)?\s*$").expect("valid")
});
static REL_E_CFG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*;\s*use_relative_e_distances\s*=").expect("valid"));

#[derive(Debug, Clone)]
pub struct Cut {
    pub requested: f64,
    pub z: f64,
    pub layer: usize,
}

#[derive(Debug, Clone)]
pub struct Slab {
    pub role: &'static str,
    pub layers: (usize, usize),
    pub z: (f64, f64),
}

#[derive(Debug, Clone)]
pub struct WeldResult {
    pub lines: Vec<String>,
    pub newline: &'static str,
    pub cuts: Vec<Cut>,
    pub slabs: Vec<Slab>,
    pub e_mode_note: String,
    pub ramps: Vec<String>,
    pub stats_note: String,
    pub stats_removed: Vec<String>,
    pub warnings: Vec<String>,
    pub filament_mm: Option<f64>,
    pub filament_g: Option<f64>,
}

impl WeldResult {
    pub fn summary(&self) -> Vec<String> {
        let mut out = Vec::new();
        for cut in &self.cuts {
            if (cut.requested - cut.z).abs() > 1e-9 {
                out.push(format!(
                    "requested Z={:.3} is between layers, snapping down",
                    cut.requested
                ));
            }
        }
        let label = if self.cuts.len() == 1 { "cut" } else { "cuts" };
        let joined = self
            .cuts
            .iter()
            .map(|c| format!("Z={:.3} (layer {})", c.z, c.layer))
            .collect::<Vec<_>>()
            .join(", ");
        out.push(format!("{label} snapped to {joined}"));
        for slab in &self.slabs {
            out.push(format!(
                "{}: layers {}-{} (Z {:.3}-{:.3})",
                slab.role, slab.layers.0, slab.layers.1, slab.z.0, slab.z.1
            ));
        }
        out.push(format!("E mode: {}", self.e_mode_note));
        for ramp in &self.ramps {
            out.push(format!("transition ramp: {ramp}"));
        }
        out
    }
}

fn smoothstep(u: f64) -> f64 {
    let c = u.clamp(0.0, 1.0);
    c * c * (3.0 - 2.0 * c)
}

fn ramp_factors(
    lines: &[String],
    cursor: &Cursor,
    ramp_in: bool,
    flow: f64,
) -> HashMap<usize, f64> {
    let mut probe = cursor.clone();
    let mut lengths = Vec::new();
    walk_each(lines, &mut probe, |s, _| {
        if s.kind == StepKind::Move && s.delta.is_some_and(|d| d > 0.0) && s.dist > 0.0 {
            lengths.push((s.index, s.dist));
        }
        true
    });
    let total: f64 = lengths.iter().map(|&(_, l)| l).sum();
    if total <= 0.0 {
        return HashMap::new();
    }
    let mut factors = HashMap::with_capacity(lengths.len());
    let mut travelled = 0.0;
    for (idx, len) in lengths {
        travelled += len;
        let fraction = travelled / total;
        let factor = if ramp_in {
            flow + fraction * (1.0 - flow)
        } else {
            flow + (1.0 - fraction) * (1.0 - flow)
        };
        factors.insert(idx, factor);
    }
    factors
}

#[allow(clippy::too_many_arguments)]
fn transition_adjustments(
    lines: &[String],
    cursor: &Cursor,
    ramp_in: bool,
    flow: f64,
    z_base: f64,
    z_top: f64,
    scarf_length: f64,
    pressure_advance: f64,
) -> (HashMap<usize, f64>, HashMap<usize, f64>) {
    let mut probe = cursor.clone();
    let mut z_cur = z_base;
    // (line_index, dist_mm, delta_e_mm, z_mm, feed_mm_min, has_z_word)
    let mut segments: Vec<(usize, f64, f64, f64, f64, bool)> = Vec::new();
    walk_each(lines, &mut probe, |step, cur| {
        if step.kind != StepKind::Move {
            return true;
        }
        let mv = parse_move(&step.line);
        let has_z = mv.as_ref().is_some_and(|m| m.z.is_some());
        if let Some(m) = &mv {
            if let Some(z) = m.z {
                z_cur = z;
            }
        }
        if step.delta.is_some_and(|d| d > 0.0) && step.dist > 0.0 {
            let feed = cur.f.filter(|&f| f > 0.0).unwrap_or(DEFAULT_FEED_MM_MIN);
            segments.push((
                step.index,
                step.dist,
                step.delta.unwrap(),
                z_cur,
                feed,
                has_z,
            ));
        }
        true
    });

    let total: f64 = segments.iter().map(|s| s.1).sum();
    if segments.is_empty() || total <= 0.0 {
        return (HashMap::new(), HashMap::new());
    }

    let window = if scarf_length > 0.0 {
        scarf_length.min(total)
    } else {
        0.0
    };
    let mut z_scarf_edge = if ramp_in {
        segments.last().unwrap().3
    } else {
        z_base
    };
    if window > 0.0 {
        let mut acc = 0.0;
        if ramp_in {
            for &(_, dist, _, z_val, _, _) in &segments {
                acc += dist;
                if acc >= window - 1e-9 {
                    z_scarf_edge = z_val;
                    break;
                }
            }
        } else {
            let scarf_start = total - window;
            for &(_, dist, _, z_val, _, _) in &segments {
                if acc <= scarf_start + 1e-9 {
                    z_scarf_edge = z_val;
                }
                acc += dist;
            }
        }
    }

    let mut target_e = Vec::with_capacity(segments.len());
    let mut z_overrides = HashMap::new();
    let mut z_floor = z_base;
    let mut travelled = 0.0;
    for &(idx, dist, delta, z_val, _, has_z) in &segments {
        let s_mid = travelled + dist / 2.0;
        travelled += dist;
        let fraction = travelled / total;
        let lin_factor = if ramp_in {
            flow + fraction * (1.0 - flow)
        } else {
            flow + (1.0 - fraction) * (1.0 - flow)
        };
        let mut factor = lin_factor;
        let mut z_new = z_val;
        if window > 0.0 {
            if ramp_in && s_mid < window {
                factor = lin_factor * smoothstep(s_mid / window);
                if z_scarf_edge > z_base + 1e-6 {
                    z_new = z_base
                        + (z_scarf_edge - z_base) * smoothstep(travelled.min(window) / window);
                }
            } else if !ramp_in && s_mid > total - window {
                factor = lin_factor * smoothstep((total - s_mid) / window);
                if z_top > z_scarf_edge + 1e-6 {
                    z_new = z_top
                        - (z_top - z_scarf_edge)
                            * smoothstep((total - travelled).max(0.0) / window);
                }
            }
            if has_z {
                let z_clamped = round_to(z_new.clamp(z_floor, z_top), 3);
                z_floor = z_floor.max(z_clamped);
                if (z_clamped - z_val).abs() >= 5e-4 {
                    z_overrides.insert(idx, z_clamped);
                }
            }
        }
        target_e.push(delta * factor);
    }

    let mut e_overrides = HashMap::with_capacity(segments.len());
    if pressure_advance > 0.0 {
        let (_, first_dist, first_delta, _, first_feed, _) = segments[0];
        let mut prev_ve = if ramp_in {
            0.0
        } else {
            first_delta / (first_dist / (first_feed / 60.0))
        };
        for (&(idx, dist, _, _, feed, _), &desired) in segments.iter().zip(&target_e) {
            let dt = dist / (feed / 60.0);
            let ve = desired / dt;
            let compensated = (desired + pressure_advance * (ve - prev_ve)).max(0.0);
            e_overrides.insert(idx, round_to(compensated, 5));
            prev_ve = ve;
        }
    } else {
        for (&(idx, _, _, _, _, _), &desired) in segments.iter().zip(&target_e) {
            e_overrides.insert(idx, round_to(desired, 5));
        }
    }

    (e_overrides, z_overrides)
}

struct Sink {
    lines: Vec<String>,
    net_e: f64,
    saw_mode_command: bool,
    feed_rate: Option<f64>,
}

impl Sink {
    fn new() -> Self {
        Self {
            lines: Vec::new(),
            net_e: 0.0,
            saw_mode_command: false,
            feed_rate: None,
        }
    }

    fn append_generated(&mut self, lines: &[String], cursor: Option<&mut Cursor>) {
        let mut cur = cursor;
        for line in lines {
            self.lines.push(line.clone());
            let Some(mv) = parse_move(line) else {
                continue;
            };
            self.net_e += mv.e.unwrap_or(0.0);
            if let Some(f) = mv.f {
                self.feed_rate = Some(f);
            }
            if let Some(c) = cur.as_deref_mut() {
                if mv.x.is_some() {
                    c.x = mv.x;
                }
                if mv.y.is_some() {
                    c.y = mv.y;
                }
            }
        }
    }

    fn feed(
        &mut self,
        lines: &[String],
        cursor: &mut Cursor,
        factors: Option<&HashMap<usize, f64>>,
        e_overrides: Option<&HashMap<usize, f64>>,
        z_overrides: Option<&HashMap<usize, f64>>,
    ) {
        walk_each(lines, cursor, |step, cur| {
            if step.kind == StepKind::Move {
                if let Some(mv) = parse_move(&step.line) {
                    if let Some(f) = mv.f {
                        self.feed_rate = Some(f);
                    } else if let Some(cf) = cur.f {
                        if self.feed_rate != Some(cf) {
                            self.lines.push(format!(
                                "G1 F{} ; vaseweld: seam restore feed rate",
                                format_g(cf)
                            ));
                            self.feed_rate = Some(cf);
                        }
                    }
                }
            }
            if step.kind == StepKind::Mode {
                self.saw_mode_command = true;
                if parse_e_mode(&step.line) == Some(true) {
                    self.lines.push(step.line);
                } else {
                    self.lines
                        .push("M83 ; vaseweld: was M82, output is relative E".to_string());
                }
                return true;
            }
            if step.kind == StepKind::Move {
                if let Some(mut delta) = step.delta {
                    if let Some(&ov) = e_overrides.and_then(|m| m.get(&step.index)) {
                        delta = ov;
                    } else if let Some(&factor) = factors.and_then(|m| m.get(&step.index)) {
                        if delta > 0.0 {
                            delta = round_to(delta * factor, 5);
                        }
                    }
                    self.net_e += delta;
                    let mut out_line = set_e(&step.line, delta);
                    if let Some(&z) = z_overrides.and_then(|m| m.get(&step.index)) {
                        out_line = set_z(&out_line, z);
                    }
                    self.lines.push(out_line);
                    return true;
                }
            }
            let mut out_line = step.line;
            if let Some(&z) = z_overrides.and_then(|m| m.get(&step.index)) {
                out_line = set_z(&out_line, z);
            }
            self.lines.push(out_line);
            true
        });
    }
}

fn config_floats(config: &HashMap<String, String>, key: &str) -> Vec<f64> {
    let Some(raw) = config.get(key) else {
        return Vec::new();
    };
    raw.split(',')
        .filter_map(|piece| piece.trim().trim_end_matches('%').parse::<f64>().ok())
        .collect()
}

fn first_float(config: &HashMap<String, String>, keys: &[&str], default: f64) -> f64 {
    for &key in keys {
        let vals = config_floats(config, key);
        if let Some(&v) = vals.first() {
            return v;
        }
    }
    default
}

pub fn flow_ratio(config: &HashMap<String, String>, key: &str, fallback: f64) -> f64 {
    config_floats(config, key)
        .first()
        .copied()
        .unwrap_or(fallback)
}

#[derive(Default)]
struct Opening {
    printing_at: Option<usize>,
    retracts: bool,
    positions: bool,
}

fn analyze_opening(lines: &[String], cursor: &Cursor) -> Opening {
    let mut probe = cursor.clone();
    let mut opening = Opening::default();
    walk_each(lines, &mut probe, |step, _| {
        if step.kind != StepKind::Move {
            return true;
        }
        let mv = parse_move(&step.line);
        let moves_xy = mv.as_ref().is_some_and(|m| m.x.is_some() || m.y.is_some());
        if step.delta.is_some_and(|d| d > 0.0) && moves_xy {
            opening.printing_at = Some(step.index);
            return false;
        }
        if step.delta.is_some_and(|d| d < 0.0) {
            opening.retracts = true;
        } else if moves_xy {
            opening.positions = true;
        }
        true
    });
    opening
}

struct Seam {
    at_boundary: Vec<String>,
    before_printing: Vec<String>,
}

fn seam_lines(
    config: &HashMap<String, String>,
    seam: &Cursor,
    resume: &Cursor,
    opening: &Opening,
    retract: bool,
) -> Seam {
    let length = first_float(config, &["retract_length", "retraction_length"], 0.0);
    let raw_speed = first_float(config, &["retract_speed", "retraction_speed"], 35.0);
    let speed = if raw_speed == 0.0 { 35.0 } else { raw_speed };
    let raw_recover = first_float(
        config,
        &["deretract_speed", "retract_speed", "retraction_speed"],
        0.0,
    );
    let recover = if raw_recover == 0.0 {
        speed
    } else {
        raw_recover
    };

    let move_e = |amount: f64, label: &str| -> String {
        let rate = if amount > 0.0 { recover } else { speed };
        format!(
            "G1 E{} F{} ; vaseweld: seam {label}",
            format_e(amount),
            (rate * 60.0).round_ties_even() as i64
        )
    };

    let travels = opening.printing_at.is_some() && !opening.positions;
    if !travels || seam.x.is_none() || seam.y.is_none() {
        let difference = seam.retracted - resume.retracted;
        if difference.abs() < 1e-4 {
            return Seam {
                at_boundary: Vec::new(),
                before_printing: Vec::new(),
            };
        }
        let label = if difference > 0.0 { "prime" } else { "retract" };
        return Seam {
            at_boundary: vec![move_e(difference, label)],
            before_printing: Vec::new(),
        };
    }

    let mut lines = Vec::new();
    let top_up = if retract {
        (length - seam.retracted).max(0.0)
    } else {
        0.0
    };
    if top_up > 1e-4 {
        lines.push(move_e(-top_up, "retract"));
    }
    let raw_travel = first_float(config, &["travel_speed"], 130.0);
    let travel_speed = if raw_travel == 0.0 { 130.0 } else { raw_travel };
    lines.push(format!(
        "G1 X{} Y{} F{} ; vaseweld: seam travel to where the next slice expects the nozzle",
        format_g(seam.x.unwrap()),
        format_g(seam.y.unwrap()),
        (travel_speed * 60.0).round_ties_even() as i64
    ));
    let prime = seam.retracted + top_up - resume.retracted;
    if prime < -1e-4 {
        return Seam {
            at_boundary: vec![move_e(prime, "retract")],
            before_printing: lines,
        };
    }
    if prime > 1e-4 {
        lines.push(move_e(prime, "unretract"));
    }
    Seam {
        at_boundary: Vec::new(),
        before_printing: lines,
    }
}

pub fn range_error(top: &GcodeFile, cut_z: f64, name: Option<&str>) -> Option<String> {
    let lowest = top.layers[1].z;
    let highest = top.layers.last().unwrap().z;
    if lowest - 1e-9 <= cut_z && cut_z <= highest + 1e-9 {
        return None;
    }
    let owner = name
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| top.file_name());
    Some(format!(
        "cut Z={cut_z:.3} is outside the weldable range. Valid range is Z {lowest:.3} to {highest:.3} (layers 2 to {} of {owner}).",
        top.layers.len()
    ))
}

fn snap(top: &GcodeFile, cut_z: f64) -> Result<Layer> {
    if let Some(err) = range_error(top, cut_z, None) {
        return Err(Error::Weld(err));
    }
    top.layers
        .iter()
        .rfind(|l| l.z <= cut_z + 1e-9)
        .cloned()
        .ok_or_else(|| Error::Weld(format!("no layer at Z={cut_z:.3}")))
}

fn parse_duration(text: &str) -> Option<f64> {
    let caps = DURATION.captures(text)?;
    if caps.get(1).is_none()
        && caps.get(2).is_none()
        && caps.get(3).is_none()
        && caps.get(4).is_none()
    {
        return None;
    }
    let num = |i: usize| -> f64 {
        caps.get(i)
            .and_then(|m| m.as_str().parse::<f64>().ok())
            .unwrap_or(0.0)
    };
    Some(num(1) * 86400.0 + num(2) * 3600.0 + num(3) * 60.0 + num(4))
}

fn format_duration(seconds: f64) -> String {
    let total = seconds.round_ties_even() as i64;
    let (days, rem) = (total / 86400, total % 86400);
    let (hours, rem) = (rem / 3600, rem % 3600);
    let (minutes, secs) = (rem / 60, rem % 60);
    let mut parts = Vec::new();
    if days != 0 {
        parts.push(format!("{days}d"));
    }
    if days != 0 || hours != 0 {
        parts.push(format!("{hours}h"));
    }
    if days != 0 || hours != 0 || minutes != 0 {
        parts.push(format!("{minutes}m"));
    }
    parts.push(format!("{secs}s"));
    parts.join(" ")
}

fn time_comment_seconds(lines: &[String], needle: &str) -> Option<f64> {
    for line in lines {
        if line.to_lowercase().contains(needle) {
            if let Some((_, rhs)) = line.split_once('=') {
                return parse_duration(rhs);
            }
        }
    }
    None
}

fn m73_remaining(lines: &[String]) -> Option<f64> {
    for line in lines {
        if M73.is_match(line) {
            if let Some(caps) = M73_R.captures(line) {
                return caps[1].parse::<f64>().ok();
            }
        }
    }
    None
}

struct Progress {
    spans: Vec<(f64, f64)>,
    fractions: Vec<f64>,
}

impl Progress {
    fn durations(&self) -> Vec<f64> {
        self.spans.iter().map(|&(s, e)| (s - e).max(0.0)).collect()
    }

    fn welded_total(&self) -> f64 {
        self.durations().into_iter().sum()
    }

    fn rewrite(&self, line: &str, region: usize) -> String {
        let Some(caps) = M73_R.captures(line) else {
            return line.to_string();
        };
        let r_val: f64 = caps[1].parse().unwrap_or(0.0);
        let total = self.welded_total();
        let durs = self.durations();
        let before: f64 = durs[..region].iter().sum();
        let elapsed = (before + (self.spans[region].0 - r_val).max(0.0)).min(total);
        let percent = if total <= 0.0 {
            0
        } else {
            100.min((100.0 * elapsed / total).round_ties_even() as i64)
        };
        let rem_str = format!("R{}", (total - elapsed).round_ties_even() as i64);
        let p_str = format!("P{percent}");
        let step1 = M73_R.replace(line, rem_str.as_str());
        M73_P.replace(&step1, p_str.as_str()).into_owned()
    }
}

fn build_progress(regions: &[Region<'_>]) -> Option<Progress> {
    let mut spans = Vec::with_capacity(regions.len());
    let mut fractions = Vec::with_capacity(regions.len());
    for (pos, region) in regions.iter().enumerate() {
        let src = region.source;
        let file_total = m73_remaining(&src.lines)?;
        if file_total <= 0.0 {
            return None;
        }
        let start = if pos == 0 {
            file_total
        } else {
            m73_remaining(&src.lines[region.layers[0].start..])?
        };
        let end = m73_remaining(&src.lines[region.layers.last().unwrap().end..])?;
        spans.push((start, end));
        fractions.push((start - end).max(0.0) / file_total);
    }
    Some(Progress { spans, fractions })
}

struct Material {
    mm: f64,
    cm3: f64,
    g: f64,
    cost: f64,
}

impl Material {
    fn get(&self, key: &str) -> Option<f64> {
        match key {
            "filament used [mm]" => Some(self.mm),
            "filament used [cm3]" => Some(self.cm3),
            "filament used [g]" | "total filament used [g]" => Some(self.g),
            "total filament cost" => Some(self.cost),
            _ => None,
        }
    }
}

fn material_totals(net_e_mm: f64, config: &HashMap<String, String>) -> Material {
    let raw_dia = first_float(config, &["filament_diameter"], 1.75);
    let diameter = if raw_dia == 0.0 { 1.75 } else { raw_dia };
    let cm3 = net_e_mm * std::f64::consts::PI * (diameter / 2.0).powi(2) / 1000.0;
    let g = cm3 * first_float(config, &["filament_density"], 0.0);
    let cost = g / 1000.0 * first_float(config, &["filament_cost"], 0.0);
    Material {
        mm: net_e_mm,
        cm3,
        g,
        cost,
    }
}

fn renumber_layers(
    body: &mut [String],
    footer: &mut [String],
    spans: &[(usize, usize)],
    total_layers: usize,
) {
    let body_len = body.len();
    for (offset, chunk) in [(0usize, body), (body_len, footer)] {
        for (i, line) in chunk.iter_mut().enumerate() {
            if STATS_INFO.is_match(line) {
                let mut updated = TOTAL_LAYER
                    .replace_all(line, |caps: &regex::Captures<'_>| {
                        format!("{}{total_layers}", &caps[1])
                    })
                    .into_owned();
                if CURRENT_LAYER.is_match(&updated) {
                    let target = i + offset;
                    let pos = spans.partition_point(|&(start, _)| start <= target);
                    let number = if pos > 0 { spans[pos - 1].1 } else { 1 };
                    updated = CURRENT_LAYER
                        .replace_all(&updated, |caps: &regex::Captures<'_>| {
                            format!("{}{number}", &caps[1])
                        })
                        .into_owned();
                }
                *line = updated;
            } else if TOTAL_LAYER_COMMENT.is_match(line) {
                *line = TOTAL_LAYER_COMMENT
                    .replace_all(line, |caps: &regex::Captures<'_>| {
                        format!("{}{total_layers}", &caps[1])
                    })
                    .into_owned();
            }
        }
    }
}

fn welded_seconds(regions: &[Region<'_>], progress: Option<&Progress>) -> Option<f64> {
    let progress = progress?;
    let mut total = 0.0;
    for (region, &fraction) in regions.iter().zip(&progress.fractions) {
        let Some(secs) = time_comment_seconds(&region.source.lines, "estimated printing time")
        else {
            return Some(progress.welded_total() * 60.0);
        };
        total += secs * fraction;
    }
    Some(total)
}

fn bambu_total(line: &str, material: &Material) -> String {
    let label = line.split(':').next().unwrap_or(line);
    let lower = label.to_lowercase();
    if lower.contains("length") {
        format!("{label}: {:.2}", material.mm)
    } else if lower.contains("volume") {
        format!("{label}: {:.2}", material.cm3 * 1000.0)
    } else {
        format!("{label}: {:.2}", material.g)
    }
}

fn rewrite_stats(
    lines: &mut Vec<String>,
    seconds: Option<f64>,
    first_layer_seconds: Option<f64>,
    material: &Material,
) {
    let mut out = Vec::with_capacity(lines.len());
    for line in lines.drain(..) {
        if BAMBU_TOTAL.is_match(&line) {
            out.push(bambu_total(&line, material));
            continue;
        }
        if BAMBU_TIME.is_match(&line) {
            if let Some(s) = seconds {
                let dur = format_duration(s);
                out.push(format!(
                    "; model printing time: {dur}; total estimated time: {dur}"
                ));
            }
            continue;
        }
        if FILAMENT_COMMENT.is_match(&line) {
            let key = line
                .split('=')
                .next()
                .unwrap_or("")
                .trim_matches(|c: char| c.is_whitespace() || c == ';')
                .to_lowercase();
            if let Some(val) = material.get(&key) {
                out.push(format!("; {key} = {val:.2}"));
            } else {
                out.push(line);
            }
            continue;
        }
        if TIME_COMMENT.is_match(&line) {
            let value = if line.to_lowercase().contains("first layer") {
                first_layer_seconds
            } else {
                seconds
            };
            if let Some(v) = value {
                let label = line.split('=').next().unwrap_or("").trim_end();
                out.push(format!("{label} = {}", format_duration(v)));
            }
            continue;
        }
        if REL_E_CFG.is_match(&line) {
            out.push("; use_relative_e_distances = 1".to_string());
            continue;
        }
        out.push(line);
    }
    *lines = out;
}

struct Region<'a> {
    source: &'a GcodeFile,
    role: &'static str,
    layers: Vec<Layer>,
    ramp_in: bool,
    ramp_out: bool,
}

struct Plan<'a> {
    regions: Vec<Region<'a>>,
    cuts: Vec<Cut>,
    start_flow: f64,
    finish_flow: f64,
    pressure_advance: f64,
    scarf_length: f64,
    warnings: Vec<String>,
}

impl<'a> Plan<'a> {
    fn total_layers(&self) -> usize {
        self.regions.iter().map(|r| r.layers.len()).sum()
    }
}

struct Spliced {
    body: Vec<String>,
    footer: Vec<String>,
    spans: Vec<(usize, usize)>,
    region_starts: Vec<usize>,
    net_e: f64,
}

fn provenance(plan: &Plan<'_>) -> Vec<String> {
    let where_str = plan
        .cuts
        .iter()
        .map(|c| format!("Z={:.3} (layer {})", c.z, c.layer))
        .collect::<Vec<_>>()
        .join(", ");
    let mut banner = vec![format!("; vaseweld {VERSION}: welded at {where_str}")];
    for r in &plan.regions {
        banner.push(format!(
            ";   layers {}-{} from {} ({})",
            r.layers.first().unwrap().index,
            r.layers.last().unwrap().index,
            r.source.file_name(),
            r.role
        ));
    }
    banner.push(";   extrusion is relative (M83) across the whole file".to_string());
    banner
}

fn e_mode_note(bottom: &GcodeFile, top: &GcodeFile) -> String {
    if bottom.relative_e && top.relative_e {
        return "relative (unchanged)".into();
    }
    if !bottom.relative_e && !top.relative_e {
        return "absolute -> relative (converted)".into();
    }
    format!(
        "mixed ({}={}, {}={}) -> relative (converted)",
        bottom.file_name(),
        if bottom.relative_e {
            "relative"
        } else {
            "absolute"
        },
        top.file_name(),
        if top.relative_e {
            "relative"
        } else {
            "absolute"
        }
    )
}

fn seam_step_warning(top: &GcodeFile, cut_layer: &Layer, bottom_last: &Layer) -> Vec<String> {
    let step = cut_layer.z - bottom_last.z;
    let expected = if cut_layer.index >= 2 {
        cut_layer.z - top.layers[cut_layer.index - 2].z
    } else {
        first_float(&top.config, &["layer_height"], 0.0)
    };
    if expected <= 0.0 || (step - expected).abs() <= 0.02 {
        return Vec::new();
    }
    vec![format!(
        "the seam leaves a {step:.3} mm step but {} slices {expected:.3} mm layers, so layer {} will lay {:.0}% of the material that gap can take",
        top.file_name(),
        cut_layer.index,
        (expected / step) * 100.0
    )]
}

#[allow(clippy::too_many_arguments)]
fn build_plan<'a>(
    normal: &'a GcodeFile,
    vase: &'a GcodeFile,
    cut_zs: &[f64],
    first_role: &'static str,
    start_flow: Option<f64>,
    finish_flow: Option<f64>,
    pressure_advance: f64,
    scarf_length: f64,
) -> Result<Plan<'a>> {
    let source_for = |role: &'static str| if role == "normal" { normal } else { vase };
    let mut roles = vec![first_role];
    for _ in cut_zs {
        roles.push(if *roles.last().unwrap() == "normal" {
            "vase"
        } else {
            "normal"
        });
    }

    let mut sorted_cuts = cut_zs.to_vec();
    sorted_cuts.sort_by(|a, b| a.total_cmp(b));
    let mut cuts = Vec::with_capacity(sorted_cuts.len());
    for (req, &role) in sorted_cuts.into_iter().zip(&roles[1..]) {
        let layer = snap(source_for(role), req)?;
        cuts.push(Cut {
            requested: req,
            z: layer.z,
            layer: layer.index,
        });
    }
    for pair in cuts.windows(2) {
        if pair[1].z <= pair[0].z + 1e-9 {
            return Err(Error::Weld(format!(
                "cuts at Z={:.3} and Z={:.3} land on the same layer; every weld needs at least one layer of its own.",
                pair[0].z, pair[1].z
            )));
        }
    }

    let mut regions: Vec<Region<'a>> = Vec::with_capacity(roles.len());
    let mut warnings = Vec::new();
    for (pos, &role) in roles.iter().enumerate() {
        let source = source_for(role);
        let low = (pos > 0).then(|| cuts[pos - 1].z);
        let high = (pos < cuts.len()).then(|| cuts[pos].z);
        let layers: Vec<Layer> = source
            .layers
            .iter()
            .filter(|l| {
                low.is_none_or(|lo| l.z >= lo - 1e-9) && high.is_none_or(|hi| l.z < hi - 1e-9)
            })
            .cloned()
            .collect();
        if layers.is_empty() {
            let span = match high {
                Some(hi) => format!("Z {:.3} to {hi:.3}", low.unwrap_or(0.0)),
                None => "the top".to_string(),
            };
            return Err(Error::Weld(format!(
                "{} has no layer for {span}; that leaves an empty section.",
                source.file_name()
            )));
        }
        let ramp_in = role == "vase" && pos > 0;
        let mut ramp_out = role == "vase" && pos < roles.len() - 1;
        if pos > 0 {
            warnings.extend(seam_step_warning(
                source,
                &layers[0],
                regions[pos - 1].layers.last().unwrap(),
            ));
        }
        if layers.len() == 1 && ramp_in && ramp_out {
            ramp_out = false;
            warnings.push(format!(
                "the vase section at Z={:.3} is a single layer, so it ramps flow up but not back down; move the cuts further apart",
                layers[0].z
            ));
        }
        regions.push(Region {
            source,
            role,
            layers,
            ramp_in,
            ramp_out,
        });
    }

    let vase_cfg = regions
        .iter()
        .find(|r| r.role == "vase")
        .map(|r| &r.source.config);
    let sf = start_flow.unwrap_or_else(|| {
        vase_cfg
            .map(|c| flow_ratio(c, "spiral_starting_flow_ratio", DEFAULT_STARTING_FLOW_RATIO))
            .unwrap_or(DEFAULT_STARTING_FLOW_RATIO)
    });
    let ff = finish_flow.unwrap_or_else(|| {
        vase_cfg
            .map(|c| {
                flow_ratio(
                    c,
                    "spiral_finishing_flow_ratio",
                    DEFAULT_FINISHING_FLOW_RATIO,
                )
            })
            .unwrap_or(DEFAULT_FINISHING_FLOW_RATIO)
    });

    for (key, val) in [
        ("spiral_starting_flow_ratio", sf),
        ("spiral_finishing_flow_ratio", ff),
    ] {
        if !(0.0..=1.0).contains(&val) {
            return Err(Error::Weld(format!(
                "{key} must be between 0 and 1, got {val}"
            )));
        }
    }
    if !(pressure_advance.is_finite() && (0.0..=MAX_PRESSURE_ADVANCE_S).contains(&pressure_advance))
    {
        return Err(Error::Weld(format!(
            "pressure_advance must be between 0 and {} s, got {pressure_advance}",
            format_g(MAX_PRESSURE_ADVANCE_S)
        )));
    }
    if !(scarf_length.is_finite() && scarf_length >= 0.0) {
        return Err(Error::Weld(format!(
            "scarf_length must be a non-negative number of mm, got {scarf_length}"
        )));
    }

    Ok(Plan {
        regions,
        cuts,
        start_flow: sf,
        finish_flow: ff,
        pressure_advance,
        scarf_length,
        warnings,
    })
}

fn splice(plan: &Plan<'_>, seam_retract: bool) -> Spliced {
    let first = &plan.regions[0];
    let mut sink = Sink::new();
    let mut spans = Vec::new();
    let mut region_starts = Vec::new();
    let mut cursor = Cursor::new(first.source.relative_e);
    sink.feed(first.source.header(), &mut cursor, None, None, None);
    if !sink.saw_mode_command {
        sink.lines
            .push("M83 ; vaseweld: output uses relative E".to_string());
        sink.lines.push("G92 E0".to_string());
    }

    for (pos, region) in plan.regions.iter().enumerate() {
        let mut opening = None;
        let mut bridge = None;
        if pos > 0 {
            let prev = &plan.regions[pos - 1];
            sink.lines.push(format!(
                "; vaseweld: weld boundary at Z={:.3}, {} below / {} above",
                region.layers[0].z, prev.role, region.role
            ));
            sink.lines.push("G92 E0".to_string());
            let mut seam = cursor.clone();
            cursor = state_at(region.source, region.layers[0].start);
            let resume = cursor.clone();
            seam.x = cursor.x;
            seam.y = cursor.y;
            let op = analyze_opening(region.source.layer_lines(&region.layers[0]), &cursor);
            let br = seam_lines(&region.source.config, &seam, &resume, &op, seam_retract);
            sink.append_generated(&br.at_boundary, Some(&mut cursor));
            opening = Some(op);
            bridge = Some(br);
        }

        region_starts.push(sink.lines.len());
        let last = region.layers.len() - 1;
        let advanced = plan.scarf_length > 0.0 || plan.pressure_advance > 0.0;
        for (offset, layer) in region.layers.iter().enumerate() {
            let mut lines = region.source.layer_lines(layer);
            spans.push((sink.lines.len(), spans.len() + 1));
            if offset == 0 {
                if let (Some(br), Some(op)) = (&bridge, &opening) {
                    if !br.before_printing.is_empty() {
                        let split = op.printing_at.unwrap_or(0);
                        sink.feed(&lines[..split], &mut cursor, None, None, None);
                        sink.append_generated(&br.before_printing, Some(&mut cursor));
                        lines = &lines[split..];
                    }
                }
            }
            let mut factors = None;
            let mut e_ov = None;
            let mut z_ov = None;
            if region.ramp_in && offset == 0 {
                if advanced {
                    let z_base = plan.regions[pos - 1].layers.last().unwrap().z;
                    let (eo, zo) = transition_adjustments(
                        lines,
                        &cursor,
                        true,
                        plan.start_flow,
                        z_base,
                        layer.z,
                        plan.scarf_length,
                        plan.pressure_advance,
                    );
                    e_ov = Some(eo);
                    z_ov = Some(zo);
                } else {
                    factors = Some(ramp_factors(lines, &cursor, true, plan.start_flow));
                }
            } else if region.ramp_out && offset == last {
                if advanced {
                    let z_base = if offset > 0 {
                        region.layers[offset - 1].z
                    } else if pos > 0 {
                        plan.regions[pos - 1].layers.last().unwrap().z
                    } else {
                        let fallback_h = first_float(&region.source.config, &["layer_height"], 0.2);
                        (layer.z - fallback_h).max(0.0)
                    };
                    let (eo, zo) = transition_adjustments(
                        lines,
                        &cursor,
                        false,
                        plan.finish_flow,
                        z_base,
                        layer.z,
                        plan.scarf_length,
                        plan.pressure_advance,
                    );
                    e_ov = Some(eo);
                    z_ov = Some(zo);
                } else {
                    factors = Some(ramp_factors(lines, &cursor, false, plan.finish_flow));
                }
            }
            sink.feed(
                lines,
                &mut cursor,
                factors.as_ref(),
                e_ov.as_ref(),
                z_ov.as_ref(),
            );
        }
    }

    let tail = plan.regions.last().unwrap().source;
    let mut footer_sink = Sink::new();
    footer_sink.feed_rate = sink.feed_rate;
    footer_sink.feed(tail.footer(), &mut cursor, None, None, None);
    Spliced {
        body: sink.lines,
        footer: footer_sink.lines,
        spans,
        region_starts,
        net_e: sink.net_e + footer_sink.net_e,
    }
}

fn finalise(
    plan: &Plan<'_>,
    spliced: &mut Spliced,
) -> (String, Vec<String>, Option<f64>, Option<f64>) {
    let first = plan.regions.first().unwrap().source;
    let last = plan.regions.last().unwrap().source;
    let mut removed = Vec::new();
    let progress = build_progress(&plan.regions);
    renumber_layers(
        &mut spliced.body,
        &mut spliced.footer,
        &spliced.spans,
        plan.total_layers(),
    );

    let note = match &progress {
        None => {
            let before = spliced.body.len() + spliced.footer.len();
            spliced.body.retain(|l| !M73.is_match(l));
            spliced.footer.retain(|l| !M73.is_match(l));
            if before > spliced.body.len() + spliced.footer.len() {
                removed.push("M73 progress reporting".to_string());
            }
            "M73 progress stripped"
        }
        Some(prog) => {
            let starts = &spliced.region_starts;
            for (i, line) in spliced.body.iter_mut().enumerate() {
                if M73.is_match(line) {
                    let pos = starts.partition_point(|&s| s <= i);
                    let reg = pos.saturating_sub(1);
                    *line = prog.rewrite(line, reg);
                }
            }
            let last_reg = starts.len() - 1;
            for line in &mut spliced.footer {
                if M73.is_match(line) {
                    *line = prog.rewrite(line, last_reg);
                }
            }
            "M73 progress remapped"
        }
    };

    let seconds = welded_seconds(&plan.regions, progress.as_ref());
    let material = material_totals(spliced.net_e, &last.config);
    let filament_mm = Some(material.mm);
    let filament_g =
        (first_float(&last.config, &["filament_density"], 0.0) > 0.0).then_some(material.g);
    let first_layer_seconds =
        time_comment_seconds(&first.lines, "estimated first layer printing time");
    let had_bambu_time = spliced
        .body
        .iter()
        .chain(&spliced.footer)
        .any(|l| BAMBU_TIME.is_match(l));
    rewrite_stats(&mut spliced.body, seconds, first_layer_seconds, &material);
    rewrite_stats(&mut spliced.footer, seconds, first_layer_seconds, &material);

    match seconds {
        None => {
            if time_comment_seconds(&last.lines, "estimated printing time").is_some()
                || had_bambu_time
            {
                removed.push("the printing time estimate".to_string());
            }
            (
                format!("{note}, time estimate stripped"),
                removed,
                filament_mm,
                filament_g,
            )
        }
        Some(s) => (
            format!("{note}, time estimate {}", format_duration(s)),
            removed,
            filament_mm,
            filament_g,
        ),
    }
}

fn ramp_notes(plan: &Plan<'_>) -> Vec<String> {
    let mut extras = Vec::new();
    if plan.scarf_length > 0.0 {
        extras.push(format!("scarf {} mm", format_g(plan.scarf_length)));
    }
    if plan.pressure_advance > 0.0 {
        extras.push(format!("PA {}s", format_g(plan.pressure_advance)));
    }
    let suffix = if extras.is_empty() {
        String::new()
    } else {
        format!(" ({})", extras.join(", "))
    };
    let mut notes = Vec::new();
    for r in &plan.regions {
        if r.ramp_in {
            notes.push(format!(
                "{:.2} -> 1.00 over layer {}{suffix}",
                plan.start_flow, r.layers[0].index
            ));
        }
        if r.ramp_out {
            notes.push(format!(
                "1.00 -> {:.2} over layer {}{suffix}",
                plan.finish_flow,
                r.layers.last().unwrap().index
            ));
        }
    }
    notes
}

#[allow(clippy::too_many_arguments)]
pub fn weld(
    normal: &GcodeFile,
    vase: &GcodeFile,
    cut_zs: &[f64],
    first_role: &'static str,
    start_flow: Option<f64>,
    finish_flow: Option<f64>,
    seam_retract: bool,
    pressure_advance: f64,
    scarf_length: f64,
) -> Result<WeldResult> {
    if first_role != "normal" && first_role != "vase" {
        return Err(Error::Weld(format!(
            "first_role must be 'normal' or 'vase', got '{first_role}'"
        )));
    }
    if cut_zs.is_empty() {
        return Err(Error::Weld("no cut height given".into()));
    }

    let plan = build_plan(
        normal,
        vase,
        cut_zs,
        first_role,
        start_flow,
        finish_flow,
        pressure_advance,
        scarf_length,
    )?;
    let mut spliced = splice(&plan, seam_retract);
    let (stats_note, stats_removed, filament_mm, filament_g) = finalise(&plan, &mut spliced);

    let mut lines = Vec::with_capacity(spliced.body.len() + spliced.footer.len() + 8);
    if !spliced.body.is_empty() {
        lines.push(spliced.body[0].clone());
        lines.extend(provenance(&plan));
        lines.extend(spliced.body.into_iter().skip(1));
    } else {
        lines.extend(provenance(&plan));
    }
    lines.extend(spliced.footer);

    let slabs = plan
        .regions
        .iter()
        .map(|r| Slab {
            role: r.role,
            layers: (
                r.layers.first().unwrap().index,
                r.layers.last().unwrap().index,
            ),
            z: (r.layers.first().unwrap().z, r.layers.last().unwrap().z),
        })
        .collect();

    Ok(WeldResult {
        lines,
        newline: plan.regions[0].source.newline,
        cuts: plan.cuts.clone(),
        slabs,
        e_mode_note: e_mode_note(normal, vase),
        ramps: ramp_notes(&plan),
        stats_note,
        stats_removed,
        warnings: plan.warnings,
        filament_mm,
        filament_g,
    })
}
