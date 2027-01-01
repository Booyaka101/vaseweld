//! Split a sliced G-code file into header, layers, footer, and config block.

use std::collections::{HashMap, HashSet};
#[cfg(not(target_arch = "wasm32"))]
use std::fs::{self, File};
#[cfg(not(target_arch = "wasm32"))]
use std::io::Read;
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use std::path::PathBuf;
use std::sync::LazyLock;

use regex::Regex;

use crate::bgcode::{
    decode_with_thumbnails as bgcode_decode_with_thumbnails, is_bgcode, split_lines_py,
    ThumbnailBlock,
};
use crate::error::{Error, Result};
#[cfg(not(target_arch = "wasm32"))]
use crate::threemf::extract_plate_gcode;
use crate::threemf::{extract_plate_gcode_from_bytes, is_zip_magic};

static LAYER_CHANGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*;\s*(LAYER_CHANGE|CHANGE_LAYER)\s*$").expect("valid"));
static Z_MARKER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*;\s*(?:Z|Z_HEIGHT)\s*:\s*(-?\d*\.?\d+)\s*$").expect("valid")
});
static CURA_LAYER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*;\s*LAYER:\s*-?\d+\s*$").expect("valid"));
static CONFIG_KV: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*;\s*([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*?)\s*$").expect("valid")
});
// E starts the next extrusion word in compact G-code, never a numeric exponent.
static WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([A-Za-z])\s*([-+]?\d*\.?\d+)").expect("valid"));
static PRINTING_OBJECT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i);\s*(?:start|stop)?\s*printing object.*?\bid:(\d+)\s+copy\s+(\d+)")
        .expect("valid")
});
static EXCLUDE_OBJECT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*EXCLUDE_OBJECT_DEFINE\s+NAME=(\S+)").expect("valid"));
static M486: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*M486\s+S\s*(-?\d+)").expect("valid"));
static E_MODE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*M8([23])\b").expect("valid"));
static G92_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*G92(?:\s|[A-Za-z]|$)").expect("valid"));

pub const CONFIG_DELIMITERS: &[(&str, &str)] = &[
    ("; prusaslicer_config = begin", "; prusaslicer_config = end"),
    ("; CONFIG_BLOCK_START", "; CONFIG_BLOCK_END"),
    ("; slic3r_config = begin", "; slic3r_config = end"),
    ("; SuperSlicer_config = begin", "; SuperSlicer_config = end"),
];

#[derive(Debug, Clone)]
pub struct Move {
    pub cmd: String,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub z: Option<f64>,
    pub e: Option<f64>,
    pub f: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct Cursor {
    pub relative_e: bool,
    pub e_pos: f64,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub retracted: f64,
    pub f: Option<f64>,
}

impl Cursor {
    pub fn new(relative_e: bool) -> Self {
        Self {
            relative_e,
            e_pos: 0.0,
            x: None,
            y: None,
            retracted: 0.0,
            f: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    Move,
    Mode,
    Other,
}

#[derive(Debug, Clone)]
pub struct Step {
    pub index: usize,
    pub line: String,
    pub kind: StepKind,
    pub delta: Option<f64>,
    pub dist: f64,
}

#[derive(Debug, Clone)]
pub struct Layer {
    pub index: usize, // 1-based
    pub z: f64,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone)]
pub struct GcodeFile {
    pub path: PathBuf,
    pub lines: Vec<String>,
    pub newline: &'static str,
    pub layers: Vec<Layer>,
    pub header_end: usize,
    pub footer_start: usize,
    pub config: HashMap<String, String>,
    pub config_span: Option<(usize, usize)>,
    pub layer_marker: &'static str,
    pub relative_e: bool,
    pub object_instances: Option<usize>,
    pub bgcode_thumbnails: Vec<ThumbnailBlock>,
}

impl GcodeFile {
    pub fn header(&self) -> &[String] {
        &self.lines[..self.header_end]
    }

    pub fn footer(&self) -> &[String] {
        &self.lines[self.footer_start..]
    }

    pub fn body(&self) -> &[String] {
        &self.lines[self.header_end..self.footer_start]
    }

    pub fn layer_lines(&self, layer: &Layer) -> &[String] {
        &self.lines[layer.start..layer.end]
    }

    pub fn cursor(&self) -> Cursor {
        Cursor::new(self.relative_e)
    }

    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string())
    }
}

pub fn round_to(value: f64, decimals: i32) -> f64 {
    // Format through decimal DTOA so halfway values (e.g. 88.975) match Python's round().
    let prec = decimals.max(0) as usize;
    let rounded = format!("{value:.prec$}").parse::<f64>().unwrap_or(value);
    if rounded == 0.0 {
        0.0
    } else {
        rounded
    }
}

/// Format a float matching Python's `f"{value:g}"` (6 significant digits).
pub fn format_g(value: f64) -> String {
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0".into()
        } else {
            "0".into()
        };
    }
    if !value.is_finite() {
        return format!("{value}");
    }
    let abs = value.abs();
    let exp = abs.log10().floor() as i32;
    let formatted = if !(-4..6).contains(&exp) {
        let sci = format!("{value:.5e}");
        if let Some((mant, exp_str)) = sci.split_once('e') {
            let mant_trimmed = mant.trim_end_matches('0').trim_end_matches('.');
            let exp_num: i32 = exp_str.parse().unwrap_or(0);
            format!("{mant_trimmed}e{exp_num:+03}")
        } else {
            sci
        }
    } else {
        let decimals = (5 - exp).max(0) as usize;
        let s = format!("{value:.decimals$}");
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s
        }
    };
    if formatted == "-0" {
        "0".into()
    } else {
        formatted
    }
}

pub fn strip_comment(line: &str) -> (&str, &str) {
    match line.find(';') {
        Some(idx) => (&line[..idx], &line[idx..]),
        None => (line, ""),
    }
}

pub fn parse_e_mode(line: &str) -> Option<bool> {
    let (code, _) = strip_comment(line);
    E_MODE.captures(code).map(|c| &c[1] == "3")
}

pub fn parse_move(line: &str) -> Option<Move> {
    let (code, _) = strip_comment(line);
    let stripped = code.trim_start();
    let first = stripped.as_bytes().first()?;
    if *first != b'G' && *first != b'g' {
        return None;
    }
    let mut words = WORD.captures_iter(stripped);
    let first_word = words.next()?;
    let letter = &first_word[1];
    if letter != "G" && letter != "g" {
        return None;
    }
    let g_val: f64 = first_word[2].parse().ok()?;
    if !g_val.is_finite() || g_val.fract() != 0.0 {
        return None;
    }
    let cmd = match g_val as i64 {
        0 => "G0",
        1 => "G1",
        2 => "G2",
        3 => "G3",
        _ => return None,
    };
    let mut mv = Move {
        cmd: cmd.to_string(),
        x: None,
        y: None,
        z: None,
        e: None,
        f: None,
    };
    for caps in words {
        let key = caps[1].to_ascii_uppercase();
        let Ok(val) = caps[2].parse::<f64>() else {
            continue;
        };
        match key.as_str() {
            "X" => mv.x = Some(val),
            "Y" => mv.y = Some(val),
            "Z" => mv.z = Some(val),
            "E" => mv.e = Some(val),
            "F" => mv.f = Some(val),
            _ => {}
        }
    }
    Some(mv)
}

pub fn parse_g92_e(line: &str) -> Option<f64> {
    let (code, _) = strip_comment(line);
    if !G92_RE.is_match(code) {
        return None;
    }
    for caps in WORD.captures_iter(code) {
        if caps[1].eq_ignore_ascii_case("E") {
            return caps[2].parse::<f64>().ok();
        }
    }
    None
}

pub fn format_e(value: f64) -> String {
    let s = format!("{value:.5}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-" || trimmed == "-0" {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn format_z(value: f64) -> String {
    let s = format!("{value:.3}");
    if s == "-0.000" {
        "0.000".to_string()
    } else {
        s
    }
}

fn set_word(line: &str, axis: char, formatted: &str, append_missing: bool) -> String {
    let (code, comment) = strip_comment(line);
    let mut replaced = false;
    let updated = WORD
        .replace_all(code, |caps: &regex::Captures<'_>| {
            let letter = &caps[1];
            if !replaced && letter.eq_ignore_ascii_case(&axis.to_string()) {
                replaced = true;
                format!("{letter}{formatted}")
            } else {
                caps[0].to_string()
            }
        })
        .into_owned();
    let final_code = if !replaced && append_missing {
        let stripped = updated.trim_end();
        let tail = &updated[stripped.len()..];
        format!("{stripped} {axis}{formatted}{tail}")
    } else {
        updated
    };
    format!("{final_code}{comment}")
}

pub fn set_e(line: &str, value: f64) -> String {
    set_word(line, 'E', &format_e(value), false)
}

pub fn set_z(line: &str, value: f64) -> String {
    set_word(line, 'Z', &format_z(value), true)
}

/// Walk lines in order, calling `f` with each decoded step and the live cursor at that line.
/// Returning `false` stops early (matching breaking out of a Python generator).
pub fn walk_each<F>(lines: &[String], cursor: &mut Cursor, mut f: F)
where
    F: FnMut(Step, &mut Cursor) -> bool,
{
    for (index, line) in lines.iter().enumerate() {
        if let Some(mode) = parse_e_mode(line) {
            cursor.relative_e = mode;
            if !f(
                Step {
                    index,
                    line: line.clone(),
                    kind: StepKind::Mode,
                    delta: None,
                    dist: 0.0,
                },
                cursor,
            ) {
                return;
            }
            continue;
        }
        if let Some(reset) = parse_g92_e(line) {
            cursor.e_pos = reset;
            if !f(
                Step {
                    index,
                    line: line.clone(),
                    kind: StepKind::Other,
                    delta: None,
                    dist: 0.0,
                },
                cursor,
            ) {
                return;
            }
            continue;
        }
        let Some(mv) = parse_move(line) else {
            if !f(
                Step {
                    index,
                    line: line.clone(),
                    kind: StepKind::Other,
                    delta: None,
                    dist: 0.0,
                },
                cursor,
            ) {
                return;
            }
            continue;
        };

        let mut dist = 0.0;
        if mv.x.is_some() || mv.y.is_some() {
            if let (Some(cx), Some(cy)) = (cursor.x, cursor.y) {
                let dx = mv.x.unwrap_or(cx) - cx;
                let dy = mv.y.unwrap_or(cy) - cy;
                dist = dx.hypot(dy);
            }
        }
        if let Some(x) = mv.x {
            cursor.x = Some(x);
        }
        if let Some(y) = mv.y {
            cursor.y = Some(y);
        }
        if let Some(feed) = mv.f {
            cursor.f = Some(feed);
        }

        let mut delta = None;
        if let Some(e) = mv.e {
            let d = if cursor.relative_e {
                cursor.e_pos += e;
                e
            } else {
                let d = round_to(e - cursor.e_pos, 5);
                cursor.e_pos = e;
                d
            };
            if d < 0.0 || dist == 0.0 {
                cursor.retracted -= d;
            }
            delta = Some(d);
        }
        if !f(
            Step {
                index,
                line: line.clone(),
                kind: StepKind::Move,
                delta,
                dist,
            },
            cursor,
        ) {
            return;
        }
    }
}

pub fn state_at(gcode: &GcodeFile, line_index: usize) -> Cursor {
    let mut cursor = Cursor::new(gcode.relative_e);
    let end = line_index.min(gcode.lines.len());
    walk_each(&gcode.lines[..end], &mut cursor, |_, _| true);
    cursor
}

pub fn config_float(config: &HashMap<String, String>, key: &str, fallback: f64) -> f64 {
    if let Some(raw) = config.get(key) {
        for piece in raw.split(',') {
            if let Ok(v) = piece.trim().parse::<f64>() {
                return v;
            }
        }
    }
    fallback
}

pub fn bead_width(area: f64, height: f64) -> f64 {
    if height <= 0.0 {
        return 0.0;
    }
    (area + height * height * (1.0 - std::f64::consts::PI / 4.0)) / height
}

fn text_to_lines(text: &str) -> (Vec<String>, &'static str) {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count();
    let newline = if crlf > lf / 2 { "\r\n" } else { "\n" };
    let lines = split_lines_py(text)
        .into_iter()
        .map(ToOwned::to_owned)
        .collect();
    (lines, newline)
}

fn decode_non_zip_bytes(
    label: &str,
    ext: &str,
    raw: &[u8],
) -> Result<(Vec<String>, &'static str, Vec<ThumbnailBlock>)> {
    if raw.iter().all(|b| b.is_ascii_whitespace()) {
        return Err(Error::Gcode(format!("{label}: file is empty")));
    }

    if is_bgcode(raw) {
        let (decoded, thumbnails) = bgcode_decode_with_thumbnails(raw)
            .map_err(|e| Error::Gcode(format!("{label}: {e}")))?;
        let lines = split_lines_py(&decoded)
            .into_iter()
            .map(ToOwned::to_owned)
            .collect();
        return Ok((lines, "\n", thumbnails));
    }
    if ext == "bgcode" {
        return Err(Error::Gcode(format!(
            "{label}: named .bgcode but does not start with the GCDE magic number. Re-export it from the slicer."
        )));
    }

    let text = String::from_utf8_lossy(raw);
    let (lines, newline) = text_to_lines(&text);
    Ok((lines, newline, Vec::new()))
}

#[cfg(not(target_arch = "wasm32"))]
fn read_input(
    path: &Path,
    plate: Option<u32>,
) -> Result<(Vec<String>, &'static str, Vec<ThumbnailBlock>)> {
    if path.is_dir() {
        return Err(Error::Gcode(format!(
            "{}: is a directory, not a G-code file",
            path.display()
        )));
    }
    let mut f = File::open(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => Error::Gcode(format!("{}: no such file", path.display())),
        std::io::ErrorKind::PermissionDenied => {
            Error::Gcode(format!("{}: permission denied", path.display()))
        }
        _ => Error::Gcode(format!("{}: cannot read ({e})", path.display())),
    })?;
    let mut head = [0u8; 4];
    let n = f
        .read(&mut head)
        .map_err(|e| Error::Gcode(format!("{}: cannot read ({e})", path.display())))?;
    drop(f);

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if is_zip_magic(&head[..n]) || ext == "3mf" {
        let text = extract_plate_gcode(path, plate).map_err(|e| Error::Gcode(e.to_string()))?;
        if text.trim().is_empty() {
            return Err(Error::Gcode(format!("{}: file is empty", path.display())));
        }
        let (lines, newline) = text_to_lines(&text);
        return Ok((lines, newline, Vec::new()));
    }

    let raw = fs::read(path)
        .map_err(|e| Error::Gcode(format!("{}: cannot read ({e})", path.display())))?;
    decode_non_zip_bytes(&path.display().to_string(), &ext, &raw)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn read_text(path: &Path, plate: Option<u32>) -> Result<(Vec<String>, &'static str)> {
    let (lines, newline, _) = read_input(path, plate)?;
    Ok((lines, newline))
}

pub fn parse_config(lines: &[String]) -> (HashMap<String, String>, Option<(usize, usize)>) {
    for &(begin_marker, end_marker) in CONFIG_DELIMITERS {
        let mut begin = None;
        let mut end = None;
        for (i, line) in lines.iter().enumerate().rev() {
            let trimmed = line.trim();
            if end.is_none() && trimmed == end_marker {
                end = Some(i);
            } else if end.is_some() && trimmed == begin_marker {
                begin = Some(i);
                break;
            }
        }
        if let (Some(b), Some(e)) = (begin, end) {
            let mut config = HashMap::new();
            for line in &lines[b + 1..e] {
                if let Some(caps) = CONFIG_KV.captures(line) {
                    config.insert(caps[1].to_string(), caps[2].to_string());
                }
            }
            return (config, Some((b, e)));
        }
    }
    (HashMap::new(), None)
}

fn detect_layer_starts(lines: &[String], start: usize, end: usize) -> (Vec<usize>, &'static str) {
    let mut starts: Vec<usize> = (start..end)
        .filter(|&i| LAYER_CHANGE.is_match(&lines[i]))
        .collect();
    if !starts.is_empty() {
        return (starts, "layer_change");
    }
    starts = (start..end)
        .filter(|&i| CURA_LAYER.is_match(&lines[i]))
        .collect();
    if !starts.is_empty() {
        return (starts, "cura");
    }

    let mut current_z: Option<f64> = None;
    for (i, line) in lines.iter().enumerate().take(end).skip(start) {
        let Some(mv) = parse_move(line) else {
            continue;
        };
        let Some(z) = mv.z else {
            continue;
        };
        if mv.x.is_some() || mv.y.is_some() || mv.e.is_some() {
            continue;
        }
        if current_z.is_none_or(|cz| z > cz + 1e-9) {
            starts.push(i);
            current_z = Some(z);
        }
    }
    (starts, "z_move")
}

fn layer_z(lines: &[String], start: usize, end: usize) -> Option<f64> {
    for line in &lines[start..end.min(start + 6)] {
        if let Some(caps) = Z_MARKER.captures(line) {
            return caps[1].parse::<f64>().ok();
        }
    }
    for line in &lines[start..end] {
        if let Some(mv) = parse_move(line) {
            if mv.z.is_some() {
                return mv.z;
            }
        }
    }
    None
}

fn find_footer_start(
    lines: &[String],
    last_layer_start: usize,
    config: &HashMap<String, String>,
) -> usize {
    let mut last_extruding = last_layer_start;
    let mut cursor = Cursor::new(detect_relative_e(lines, last_layer_start, config));
    walk_each(&lines[last_layer_start..], &mut cursor, |step, _| {
        if step.kind == StepKind::Move {
            if let Some(mv) = parse_move(&step.line) {
                let has_xy_or_arc =
                    mv.x.is_some() || mv.y.is_some() || matches!(mv.cmd.as_str(), "G2" | "G3");
                if step.delta.is_some_and(|d| d > 0.0) || (has_xy_or_arc && step.delta.is_some()) {
                    last_extruding = last_layer_start + step.index;
                }
            }
        }
        true
    });
    for (i, line) in lines.iter().enumerate().skip(last_extruding + 1) {
        if line.trim().eq_ignore_ascii_case(";type:custom") {
            return i;
        }
    }
    last_extruding + 1
}

fn detect_relative_e(
    lines: &[String],
    header_end: usize,
    config: &HashMap<String, String>,
) -> bool {
    for line in lines[..header_end].iter().rev() {
        if let Some(mode) = parse_e_mode(line) {
            return mode;
        }
    }
    matches!(
        config.get("use_relative_e_distances").map(|s| s.trim()),
        Some("1" | "true" | "True")
    )
}

pub fn find_objects_info(lines: &[String], config: &HashMap<String, String>) -> Option<String> {
    if let Some(info) = config.get("objects_info") {
        if !info.is_empty() {
            return Some(info.clone());
        }
    }
    for line in lines.iter().rev() {
        if let Some(caps) = CONFIG_KV.captures(line) {
            if &caps[1] == "objects_info" {
                return Some(caps[2].to_string());
            }
        }
    }
    None
}

fn count_object_instances(lines: &[String], config: &HashMap<String, String>) -> Option<usize> {
    if let Some(info) = find_objects_info(lines, config) {
        let count = info.matches("\"name\"").count();
        if count > 0 {
            return Some(count);
        }
    }
    let mut pairs = HashSet::new();
    let mut names = HashSet::new();
    let mut ids = HashSet::new();
    for line in lines {
        if let Some(caps) = PRINTING_OBJECT.captures(line) {
            pairs.insert((caps[1].to_string(), caps[2].to_string()));
            continue;
        }
        if let Some(caps) = EXCLUDE_OBJECT.captures(line.trim()) {
            names.insert(caps[1].to_string());
            continue;
        }
        if let Some(caps) = M486.captures(line) {
            if let Ok(n) = caps[1].parse::<i64>() {
                if n >= 0 {
                    ids.insert(n);
                }
            }
        }
    }
    if !pairs.is_empty() {
        return Some(pairs.len());
    }
    if !names.is_empty() {
        return Some(names.len());
    }
    if !ids.is_empty() {
        return Some(ids.len());
    }
    None
}

pub fn parse_lines(path: PathBuf, lines: Vec<String>, newline: &'static str) -> Result<GcodeFile> {
    let (config, config_span) = parse_config(&lines);
    let (scan_start, scan_end) = match config_span {
        Some((begin, end)) if begin < lines.len() / 2 => (end + 1, lines.len()),
        Some((begin, _)) => (0, begin),
        None => (0, lines.len()),
    };

    let (starts, marker) = detect_layer_starts(&lines, scan_start, scan_end);
    if starts.is_empty() {
        return Err(Error::Gcode(format!(
            "{}: no layers found. Expected ';LAYER_CHANGE' markers or bare Z moves. Is this a sliced G-code file?",
            path.display()
        )));
    }

    let footer_start = find_footer_start(&lines, *starts.last().unwrap(), &config);
    let mut layers: Vec<Layer> = Vec::new();
    for (i, &start) in starts.iter().enumerate() {
        let end = starts.get(i + 1).copied().unwrap_or(footer_start);
        let Some(z) = layer_z(&lines, start, end) else {
            continue;
        };
        if let Some(last) = layers.last_mut() {
            if z <= last.z + 1e-9 {
                last.end = end;
                continue;
            }
        }
        layers.push(Layer {
            index: layers.len() + 1,
            z,
            start,
            end,
        });
    }
    if layers.len() < 2 {
        return Err(Error::Gcode(format!(
            "{}: only {} layer(s) found; nothing to weld",
            path.display(),
            layers.len()
        )));
    }

    let header_end = layers[0].start;
    let relative_e = detect_relative_e(&lines, header_end, &config);
    let object_instances = count_object_instances(&lines, &config);
    Ok(GcodeFile {
        path,
        lines,
        newline,
        layers,
        header_end,
        footer_start,
        config,
        config_span,
        layer_marker: marker,
        relative_e,
        object_instances,
        bgcode_thumbnails: Vec::new(),
    })
}

pub fn parse_bytes(name: &str, raw: &[u8], plate: Option<u32>) -> Result<GcodeFile> {
    let ext = PathBuf::from(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let (lines, newline, thumbnails) = if is_zip_magic(raw) || ext == "3mf" {
        let text = extract_plate_gcode_from_bytes(name, raw, plate)
            .map_err(|e| Error::Gcode(e.to_string()))?;
        if text.trim().is_empty() {
            return Err(Error::Gcode(format!("{name}: file is empty")));
        }
        let (lines, newline) = text_to_lines(&text);
        (lines, newline, Vec::new())
    } else {
        decode_non_zip_bytes(name, &ext, raw)?
    };
    let mut file = parse_lines(PathBuf::from(name), lines, newline)?;
    file.bgcode_thumbnails = thumbnails;
    Ok(file)
}

pub fn parse_text(name: &str, text: &str) -> Result<GcodeFile> {
    if text.trim().is_empty() {
        return Err(Error::Gcode(format!("{name}: file is empty")));
    }
    let (lines, newline) = text_to_lines(text);
    parse_lines(PathBuf::from(name), lines, newline)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn parse_file(path: &Path, plate: Option<u32>) -> Result<GcodeFile> {
    let (lines, newline, thumbnails) = read_input(path, plate)?;
    let mut file = parse_lines(path.to_path_buf(), lines, newline)?;
    file.bgcode_thumbnails = thumbnails;
    Ok(file)
}
