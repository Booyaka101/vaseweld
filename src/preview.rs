//! Turn a G-code file into a self-contained HTML page you can open and scrub through.

#[cfg(not(target_arch = "wasm32"))]
use std::fs;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

#[cfg(not(target_arch = "wasm32"))]
use crate::error::{Error, Result};
#[cfg(not(target_arch = "wasm32"))]
use crate::files::atomic_write_text;
#[cfg(not(target_arch = "wasm32"))]
use crate::parser::parse_file;
use crate::parser::{bead_width, config_float, round_to, walk_each, Cursor, GcodeFile, StepKind};

static BANNER_CUTS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"layer (\d+)\)").expect("valid"));
static BANNER_SLAB: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r";\s+layers (\d+)-(\d+) from (.*?) \((\w+)\)$").expect("valid"));
static TEMPLATE_TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"__(TITLE|LEGEND|DATA|NORMAL|VASE)__").expect("valid"));

pub const NORMAL: &str = "#0369a1";
pub const VASE: &str = "#d94e2a";
const WIDTH_STEP: f64 = 0.05;
const TEMPLATE: &str = include_str!("preview_template.html");

#[derive(Debug, Clone, Serialize)]
pub struct Section {
    pub role: String,
    pub source: String,
    pub first: usize,
    pub last: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolPath {
    pub w: f64,
    pub p: Vec<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PreviewLayer {
    pub z: f64,
    pub paths: Vec<ToolPath>,
}

#[derive(Debug, Clone)]
pub struct Preview {
    pub name: String,
    pub layers: Vec<PreviewLayer>,
    pub sections: Vec<Section>,
    pub cuts: Vec<usize>,
    pub bounds: (f64, f64, f64, f64),
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

pub fn read_banner(gcode: &GcodeFile) -> (Vec<Section>, Vec<usize>) {
    let mut sections = Vec::new();
    let mut cuts = Vec::new();
    for line in gcode.header() {
        if line.starts_with("; vaseweld ") && line.contains("welded at") {
            cuts = BANNER_CUTS
                .captures_iter(line)
                .filter_map(|c| c[1].parse::<usize>().ok())
                .collect();
        }
        if let Some(caps) = BANNER_SLAB.captures(line) {
            if let (Ok(first), Ok(last)) = (caps[1].parse::<usize>(), caps[2].parse::<usize>()) {
                sections.push(Section {
                    role: caps[4].to_string(),
                    source: caps[3].to_string(),
                    first,
                    last,
                });
            }
        }
    }
    let layer_count = gcode.layers.len();
    let mut total = 0usize;
    for s in &sections {
        if s.first < 1 || s.first > s.last || s.last > layer_count {
            return (Vec::new(), Vec::new());
        }
        let Some(span) = s.last.checked_sub(s.first).and_then(|d| d.checked_add(1)) else {
            return (Vec::new(), Vec::new());
        };
        let Some(next) = total.checked_add(span) else {
            return (Vec::new(), Vec::new());
        };
        total = next;
    }
    if total != layer_count {
        return (Vec::new(), Vec::new());
    }
    (sections, cuts)
}

pub fn layer_paths(
    lines: &[String],
    cursor: &mut Cursor,
    layer_height: f64,
    filament: f64,
) -> Vec<ToolPath> {
    let area_of_filament = std::f64::consts::PI * (filament / 2.0).powi(2);
    let mut paths: Vec<ToolPath> = Vec::new();
    let mut points: Vec<f64> = Vec::new();
    let mut bucket: Option<f64> = None;
    let mut previous = (cursor.x, cursor.y);

    let flush = |paths: &mut Vec<ToolPath>, points: &mut Vec<f64>, bucket: &mut Option<f64>| {
        if points.len() >= 4 {
            if let Some(b) = *bucket {
                paths.push(ToolPath {
                    w: round_to(b, 3),
                    p: std::mem::take(points),
                });
            }
        }
        points.clear();
        *bucket = None;
    };

    walk_each(lines, cursor, |step, cur| {
        if step.kind != StepKind::Move {
            return true;
        }
        let here = (cur.x, cur.y);
        let printing = step.delta.is_some_and(|d| d > 0.0)
            && step.dist > 0.0
            && previous.0.is_some()
            && previous.1.is_some();
        if !printing {
            flush(&mut paths, &mut points, &mut bucket);
            previous = here;
            return true;
        }
        let (px, py) = (previous.0.unwrap(), previous.1.unwrap());
        let (hx, hy) = (here.0.unwrap_or(px), here.1.unwrap_or(py));
        let width = bead_width(
            step.delta.unwrap() * area_of_filament / step.dist,
            layer_height,
        );
        let rounded = (width / WIDTH_STEP).round_ties_even() * WIDTH_STEP;
        let rpx = round_to(px, 2);
        let rpy = round_to(py, 2);
        let need_break = match bucket {
            None => true,
            Some(b) => {
                (rounded - b).abs() > 1e-9
                    || points[points.len() - 2] != rpx
                    || points[points.len() - 1] != rpy
            }
        };
        if need_break {
            flush(&mut paths, &mut points, &mut bucket);
            bucket = Some(rounded);
            points.push(rpx);
            points.push(rpy);
        }
        points.push(round_to(hx, 2));
        points.push(round_to(hy, 2));
        previous = here;
        true
    });
    flush(&mut paths, &mut points, &mut bucket);
    paths
}

pub fn build(gcode: &GcodeFile) -> Preview {
    let layer_height = config_float(&gcode.config, "layer_height", 0.2);
    let filament = config_float(&gcode.config, "filament_diameter", 1.75);
    let (sections, cuts) = read_banner(gcode);
    let mut preview = Preview {
        name: gcode.file_name(),
        layers: Vec::with_capacity(gcode.layers.len()),
        sections,
        cuts,
        bounds: (0.0, 0.0, 0.0, 0.0),
    };

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut any_point = false;

    let mut cursor = gcode.cursor();
    walk_each(
        &gcode.lines[..gcode.layers[0].start],
        &mut cursor,
        |_, _| true,
    );
    for layer in &gcode.layers {
        let paths = layer_paths(
            gcode.layer_lines(layer),
            &mut cursor,
            layer_height,
            filament,
        );
        for path in &paths {
            let mut i = 0;
            while i + 1 < path.p.len() {
                let x = path.p[i];
                let y = path.p[i + 1];
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
                any_point = true;
                i += 2;
            }
        }
        preview.layers.push(PreviewLayer {
            z: round_to(layer.z, 3),
            paths,
        });
    }
    if any_point {
        preview.bounds = (min_x, min_y, max_x, max_y);
    }
    preview
}

#[derive(Debug, Clone, Serialize)]
pub struct PreviewData<'a> {
    pub name: &'a str,
    pub bounds: [f64; 4],
    pub cuts: &'a [usize],
    pub roles: Vec<String>,
    pub sections: &'a [Section],
    pub layers: &'a [PreviewLayer],
}

pub fn to_data(preview: &Preview) -> PreviewData<'_> {
    let mut roles = vec!["normal".to_string(); preview.layers.len()];
    for section in &preview.sections {
        let start = section.first.saturating_sub(1);
        let end = section.last.min(roles.len());
        if start < end {
            for slot in &mut roles[start..end] {
                *slot = section.role.clone();
            }
        }
    }
    PreviewData {
        name: &preview.name,
        bounds: [
            round_to(preview.bounds.0, 2),
            round_to(preview.bounds.1, 2),
            round_to(preview.bounds.2, 2),
            round_to(preview.bounds.3, 2),
        ],
        cuts: &preview.cuts,
        roles,
        sections: &preview.sections,
        layers: &preview.layers,
    }
}

pub fn render(preview: &Preview) -> String {
    let data = to_data(preview);
    let legend = preview
        .sections
        .iter()
        .map(|s| {
            let (role_class, color) = if s.role == "vase" {
                ("vase", VASE)
            } else {
                ("normal", NORMAL)
            };
            format!(
                r#"<span class="key"><i class="sw-{role_class}" style="background:{color}"></i><span class="mono">L{}-{}</span> {} ({})</span>"#,
                s.first,
                s.last,
                escape_html(&s.source),
                escape_html(&s.role)
            )
        })
        .collect::<Vec<_>>()
        .join("");
    let title = escape_html(&preview.name);
    let data_json = serde_json::to_string(&data)
        .expect("serializable preview")
        .replace('<', r"\u003c");

    TEMPLATE_TOKEN
        .replace_all(TEMPLATE, |caps: &regex::Captures<'_>| match &caps[1] {
            "TITLE" => title.as_str(),
            "LEGEND" => legend.as_str(),
            "DATA" => data_json.as_str(),
            "NORMAL" => NORMAL,
            "VASE" => VASE,
            _ => "",
        })
        .into_owned()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn write(path: &Path, gcode_path: &Path, plate: Option<u32>) -> Result<PathBuf> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| Error::Gcode(format!("{}: cannot write ({e})", path.display())))?;
        }
    }
    let gcode = parse_file(gcode_path, plate)?;
    let html = render(&build(&gcode));
    atomic_write_text(path, &html)?;
    Ok(path.to_path_buf())
}
