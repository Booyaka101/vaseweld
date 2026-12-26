//! Refuse to weld two files that were not sliced from the same plate.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::LazyLock;

use regex::Regex;

use crate::error::{Error, Result};
use crate::parser::{
    config_float, find_objects_info, format_g, parse_move, state_at, strip_comment, walk_each,
    GcodeFile, Layer,
};

// Quoted verbatim from PrusaSlicer's own validator (Print::validate).
pub const SINGLE_MATERIAL_MSG: &str =
    "The Spiral Vase option can only be used when printing single material objects.";
pub const SINGLE_OBJECT_MSG: &str =
    "Only a single object may be printed at a time in Spiral Vase mode. Either remove all but the last object, or enable sequential mode by \"complete_objects\".";

pub const COMPARED_FIELDS: &[&str] = &[
    "layer_height",
    "first_layer_height",
    "nozzle_diameter",
    "filament_diameter",
    "bed_shape",
    "printer_model",
];
const NON_LAYER_HEIGHT_FIELDS: &[&str] = &[
    "first_layer_height",
    "nozzle_diameter",
    "filament_diameter",
    "bed_shape",
    "printer_model",
];

static TOOL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*T(\d+)\s*$").expect("valid"));
static SKIRT_TYPE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*;\s*TYPE:\s*(.*?)\s*$").expect("valid"));
static POLYGON: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?s)"polygon"\s*:\s*\[(.*?)\]\]"#).expect("valid"));
static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"-?\d*\.?\d+").expect("valid"));

const PLACEMENT_TOLERANCE_MM: f64 = 0.05;
const Z_TOLERANCE_MM: f64 = 0.005;

#[derive(Debug, Clone, Copy)]
pub struct Footprint {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl Footprint {
    pub fn differs_from(&self, other: &Footprint, tolerance: f64) -> bool {
        (self.min_x - other.min_x).abs() > tolerance
            || (self.min_y - other.min_y).abs() > tolerance
            || (self.max_x - other.max_x).abs() > tolerance
            || (self.max_y - other.max_y).abs() > tolerance
    }
}

impl fmt::Display for Footprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "X {:.3}-{:.3}, Y {:.3}-{:.3}",
            self.min_x, self.max_x, self.min_y, self.max_y
        )
    }
}

pub fn normalise(field: &str, value: &str) -> String {
    let trimmed = value.trim();
    if field == "bed_shape" {
        return trimmed
            .split(',')
            .map(|point| {
                point
                    .trim()
                    .split('x')
                    .map(|c| {
                        c.parse::<f64>()
                            .map(format_g)
                            .unwrap_or_else(|_| c.to_string())
                    })
                    .collect::<Vec<_>>()
                    .join("x")
            })
            .collect::<Vec<_>>()
            .join(",");
    }
    trimmed
        .split(',')
        .map(|piece| {
            let p = piece.trim();
            p.parse::<f64>()
                .map(format_g)
                .unwrap_or_else(|_| p.to_string())
        })
        .collect::<Vec<_>>()
        .join(",")
}

pub fn tools_used(gcode: &GcodeFile) -> BTreeSet<u32> {
    let mut tools = BTreeSet::new();
    for line in gcode.body() {
        let (code, _) = strip_comment(line);
        if let Some(caps) = TOOL.captures(code) {
            if let Ok(t) = caps[1].parse::<u32>() {
                tools.insert(t);
            }
        }
    }
    if tools.is_empty() {
        tools.insert(0);
    }
    tools
}

pub fn first_layer_footprint(gcode: &GcodeFile) -> Option<Footprint> {
    let layer = &gcode.layers[0];
    let mut cursor = state_at(gcode, layer.start);
    let mut section = String::new();
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    walk_each(gcode.layer_lines(layer), &mut cursor, |step, cur| {
        if let Some(caps) = SKIRT_TYPE.captures(&step.line) {
            section = caps[1].to_lowercase();
        }
        let Some(mv) = parse_move(&step.line) else {
            return true;
        };
        if step.delta.is_none_or(|d| d <= 0.0) {
            return true;
        }
        if mv.x.is_none() && mv.y.is_none() {
            return true;
        }
        if section.contains("skirt") || section.contains("brim") {
            return true;
        }
        if let (Some(x), Some(y)) = (cur.x, cur.y) {
            xs.push(x);
            ys.push(y);
        }
        true
    });
    if xs.is_empty() {
        return None;
    }
    let min_x = xs.iter().copied().fold(f64::INFINITY, f64::min);
    let max_x = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let min_y = ys.iter().copied().fold(f64::INFINITY, f64::min);
    let max_y = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    Some(Footprint {
        min_x,
        min_y,
        max_x,
        max_y,
    })
}

pub fn object_polygons(gcode: &GcodeFile) -> Option<Vec<String>> {
    let info = find_objects_info(&gcode.lines, &gcode.config)?;
    let mut polygons: Vec<String> = POLYGON
        .captures_iter(&info)
        .map(|caps| {
            NUMBER
                .find_iter(&caps[1])
                .filter_map(|m| m.as_str().parse::<f64>().ok())
                .map(|p| format!("{p:.2}"))
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect();
    if polygons.is_empty() {
        return None;
    }
    polygons.sort();
    Some(polygons)
}

fn snap_layer(gcode: &GcodeFile, cut_z: f64) -> Option<&Layer> {
    if !cut_z.is_finite() || gcode.layers.len() < 2 {
        return None;
    }
    let lowest = gcode.layers[1].z;
    let highest = gcode.layers.last()?.z;
    if !(lowest - 1e-9 <= cut_z && cut_z <= highest + 1e-9) {
        return None;
    }
    gcode.layers.iter().rfind(|l| l.z <= cut_z + 1e-9)
}

pub fn local_layer_height(gcode: &GcodeFile, cut_z: f64) -> Option<f64> {
    if let Some(layer) = snap_layer(gcode, cut_z) {
        if layer.index >= 2 {
            return Some(layer.z - gcode.layers[layer.index - 2].z);
        }
    }
    let configured = config_float(&gcode.config, "layer_height", 0.0);
    (configured > 0.0).then_some(configured)
}

pub fn transition_band(gcode: &GcodeFile, cut_z: f64, half_width: f64) -> Vec<f64> {
    let low = cut_z - half_width - Z_TOLERANCE_MM;
    let high = cut_z + half_width + Z_TOLERANCE_MM;
    gcode
        .layers
        .iter()
        .filter(|l| l.z >= low && l.z <= high)
        .map(|l| l.z)
        .collect()
}

fn format_zs(zs: &[f64]) -> String {
    let body = zs
        .iter()
        .map(|z| format!("{z:.3}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!("[{body}]")
}

fn py_repr_str(s: &str) -> String {
    if s.contains('\'') && !s.contains('"') {
        format!("\"{s}\"")
    } else {
        format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
    }
}

pub fn check_transition_band_compatible(
    a: &GcodeFile,
    b: &GcodeFile,
    cut_zs: &[f64],
) -> Result<()> {
    let cfg_a = a.config.get("layer_height");
    let cfg_b = b.config.get("layer_height");
    let cfg_detail = match (cfg_a, cfg_b) {
        (Some(la), Some(lb)) if normalise("layer_height", la) != normalise("layer_height", lb) => {
            format!(
                " (configured layer_height: {} = {}, {} = {})",
                a.file_name(),
                py_repr_str(la),
                b.file_name(),
                py_repr_str(lb)
            )
        }
        _ => String::new(),
    };

    for &cut_z in cut_zs {
        let (snap_a, snap_b) = (snap_layer(a, cut_z), snap_layer(b, cut_z));
        let (la, lb) = match (snap_a, snap_b) {
            (None, None) => continue,
            (Some(sa), None) => {
                return Err(Error::Compat(format!(
                    "transition-band 'layer_height' / Z-ladder mismatch at Z={cut_z:.3}: {} snaps to Z={:.3} while {} has no layer at Z={cut_z:.3} (range Z {:.3} to {:.3}){cfg_detail}. Both files must span the weld transition band.",
                    a.file_name(),
                    sa.z,
                    b.file_name(),
                    b.layers[0].z,
                    b.layers.last().unwrap().z
                )));
            }
            (None, Some(sb)) => {
                return Err(Error::Compat(format!(
                    "transition-band 'layer_height' / Z-ladder mismatch at Z={cut_z:.3}: {} snaps to Z={:.3} while {} has no layer at Z={cut_z:.3} (range Z {:.3} to {:.3}){cfg_detail}. Both files must span the weld transition band.",
                    b.file_name(),
                    sb.z,
                    a.file_name(),
                    a.layers[0].z,
                    a.layers.last().unwrap().z
                )));
            }
            (Some(sa), Some(sb)) => (sa, sb),
        };
        if (la.z - lb.z).abs() > Z_TOLERANCE_MM {
            return Err(Error::Compat(format!(
                "transition-band 'layer_height' / Z-ladder mismatch at Z={cut_z:.3}: {} snaps to Z={:.3} while {} snaps to Z={:.3}{cfg_detail}. Layer heights must match inside the weld transition band.",
                a.file_name(),
                la.z,
                b.file_name(),
                lb.z
            )));
        }

        let h_a = la.z - a.layers[la.index - 2].z;
        let h_b = lb.z - b.layers[lb.index - 2].z;
        let half_width = h_a.max(h_b);
        let center = la.z;
        let band_a = transition_band(a, center, half_width);
        let band_b = transition_band(b, center, half_width);
        let differs = band_a.len() != band_b.len()
            || band_a
                .iter()
                .zip(&band_b)
                .any(|(za, zb)| (za - zb).abs() > Z_TOLERANCE_MM);
        if differs {
            return Err(Error::Compat(format!(
                "transition-band 'layer_height' / Z-ladder mismatch around Z={center:.3} (band [{:.3}, {:.3}]): {} has {}, {} has {}{cfg_detail}. Layer heights must match inside the weld transition band.",
                center - half_width,
                center + half_width,
                a.file_name(),
                format_zs(&band_a),
                b.file_name(),
                format_zs(&band_b)
            )));
        }
    }
    Ok(())
}

pub fn check_compatible(a: &GcodeFile, b: &GcodeFile, cut_zs: Option<&[f64]>) -> Result<()> {
    for gcode in [a, b] {
        let tools = tools_used(gcode);
        if tools.len() > 1 {
            let list = tools
                .iter()
                .map(|t| format!("T{t}"))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(Error::Compat(format!(
                "{} uses {} extruders (tools {list}). {SINGLE_MATERIAL_MSG}",
                gcode.file_name(),
                tools.len()
            )));
        }
        if let Some(count) = gcode.object_instances {
            if count > 1 {
                return Err(Error::Compat(format!(
                    "{} contains {count} object instances. {SINGLE_OBJECT_MSG}",
                    gcode.file_name()
                )));
            }
        }
    }

    let use_band = cut_zs.is_some_and(|zs| !zs.is_empty());
    if let Some(zs) = cut_zs {
        if !zs.is_empty() {
            check_transition_band_compatible(a, b, zs)?;
        }
    }

    let fields = if use_band {
        NON_LAYER_HEIGHT_FIELDS
    } else {
        COMPARED_FIELDS
    };
    for &key in fields {
        match (a.config.get(key), b.config.get(key)) {
            (None, None) => continue,
            (Some(_), None) => {
                return Err(Error::Compat(format!(
                    "config mismatch on '{key}': {} sets it, {} does not. Re-slice both files from the same project.",
                    a.file_name(),
                    b.file_name()
                )));
            }
            (None, Some(_)) => {
                return Err(Error::Compat(format!(
                    "config mismatch on '{key}': {} sets it, {} does not. Re-slice both files from the same project.",
                    b.file_name(),
                    a.file_name()
                )));
            }
            (Some(left), Some(right)) => {
                if normalise(key, left) != normalise(key, right) {
                    return Err(Error::Compat(format!(
                        "config mismatch on '{key}': {} = {}, {} = {}. Both files must come from the same plate and printer profile.",
                        a.file_name(),
                        py_repr_str(left),
                        b.file_name(),
                        py_repr_str(right)
                    )));
                }
            }
        }
    }

    if let (Some(ca), Some(cb)) = (a.object_instances, b.object_instances) {
        if ca != cb {
            return Err(Error::Compat(format!(
                "config mismatch on 'object instance count': {} has {ca}, {} has {cb}.",
                a.file_name(),
                b.file_name()
            )));
        }
    }

    if let (Some(pa), Some(pb)) = (object_polygons(a), object_polygons(b)) {
        if pa != pb {
            return Err(Error::Compat(format!(
                "config mismatch on 'object placement': the object outlines in {} and {} differ. Do not move or rescale the object between the two slices.",
                a.file_name(),
                b.file_name()
            )));
        }
    }

    if let (Some(fa), Some(fb)) = (first_layer_footprint(a), first_layer_footprint(b)) {
        if fa.differs_from(&fb, PLACEMENT_TOLERANCE_MM) {
            return Err(Error::Compat(format!(
                "config mismatch on 'object placement': first layer covers {fa} in {} but {fb} in {}. Do not move or rescale the object between the two slices.",
                a.file_name(),
                b.file_name()
            )));
        }
    }
    Ok(())
}
