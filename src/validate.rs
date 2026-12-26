//! Sanity-check a G-code file, welded or not, before it goes near a printer.

use std::fmt;
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use std::path::PathBuf;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

#[cfg(not(target_arch = "wasm32"))]
use crate::error::Result;
#[cfg(not(target_arch = "wasm32"))]
use crate::parser::parse_file;
use crate::parser::{parse_move, strip_comment, walk_each, Cursor, GcodeFile, StepKind};

static WAIT_TEMP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*M(109|190)(?:\s|[A-Za-z]|$)").expect("valid"));
static TEMP_S: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)[SR]\s*([-+]?\d*\.?\d+)").expect("valid"));

const E_RATIO_LIMIT: f64 = 25.0;
const MIN_RATIO_SAMPLES: usize = 20;
const MIN_TRAVEL_MM: f64 = 0.05;
const MAX_RETRACT_MM: f64 = 20.0;
const RETRACT_PEAK_LIMIT: f64 = 1.5;
const RETRACT_TROUGH_LIMIT: f64 = -0.5;

#[derive(Debug, Clone, Serialize)]
pub struct Problem {
    pub line: usize,
    pub check: &'static str,
    pub message: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "  line {}: {}", self.line, self.message)
    }
}

#[derive(Debug, Clone)]
pub struct Report {
    pub path: PathBuf,
    pub relative_e: bool,
    pub temperature_timelines: usize,
    pub retract_length: f64,
    pub peak_retracted: f64,
    pub problems: Vec<Problem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct JsonReport<'a> {
    pub path: String,
    pub relative_e: bool,
    pub temperature_timelines: usize,
    pub retract_length: f64,
    pub peak_retracted: f64,
    pub problems: &'a [Problem],
    pub ok: bool,
}

impl Report {
    pub fn ok(&self) -> bool {
        self.problems.is_empty()
    }

    pub fn summary(&self) -> String {
        let mode = if self.relative_e {
            "relative"
        } else {
            "absolute"
        };
        let plural = if self.temperature_timelines == 1 {
            ""
        } else {
            "s"
        };
        if self.ok() {
            format!(
                "OK: Z monotonic, E coherent ({mode}), retractions balanced, {} temperature timeline{plural}",
                self.temperature_timelines
            )
        } else {
            let count = self.problems.len();
            let name = self
                .path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.path.display().to_string());
            format!(
                "FAIL: {count} problem{} in {name}",
                if count == 1 { "" } else { "s" }
            )
        }
    }

    pub fn as_json(&self) -> JsonReport<'_> {
        JsonReport {
            path: self.path.display().to_string(),
            relative_e: self.relative_e,
            temperature_timelines: self.temperature_timelines,
            retract_length: self.retract_length,
            peak_retracted: self.peak_retracted,
            problems: &self.problems,
            ok: self.ok(),
        }
    }

    pub fn to_json_string(&self) -> String {
        serde_json::to_string(&self.as_json()).expect("serializable report")
    }
}

fn body_cursor(gcode: &GcodeFile) -> Cursor {
    let mut cursor = gcode.cursor();
    walk_each(gcode.header(), &mut cursor, |_, cur| {
        cur.retracted = cur.retracted.max(0.0);
        true
    });
    cursor
}

fn check_z(gcode: &GcodeFile, report: &mut Report) {
    let mut highest: Option<f64> = None;
    let mut z: Option<f64> = None;
    let mut cursor = gcode.cursor();
    walk_each(gcode.header(), &mut cursor, |step, _| {
        if let Some(mv) = parse_move(&step.line) {
            if mv.z.is_some() {
                z = mv.z;
            }
        }
        true
    });
    walk_each(gcode.body(), &mut cursor, |step, _| {
        let Some(mv) = parse_move(&step.line) else {
            return true;
        };
        if mv.z.is_some() {
            z = mv.z;
        }
        let Some(cur_z) = z else {
            return true;
        };
        if step.delta.is_none_or(|d| d <= 0.0) || step.dist == 0.0 {
            return true;
        }
        if let Some(h) = highest {
            if cur_z < h - 1e-6 {
                report.problems.push(Problem {
                    line: gcode.header_end + step.index + 1,
                    check: "z",
                    message: format!("Z goes backwards while extruding ({h:.3} -> {cur_z:.3})"),
                });
                return false;
            }
            highest = Some(h.max(cur_z));
        } else {
            highest = Some(cur_z);
        }
        true
    });
}

fn check_extrusion(gcode: &GcodeFile, report: &mut Report) {
    let mut cursor = body_cursor(gcode);
    let mut ratios: Vec<(usize, f64, f64)> = Vec::new();
    walk_each(gcode.body(), &mut cursor, |step, cur| {
        let number = gcode.header_end + step.index + 1;
        if step.kind == StepKind::Mode {
            if cur.relative_e != gcode.relative_e {
                let mode = if cur.relative_e {
                    "relative"
                } else {
                    "absolute"
                };
                report.problems.push(Problem {
                    line: number,
                    check: "e",
                    message: format!("extruder mode switches to {mode} in the middle of the print"),
                });
            }
            return true;
        }
        let Some(delta) = step.delta else {
            return true;
        };
        if step.dist > MIN_TRAVEL_MM {
            if delta > 0.0 {
                ratios.push((number, delta / step.dist, delta));
            }
            return true;
        }
        if step.dist != 0.0 {
            return true;
        }
        if delta.abs() > MAX_RETRACT_MM {
            report.problems.push(Problem {
                line: number,
                check: "e",
                message: format!(
                    "E jumps by {delta:.3} mm with no XY movement; that is not a retraction"
                ),
            });
        }
        true
    });
    check_extrusion_rate(&ratios, report);
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(|a, b| a.total_cmp(b));
    let n = values.len();
    if n % 2 == 1 {
        values[n / 2]
    } else {
        (values[n / 2 - 1] + values[n / 2]) / 2.0
    }
}

fn check_extrusion_rate(ratios: &[(usize, f64, f64)], report: &mut Report) {
    if ratios.len() < MIN_RATIO_SAMPLES {
        return;
    }
    let mut vals: Vec<f64> = ratios.iter().map(|&(_, r, _)| r).collect();
    let med = median(&mut vals);
    let limit = med * E_RATIO_LIMIT;
    for &(number, ratio, delta) in ratios {
        if ratio > limit {
            report.problems.push(Problem {
                line: number,
                check: "e",
                message: format!(
                    "extrudes {delta:.5} mm over {:.3} mm of travel ({ratio:.3} mm/mm against a file median of {med:.3}); an absolute E value in a relative file looks like this",
                    delta / ratio
                ),
            });
            return;
        }
    }
}

fn retract_length(gcode: &GcodeFile, largest: f64) -> f64 {
    for key in ["retract_length", "retraction_length"] {
        if let Some(raw) = gcode.config.get(key) {
            for piece in raw.split(',') {
                if let Ok(value) = piece.trim().parse::<f64>() {
                    if value > 0.0 {
                        return value;
                    }
                }
            }
        }
    }
    largest
}

fn check_retractions(gcode: &GcodeFile, report: &mut Report) {
    let mut cursor = body_cursor(gcode);
    let (mut peak, mut trough) = (0.0f64, 0.0f64);
    let (mut peak_at, mut trough_at) = (gcode.header_end, gcode.header_end);
    let mut largest = 0.0f64;

    walk_each(gcode.body(), &mut cursor, |step, cur| {
        if step.kind != StepKind::Move {
            return true;
        }
        let Some(delta) = step.delta else {
            return true;
        };
        if delta == 0.0 {
            return true;
        }
        if delta < 0.0 {
            largest = largest.max(-delta);
        } else if step.dist != 0.0 {
            return true;
        }
        if cur.retracted > peak {
            peak = cur.retracted;
            peak_at = gcode.header_end + step.index + 1;
        }
        if cur.retracted < trough {
            trough = cur.retracted;
            trough_at = gcode.header_end + step.index + 1;
        }
        true
    });

    let length = retract_length(gcode, largest);
    report.retract_length = length;
    report.peak_retracted = peak;
    if length <= 0.0 {
        return;
    }
    if peak > length * RETRACT_PEAK_LIMIT {
        report.problems.push(Problem {
            line: peak_at,
            check: "retract",
            message: format!(
                "retractions do not balance: {peak:.3} mm pulled back at once against a retraction length of {length:.3} mm, so an unretract is missing"
            ),
        });
    }
    if trough < length * RETRACT_TROUGH_LIMIT {
        report.problems.push(Problem {
            line: trough_at,
            check: "retract",
            message: format!(
                "retractions do not balance: {:.3} mm primed past the retracted state, so there is an unretract with no retract",
                -trough
            ),
        });
    }
}

fn check_temperature(gcode: &GcodeFile, report: &mut Report) {
    let body = gcode.body();
    let mut first = None;
    let mut last = None;
    for (offset, line) in body.iter().enumerate() {
        if let Some(mv) = parse_move(line) {
            if mv.e.is_some_and(|e| e != 0.0) && (mv.x.is_some() || mv.y.is_some()) {
                if first.is_none() {
                    first = Some(offset);
                }
                last = Some(offset);
            }
        }
    }
    let (Some(start), Some(end)) = (first, last) else {
        return;
    };
    for (offset, line) in body.iter().enumerate().take(end + 1).skip(start) {
        let (code, _) = strip_comment(line);
        if !WAIT_TEMP.is_match(code) {
            continue;
        }
        let Some(caps) = TEMP_S.captures(code) else {
            continue;
        };
        let Ok(temp) = caps[1].parse::<f64>() else {
            continue;
        };
        if temp <= 0.0 {
            continue;
        }
        report.temperature_timelines += 1;
        report.problems.push(Problem {
            line: gcode.header_end + offset + 1,
            check: "temperature",
            message: format!(
                "blocking temperature wait ({}) in the middle of the print; this is the start-up sequence of a second file",
                code.trim()
            ),
        });
    }
}

pub fn check_gcode(gcode: &GcodeFile) -> Report {
    let mut report = Report {
        path: gcode.path.clone(),
        relative_e: gcode.relative_e,
        temperature_timelines: 1,
        retract_length: 0.0,
        peak_retracted: 0.0,
        problems: Vec::new(),
    };
    check_z(gcode, &mut report);
    check_extrusion(gcode, &mut report);
    check_retractions(gcode, &mut report);
    check_temperature(gcode, &mut report);
    report.problems.sort_by_key(|p| p.line);
    report
}

#[cfg(not(target_arch = "wasm32"))]
pub fn check(path: &Path, plate: Option<u32>) -> Result<Report> {
    let gcode = parse_file(path, plate)?;
    Ok(check_gcode(&gcode))
}
