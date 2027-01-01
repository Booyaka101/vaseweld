//! Minimal linear-memory C ABI for running vaseweld inside a browser.

use std::alloc::{alloc, dealloc, Layout};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::Path;
use std::slice;

use serde::{Deserialize, Serialize};

use crate::bgcode::{encode_with_thumbnails as encode_bgcode, is_bgcode, pick_thumbnails};
use crate::compat::check_compatible;
use crate::parser::{parse_bytes, parse_text, GcodeFile};
use crate::preview::{build as build_preview, to_data as preview_to_data};
use crate::threemf::{is_zip_magic, list_plates_from_bytes, repack_gcode_3mf_bytes};
use crate::validate::check_gcode;
use crate::weld::{flow_ratio, weld, DEFAULT_FINISHING_FLOW_RATIO, DEFAULT_STARTING_FLOW_RATIO};
use crate::VERSION;

const STATUS_OK: i32 = 0;
const STATUS_PROBLEMS: i32 = 1;
const STATUS_ERR: i32 = 2;

thread_local! {
    static OUT_BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static DL_BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

fn set_out_bytes(bytes: Vec<u8>) {
    OUT_BUF.with(|cell| *cell.borrow_mut() = bytes);
}

fn set_dl_bytes(bytes: Vec<u8>) {
    DL_BUF.with(|cell| *cell.borrow_mut() = bytes);
}

fn set_out_json<T: Serialize>(value: &T) -> bool {
    match serde_json::to_vec(value) {
        Ok(bytes) => {
            set_out_bytes(bytes);
            true
        }
        Err(e) => {
            set_out_bytes(format!(r#"{{"ok":false,"error":"{e}"}}"#).into_bytes());
            false
        }
    }
}

fn set_error(message: impl Into<String>, compat_error: bool) -> i32 {
    #[derive(Serialize)]
    struct ErrPayload {
        ok: bool,
        error: String,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        compat_error: bool,
    }
    set_out_json(&ErrPayload {
        ok: false,
        error: message.into(),
        compat_error,
    });
    STATUS_ERR
}

/// # Safety
/// Caller must pass a valid pointer/length pair within wasm linear memory.
unsafe fn read_slice<'a>(ptr: *const u8, len: usize) -> Option<&'a [u8]> {
    if len == 0 {
        return Some(&[]);
    }
    if ptr.is_null() {
        return None;
    }
    Some(slice::from_raw_parts(ptr, len))
}

/// # Safety
/// Caller must pass a valid UTF-8 pointer/length pair within wasm linear memory.
unsafe fn read_str<'a>(ptr: *const u8, len: usize) -> Result<&'a str, &'static str> {
    let raw = read_slice(ptr, len).ok_or("null pointer argument")?;
    std::str::from_utf8(raw).map_err(|_| "invalid UTF-8 argument")
}

fn ext_lower(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn detect_format(name: &str, raw: &[u8]) -> &'static str {
    if is_zip_magic(raw) || ext_lower(name) == "3mf" {
        "3mf"
    } else if is_bgcode(raw) || ext_lower(name) == "bgcode" {
        "bgcode"
    } else {
        "gcode"
    }
}

fn output_stem(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    for suffix in [".gcode.3mf", ".bgcode", ".gcode", ".3mf"] {
        if lower.ends_with(suffix) && name.len() > suffix.len() {
            return &name[..name.len() - suffix.len()];
        }
    }
    if name.is_empty() {
        "vase"
    } else {
        name
    }
}

fn plate_opt(plate: u32) -> Option<u32> {
    (plate > 0).then_some(plate)
}

fn spiral_flag(gcode: &GcodeFile) -> Option<bool> {
    for key in ["spiral_vase", "spiral_mode"] {
        if let Some(raw) = gcode.config.get(key) {
            let trimmed = raw.trim().to_ascii_lowercase();
            if matches!(trimmed.as_str(), "1" | "true") {
                return Some(true);
            }
            if matches!(trimmed.as_str(), "0" | "false") {
                return Some(false);
            }
        }
    }
    None
}

fn layer_step_stats(gcode: &GcodeFile) -> (f64, bool) {
    let mut steps = BTreeSet::new();
    for pair in gcode.layers.windows(2) {
        let s = ((pair[1].z - pair[0].z) * 10000.0).round_ties_even() as i64;
        steps.insert(s);
    }
    let first = steps.iter().next().copied().unwrap_or(0) as f64 / 10000.0;
    (first, steps.len() > 1)
}

#[no_mangle]
pub extern "C" fn vw_alloc(len: usize) -> *mut u8 {
    if len == 0 {
        return std::ptr::null_mut();
    }
    let Ok(layout) = Layout::from_size_align(len, 1) else {
        return std::ptr::null_mut();
    };
    unsafe { alloc(layout) }
}

/// # Safety
/// `ptr` and `len` must match an earlier call to `vw_alloc` that has not yet been freed.
#[no_mangle]
pub unsafe extern "C" fn vw_free(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    if let Ok(layout) = Layout::from_size_align(len, 1) {
        dealloc(ptr, layout);
    }
}

#[no_mangle]
pub extern "C" fn vw_out_ptr() -> *const u8 {
    OUT_BUF.with(|cell| cell.borrow().as_ptr())
}

#[no_mangle]
pub extern "C" fn vw_out_len() -> usize {
    OUT_BUF.with(|cell| cell.borrow().len())
}

#[no_mangle]
pub extern "C" fn vw_dl_ptr() -> *const u8 {
    DL_BUF.with(|cell| cell.borrow().as_ptr())
}

#[no_mangle]
pub extern "C" fn vw_dl_len() -> usize {
    DL_BUF.with(|cell| cell.borrow().len())
}

#[no_mangle]
pub extern "C" fn vw_clear() {
    OUT_BUF.with(|cell| {
        let mut b = cell.borrow_mut();
        b.clear();
        b.shrink_to_fit();
    });
    DL_BUF.with(|cell| {
        let mut b = cell.borrow_mut();
        b.clear();
        b.shrink_to_fit();
    });
}

#[no_mangle]
pub extern "C" fn vw_version() -> i32 {
    set_out_bytes(VERSION.as_bytes().to_vec());
    STATUS_OK
}

/// Inspect a single .gcode, .bgcode, or .gcode.3mf buffer and return metadata as JSON.
///
/// # Safety
/// Pointer/length pairs must reference valid ranges inside wasm linear memory.
#[no_mangle]
pub unsafe extern "C" fn vw_inspect(
    name_ptr: *const u8,
    name_len: usize,
    data_ptr: *const u8,
    data_len: usize,
    plate: u32,
) -> i32 {
    let name = match read_str(name_ptr, name_len) {
        Ok(s) => s,
        Err(e) => return set_error(e, false),
    };
    let Some(raw) = read_slice(data_ptr, data_len) else {
        return set_error("null file buffer", false);
    };
    let format = detect_format(name, raw);
    let chosen_plate = plate_opt(plate);
    let plates = if format == "3mf" {
        match list_plates_from_bytes(name, raw) {
            Ok(p) => p,
            Err(e) => return set_error(e.to_string(), false),
        }
    } else {
        Vec::new()
    };

    if format == "3mf" && plates.len() > 1 && chosen_plate.is_none() {
        #[derive(Serialize)]
        struct NeedsPlate<'a> {
            ok: bool,
            needs_plate: bool,
            format: &'static str,
            plates: &'a [u32],
            error: String,
        }
        let listed = plates
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        set_out_json(&NeedsPlate {
            ok: false,
            needs_plate: true,
            format,
            plates: &plates,
            error: format!("{name} contains multiple plates ({listed}). Select a plate."),
        });
        return STATUS_ERR;
    }

    let gcode = match parse_bytes(name, raw, chosen_plate) {
        Ok(g) => g,
        Err(e) => return set_error(e.to_string(), false),
    };
    let (layer_height, variable_layers) = layer_step_stats(&gcode);
    let zs: Vec<f64> = gcode.layers.iter().map(|l| l.z).collect();

    #[derive(Serialize)]
    struct InspectOut<'a> {
        ok: bool,
        name: &'a str,
        format: &'static str,
        plates: &'a [u32],
        selected_plate: Option<u32>,
        layer_count: usize,
        min_z: f64,
        max_z: f64,
        weldable_min_z: f64,
        weldable_max_z: f64,
        layer_height: f64,
        variable_layers: bool,
        relative_e: bool,
        spiral_vase: Option<bool>,
        object_instances: Option<usize>,
        start_flow: f64,
        finish_flow: f64,
        layers: Vec<f64>,
    }

    let out = InspectOut {
        ok: true,
        name,
        format,
        plates: &plates,
        selected_plate: chosen_plate.or_else(|| (plates.len() == 1).then(|| plates[0])),
        layer_count: zs.len(),
        min_z: zs[0],
        max_z: *zs.last().unwrap_or(&zs[0]),
        weldable_min_z: zs[1],
        weldable_max_z: *zs.last().unwrap_or(&zs[1]),
        layer_height,
        variable_layers,
        relative_e: gcode.relative_e,
        spiral_vase: spiral_flag(&gcode),
        object_instances: gcode.object_instances,
        start_flow: flow_ratio(
            &gcode.config,
            "spiral_starting_flow_ratio",
            DEFAULT_STARTING_FLOW_RATIO,
        ),
        finish_flow: flow_ratio(
            &gcode.config,
            "spiral_finishing_flow_ratio",
            DEFAULT_FINISHING_FLOW_RATIO,
        ),
        layers: zs,
    };
    if set_out_json(&out) {
        STATUS_OK
    } else {
        STATUS_ERR
    }
}

/// Validate a single file and build its layer preview JSON.
///
/// # Safety
/// Pointer/length pairs must reference valid ranges inside wasm linear memory.
#[no_mangle]
pub unsafe extern "C" fn vw_check(
    name_ptr: *const u8,
    name_len: usize,
    data_ptr: *const u8,
    data_len: usize,
    plate: u32,
) -> i32 {
    let name = match read_str(name_ptr, name_len) {
        Ok(s) => s,
        Err(e) => return set_error(e, false),
    };
    let Some(raw) = read_slice(data_ptr, data_len) else {
        return set_error("null file buffer", false);
    };
    let gcode = match parse_bytes(name, raw, plate_opt(plate)) {
        Ok(g) => g,
        Err(e) => return set_error(e.to_string(), false),
    };
    let report = check_gcode(&gcode);
    let preview = build_preview(&gcode);
    let preview_data = preview_to_data(&preview);
    let check_json = report.as_json();
    let summary = report.summary();
    let status = if report.ok() {
        STATUS_OK
    } else {
        STATUS_PROBLEMS
    };

    #[derive(Serialize)]
    struct CheckOut<'a> {
        ok: bool,
        summary: String,
        check: crate::validate::JsonReport<'a>,
        preview: crate::preview::PreviewData<'a>,
    }

    if set_out_json(&CheckOut {
        ok: true,
        summary,
        check: check_json,
        preview: preview_data,
    }) {
        status
    } else {
        STATUS_ERR
    }
}

#[derive(Deserialize)]
struct WeldRequest {
    normal_name: String,
    vase_name: String,
    cuts: Vec<f64>,
    #[serde(default)]
    vase_first: bool,
    #[serde(default)]
    start_flow: Option<f64>,
    #[serde(default)]
    finish_flow: Option<f64>,
    #[serde(default = "default_true")]
    seam_retract: bool,
    #[serde(default)]
    pressure_advance: f64,
    #[serde(default)]
    scarf_length: f64,
    #[serde(default)]
    force: bool,
    #[serde(default)]
    normal_plate: Option<u32>,
    #[serde(default)]
    vase_plate: Option<u32>,
    #[serde(default)]
    output_format: Option<String>,
}

fn default_true() -> bool {
    true
}

/// Weld two sliced buffers, validate the output, build preview data, and stage download bytes.
///
/// # Safety
/// Pointer/length pairs must reference valid ranges inside wasm linear memory.
#[no_mangle]
pub unsafe extern "C" fn vw_weld(
    req_ptr: *const u8,
    req_len: usize,
    normal_ptr: *const u8,
    normal_len: usize,
    vase_ptr: *const u8,
    vase_len: usize,
) -> i32 {
    set_dl_bytes(Vec::new());
    let req_str = match read_str(req_ptr, req_len) {
        Ok(s) => s,
        Err(e) => return set_error(e, false),
    };
    let req: WeldRequest = match serde_json::from_str(req_str) {
        Ok(r) => r,
        Err(e) => return set_error(format!("invalid weld request: {e}"), false),
    };
    if req.cuts.is_empty() {
        return set_error("enter at least one cut height in mm", false);
    }
    if let Some(&bad) = req.cuts.iter().find(|z| !z.is_finite()) {
        return set_error(
            format!("cut height must be a finite number of mm, got {bad}"),
            false,
        );
    }
    let Some(normal_raw) = read_slice(normal_ptr, normal_len) else {
        return set_error("null normal slice buffer", false);
    };
    let Some(vase_raw) = read_slice(vase_ptr, vase_len) else {
        return set_error("null vase slice buffer", false);
    };

    let normal = match parse_bytes(&req.normal_name, normal_raw, req.normal_plate) {
        Ok(g) => g,
        Err(e) => return set_error(e.to_string(), false),
    };
    let vase = match parse_bytes(&req.vase_name, vase_raw, req.vase_plate) {
        Ok(g) => g,
        Err(e) => return set_error(e.to_string(), false),
    };

    let mut warnings = Vec::new();
    if let Err(compat_err) = check_compatible(&normal, &vase, Some(&req.cuts)) {
        if !req.force {
            return set_error(compat_err.to_string(), true);
        }
        warnings.push(compat_err.to_string());
        warnings.push("continuing because force incompatible is enabled".to_string());
    }

    let first_role = if req.vase_first { "vase" } else { "normal" };
    let result = match weld(
        &normal,
        &vase,
        &req.cuts,
        first_role,
        req.start_flow,
        req.finish_flow,
        req.seam_retract,
        req.pressure_advance,
        req.scarf_length,
    ) {
        Ok(r) => r,
        Err(e) => return set_error(e.to_string(), false),
    };
    warnings.extend(result.warnings.iter().cloned());

    let mut text = result.lines.join(result.newline);
    text.push_str(result.newline);
    let stem = output_stem(&req.normal_name);
    let requested_fmt = req
        .output_format
        .as_deref()
        .unwrap_or("gcode")
        .to_ascii_lowercase();

    let (download, filename, mime) = match requested_fmt.as_str() {
        "bgcode" => {
            let (first, second) = if req.vase_first {
                (&vase, &normal)
            } else {
                (&normal, &vase)
            };
            let thumbnails = pick_thumbnails(&first.bgcode_thumbnails, &second.bgcode_thumbnails);
            match encode_bgcode(&text, thumbnails) {
                Ok(bytes) => (
                    bytes,
                    format!("{stem}-vaseweld.bgcode"),
                    "application/octet-stream",
                ),
                Err(e) => return set_error(e.to_string(), false),
            }
        }
        "3mf" => {
            let template = if is_zip_magic(normal_raw) {
                Some((req.normal_name.as_str(), normal_raw, req.normal_plate))
            } else if is_zip_magic(vase_raw) {
                Some((req.vase_name.as_str(), vase_raw, req.vase_plate))
            } else {
                None
            };
            let Some((tpl_name, tpl_bytes, tpl_plate)) = template else {
                return set_error(
                    "cannot write a .gcode.3mf package without a .gcode.3mf input to use as template",
                    false,
                );
            };
            let plate = match tpl_plate {
                Some(p) => p,
                None => match list_plates_from_bytes(tpl_name, tpl_bytes) {
                    Ok(ps) if ps.len() == 1 => ps[0],
                    Ok(_) => 1,
                    Err(e) => return set_error(e.to_string(), false),
                },
            };
            match repack_gcode_3mf_bytes(
                tpl_name,
                tpl_bytes,
                &text,
                plate,
                result.filament_mm,
                result.filament_g,
            ) {
                Ok(bytes) => (
                    bytes,
                    format!("{stem}-vaseweld.gcode.3mf"),
                    "application/vnd.ms-package.3dmanufacturing-3dmodel+xml",
                ),
                Err(e) => return set_error(e.to_string(), false),
            }
        }
        "gcode" => (
            text.clone().into_bytes(),
            format!("{stem}-vaseweld.gcode"),
            "text/plain;charset=utf-8",
        ),
        other => {
            return set_error(
                format!("unsupported output format '{other}' (expected gcode, bgcode, or 3mf)"),
                false,
            );
        }
    };

    let output_bytes = download.len();
    set_dl_bytes(download);

    let welded_gcode = match parse_text(&filename, &text) {
        Ok(g) => g,
        Err(e) => return set_error(e.to_string(), false),
    };
    let report = check_gcode(&welded_gcode);
    let preview = build_preview(&welded_gcode);
    let preview_data = preview_to_data(&preview);
    let status = if report.ok() {
        STATUS_OK
    } else {
        STATUS_PROBLEMS
    };

    #[derive(Serialize)]
    struct CutOut {
        requested: f64,
        z: f64,
        layer: usize,
    }
    #[derive(Serialize)]
    struct SlabOut {
        role: &'static str,
        first_layer: usize,
        last_layer: usize,
        min_z: f64,
        max_z: f64,
    }
    #[derive(Serialize)]
    struct WeldOut<'a> {
        ok: bool,
        filename: String,
        mime: &'static str,
        output_bytes: usize,
        line_count: usize,
        cuts: Vec<CutOut>,
        slabs: Vec<SlabOut>,
        e_mode_note: &'a str,
        ramps: &'a [String],
        stats_note: &'a str,
        stats_removed: &'a [String],
        warnings: Vec<String>,
        filament_mm: Option<f64>,
        filament_g: Option<f64>,
        summary: Vec<String>,
        check_summary: String,
        check: crate::validate::JsonReport<'a>,
        preview: crate::preview::PreviewData<'a>,
    }

    let out = WeldOut {
        ok: true,
        filename,
        mime,
        output_bytes,
        line_count: result.lines.len(),
        cuts: result
            .cuts
            .iter()
            .map(|c| CutOut {
                requested: c.requested,
                z: c.z,
                layer: c.layer,
            })
            .collect(),
        slabs: result
            .slabs
            .iter()
            .map(|s| SlabOut {
                role: s.role,
                first_layer: s.layers.0,
                last_layer: s.layers.1,
                min_z: s.z.0,
                max_z: s.z.1,
            })
            .collect(),
        e_mode_note: &result.e_mode_note,
        ramps: &result.ramps,
        stats_note: &result.stats_note,
        stats_removed: &result.stats_removed,
        warnings,
        filament_mm: result.filament_mm,
        filament_g: result.filament_g,
        summary: result.summary(),
        check_summary: report.summary(),
        check: report.as_json(),
        preview: preview_data,
    };

    if set_out_json(&out) {
        status
    } else {
        STATUS_ERR
    }
}
