//! Read, patch, and repack OrcaSlicer / BambuStudio .3mf and .gcode.3mf containers.

use std::collections::BTreeMap;
#[cfg(not(target_arch = "wasm32"))]
use std::collections::HashSet;
#[cfg(not(target_arch = "wasm32"))]
use std::fs::File;
use std::io::{Cursor, Read, Seek, Write};
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use md5::{Digest, Md5};
use quick_xml::events::{BytesDecl, BytesStart, Event};
use quick_xml::{Reader, Writer};
use regex::Regex;
#[cfg(not(target_arch = "wasm32"))]
use serde::Serialize;
#[cfg(not(target_arch = "wasm32"))]
use serde_json::ser::{PrettyFormatter, Serializer};
#[cfg(not(target_arch = "wasm32"))]
use serde_json::{Map, Value};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::error::{Error, Result};
#[cfg(not(target_arch = "wasm32"))]
use crate::files::atomic_write_via;

#[cfg(not(target_arch = "wasm32"))]
pub const ORCA_PROJECT_CONFIG: &str = "Metadata/project_settings.config";
#[cfg(not(target_arch = "wasm32"))]
pub const ORCA_MODEL_CONFIG: &str = "Metadata/model_settings.config";
pub const ORCA_SLICE_INFO: &str = "Metadata/slice_info.config";

#[cfg(not(target_arch = "wasm32"))]
const PRUSA_CONFIG_MEMBERS: &[&str] = &[
    "Metadata/Slic3r_PE.config",
    "Metadata/Slic3r_PE_model.config",
];
#[cfg(not(target_arch = "wasm32"))]
const TMF_MODEL_FILE: &str = "3D/3dmodel.model";
const TMF_CHUNK: usize = 1 << 20;

#[cfg(not(target_arch = "wasm32"))]
pub const MAX_CONFIG_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_GCODE_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_CONFIG_BYTES_SHARED: u64 = 16 * 1024 * 1024;
const MAX_ZIP_RATIO: f64 = 200.0;
const RATIO_GUARD_MIN_BYTES: u64 = 4 * 1024 * 1024;

static PLATE_GCODE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^Metadata/plate_(\d+)\.gcode$").expect("valid"));

pub fn is_zip_magic(raw: &[u8]) -> bool {
    raw.len() >= 4 && matches!(&raw[..4], b"PK\x03\x04" | b"PK\x05\x06" | b"PK\x07\x08")
}

#[cfg(not(target_arch = "wasm32"))]
pub fn file_name_str(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(not(target_arch = "wasm32"))]
pub fn open_3mf(path: &Path) -> Result<ZipArchive<File>> {
    let file = File::open(path)
        .map_err(|e| Error::Threemf(format!("{}: not a readable 3MF ({e})", path.display())))?;
    ZipArchive::new(file)
        .map_err(|e| Error::Threemf(format!("{}: not a readable 3MF ({e})", path.display())))
}

fn open_3mf_bytes<'a>(name: &str, raw: &'a [u8]) -> Result<ZipArchive<Cursor<&'a [u8]>>> {
    ZipArchive::new(Cursor::new(raw))
        .map_err(|e| Error::Threemf(format!("{name}: not a readable 3MF ({e})")))
}

pub fn check_ratio_guard(
    name: &str,
    file_size: u64,
    compress_size: u64,
    label: &str,
) -> Result<()> {
    if file_size > RATIO_GUARD_MIN_BYTES
        && compress_size > 0
        && (file_size as f64 / compress_size as f64) > MAX_ZIP_RATIO
    {
        return Err(Error::Threemf(format!(
            "{label}{name}: suspicious compression ratio ({file_size} bytes from {compress_size} compressed)"
        )));
    }
    Ok(())
}

pub fn read_zip_member_bytes<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    max_bytes: u64,
    label: &str,
) -> Result<Vec<u8>> {
    let mut entry = archive
        .by_name(name)
        .map_err(|_| Error::Threemf(format!("{label}missing archive member {name}")))?;

    if entry.size() > max_bytes {
        return Err(Error::Threemf(format!(
            "{label}{name} is too large ({} bytes, limit {max_bytes})",
            entry.size()
        )));
    }
    check_ratio_guard(name, entry.size(), entry.compressed_size(), label)?;

    let mut out = Vec::new();
    let mut buf = vec![0u8; TMF_CHUNK.min(max_bytes as usize + 1)];
    let mut total = 0u64;
    loop {
        let cap = buf.len().min((max_bytes - total + 1) as usize);
        let n = entry
            .read(&mut buf[..cap])
            .map_err(|e| Error::Threemf(format!("{label}corrupt 3MF member {name} ({e})")))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > max_bytes {
            return Err(Error::Threemf(format!(
                "{label}{name} exceeds size limit ({max_bytes} bytes)"
            )));
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}

fn plate_numbers_in<R: Read + Seek>(archive: &ZipArchive<R>) -> Vec<u32> {
    let mut plates: Vec<u32> = archive
        .file_names()
        .filter_map(|name| {
            let caps = PLATE_GCODE_RE.captures(name)?;
            let n: u32 = caps[1].parse().ok()?;
            (n > 0).then_some(n)
        })
        .collect();
    plates.sort_unstable();
    plates.dedup();
    plates
}

#[cfg(not(target_arch = "wasm32"))]
pub fn is_gcode_3mf(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut head = [0u8; 4];
    if f.read_exact(&mut head).is_err() || !is_zip_magic(&head) {
        return false;
    }
    open_3mf(path)
        .map(|a| !plate_numbers_in(&a).is_empty())
        .unwrap_or(false)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn list_plates(path: &Path) -> Result<Vec<u32>> {
    let archive = open_3mf(path)?;
    Ok(plate_numbers_in(&archive))
}

pub fn list_plates_from_bytes(name: &str, raw: &[u8]) -> Result<Vec<u32>> {
    let archive = open_3mf_bytes(name, raw)?;
    Ok(plate_numbers_in(&archive))
}

fn resolve_plate(plates: &[u32], plate: Option<u32>, name: &str) -> Result<u32> {
    if plates.is_empty() {
        return Err(Error::Threemf(format!(
            "{name}: no sliced plate G-code found (expected Metadata/plate_<N>.gcode). Slice the project first, or pass it to `vaseweld auto`."
        )));
    }
    match plate {
        None if plates.len() == 1 => Ok(plates[0]),
        None => {
            let listed = plates
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            Err(Error::Threemf(format!(
                "{name} contains multiple plates ({listed}). Pass --plate N to select one."
            )))
        }
        Some(p) if plates.contains(&p) => Ok(p),
        Some(p) => {
            let listed = plates
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            Err(Error::Threemf(format!(
                "{name}: plate {p} not found (available plates: {listed})"
            )))
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn selected_plate(path: &Path, plate: Option<u32>) -> Result<u32> {
    let plates = list_plates(path)?;
    resolve_plate(&plates, plate, &file_name_str(path))
}

fn extract_plate_from_archive<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    plate: Option<u32>,
) -> Result<String> {
    let chosen = resolve_plate(&plate_numbers_in(archive), plate, name)?;
    let member = format!("Metadata/plate_{chosen}.gcode");
    let label = format!("{name}: ");
    let raw = read_zip_member_bytes(archive, &member, MAX_GCODE_BYTES, &label)?;
    Ok(String::from_utf8_lossy(&raw).into_owned())
}

#[cfg(not(target_arch = "wasm32"))]
pub fn extract_plate_gcode(path: &Path, plate: Option<u32>) -> Result<String> {
    let mut archive = open_3mf(path)?;
    extract_plate_from_archive(&mut archive, &file_name_str(path), plate)
}

pub fn extract_plate_gcode_from_bytes(
    name: &str,
    raw: &[u8],
    plate: Option<u32>,
) -> Result<String> {
    let mut archive = open_3mf_bytes(name, raw)?;
    extract_plate_from_archive(&mut archive, name, plate)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn read_orca_project_config(path: &Path) -> Result<Map<String, Value>> {
    let mut archive = open_3mf(path)?;
    let has_cfg = archive.file_names().any(|n| n == ORCA_PROJECT_CONFIG);
    if !has_cfg {
        return Ok(Map::new());
    }
    let label = format!("{}: ", file_name_str(path));
    let raw = read_zip_member_bytes(&mut archive, ORCA_PROJECT_CONFIG, MAX_CONFIG_BYTES, &label)?;
    let text = std::str::from_utf8(&raw).map_err(|e| {
        Error::Threemf(format!(
            "{}: invalid JSON in {ORCA_PROJECT_CONFIG} ({e})",
            file_name_str(path)
        ))
    })?;
    let val: Value = serde_json::from_str(text).map_err(|e| {
        Error::Threemf(format!(
            "{}: invalid JSON in {ORCA_PROJECT_CONFIG} ({e})",
            file_name_str(path)
        ))
    })?;
    match val {
        Value::Object(map) => Ok(map),
        _ => Err(Error::Threemf(format!(
            "{}: {ORCA_PROJECT_CONFIG} must be a JSON object",
            file_name_str(path)
        ))),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn peek_model_header(archive: &mut ZipArchive<File>, limit: usize) -> String {
    let Ok(mut entry) = archive.by_name(TMF_MODEL_FILE) else {
        return String::new();
    };
    let mut buf = vec![0u8; limit];
    let mut total = 0usize;
    while total < limit {
        match entry.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&buf[..total]).into_owned()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn detect_project_flavor(path: &Path) -> Option<&'static str> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if !ext.eq_ignore_ascii_case("3mf") || !path.is_file() {
        return None;
    }
    let mut f = File::open(path).ok()?;
    let mut head = [0u8; 4];
    if f.read_exact(&mut head).is_err() || !is_zip_magic(&head) {
        return None;
    }
    let mut archive = ZipArchive::new(f).ok()?;
    let names: HashSet<String> = archive.file_names().map(ToOwned::to_owned).collect();
    let has_orca_meta = names.contains(ORCA_PROJECT_CONFIG) || names.contains(ORCA_MODEL_CONFIG);
    let has_prusa_meta = PRUSA_CONFIG_MEMBERS.iter().any(|m| names.contains(*m));
    if has_prusa_meta && !has_orca_meta {
        return Some("prusa");
    }
    if !has_orca_meta {
        return None;
    }
    let header = peek_model_header(&mut archive, 8192).to_lowercase();
    if header.contains("bambustudio") || header.contains("bambu studio") {
        return Some("bambu");
    }
    if header.contains("orcaslicer") || header.contains("orca slicer") {
        return Some("orca");
    }
    if names.contains(ORCA_PROJECT_CONFIG) {
        if let Ok(raw) =
            read_zip_member_bytes(&mut archive, ORCA_PROJECT_CONFIG, MAX_CONFIG_BYTES, "")
        {
            if let Ok(Value::Object(cfg)) = serde_json::from_slice::<Value>(&raw) {
                let model = json_string_lower(cfg.get("printer_model"));
                let preset = json_string_lower(cfg.get("printer_settings_id"));
                if model.contains("bambu") || preset.contains("@bbl") {
                    return Some("bambu");
                }
            }
        }
    }
    Some("orca")
}

#[cfg(not(target_arch = "wasm32"))]
fn json_string_lower(val: Option<&Value>) -> String {
    match val {
        Some(Value::String(s)) => s.to_lowercase(),
        Some(other) => other.to_string().to_lowercase(),
        None => String::new(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn format_json_pretty_sorted(value: &Value) -> Result<String> {
    let mut buf = Vec::new();
    let formatter = PrettyFormatter::with_indent(b"    ");
    let mut ser = Serializer::with_formatter(&mut buf, formatter);
    value
        .serialize(&mut ser)
        .map_err(|e| Error::Threemf(format!("cannot serialize JSON ({e})")))?;
    let mut text = String::from_utf8(buf)
        .map_err(|e| Error::Threemf(format!("cannot serialize JSON ({e})")))?;
    text.push('\n');
    Ok(text)
}

fn rewrite_3mf_archive_to<R: Read + Seek, W: Write + Seek>(
    src_archive: &mut ZipArchive<R>,
    src_name: &str,
    dst: W,
    dst_label: &str,
    replacements: &BTreeMap<String, Vec<u8>>,
    max_total_bytes: u64,
) -> Result<()> {
    let label = format!("{src_name}: ");
    let mut dst_archive = ZipWriter::new(dst);
    let mut written = std::collections::HashSet::new();
    let mut total_copied = 0u64;
    let mut buf = vec![0u8; TMF_CHUNK];

    for i in 0..src_archive.len() {
        let mut entry = src_archive
            .by_index(i)
            .map_err(|e| Error::Threemf(format!("{label}corrupt 3MF ({e})")))?;
        let name = entry.name().to_string();
        let last_modified = entry.last_modified().unwrap_or_default();

        if let Some(payload) = replacements.get(&name) {
            let opts = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated)
                .last_modified_time(last_modified);
            dst_archive
                .start_file(&name, opts)
                .map_err(|e| Error::Threemf(format!("{label}write error ({e})")))?;
            dst_archive
                .write_all(payload)
                .map_err(|e| Error::Threemf(format!("{label}write error ({e})")))?;
            written.insert(name);
            continue;
        }

        if entry.is_dir() {
            let opts = SimpleFileOptions::default().last_modified_time(last_modified);
            dst_archive
                .add_directory(&name, opts)
                .map_err(|e| Error::Threemf(format!("{label}write error ({e})")))?;
            continue;
        }

        check_ratio_guard(&name, entry.size(), entry.compressed_size(), &label)?;
        if entry.size() > max_total_bytes.saturating_sub(total_copied) {
            return Err(Error::Threemf(format!(
                "{src_name}: uncompressed archive payload exceeds {max_total_bytes} bytes"
            )));
        }

        let method = match entry.compression() {
            CompressionMethod::Stored => CompressionMethod::Stored,
            _ => CompressionMethod::Deflated,
        };
        let opts = SimpleFileOptions::default()
            .compression_method(method)
            .last_modified_time(last_modified);
        dst_archive
            .start_file(&name, opts)
            .map_err(|e| Error::Threemf(format!("{label}write error ({e})")))?;

        loop {
            let n = entry
                .read(&mut buf)
                .map_err(|e| Error::Threemf(format!("{label}corrupt 3MF member {name} ({e})")))?;
            if n == 0 {
                break;
            }
            total_copied += n as u64;
            if total_copied > max_total_bytes {
                return Err(Error::Threemf(format!(
                    "{src_name}: uncompressed archive payload exceeds {max_total_bytes} bytes"
                )));
            }
            dst_archive
                .write_all(&buf[..n])
                .map_err(|e| Error::Threemf(format!("{label}write error ({e})")))?;
        }
    }

    for (name, payload) in replacements {
        if !written.contains(name) {
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            dst_archive
                .start_file(name, opts)
                .map_err(|e| Error::Threemf(format!("{label}write error ({e})")))?;
            dst_archive
                .write_all(payload)
                .map_err(|e| Error::Threemf(format!("{label}write error ({e})")))?;
        }
    }

    dst_archive
        .finish()
        .map_err(|e| Error::Threemf(format!("{dst_label}: cannot finalize ({e})")))?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn rewrite_3mf_archive(
    src: &Path,
    dst: &Path,
    replacements: &BTreeMap<String, Vec<u8>>,
    max_total_bytes: u64,
) -> Result<()> {
    // Validate readability before touching the destination directory.
    drop(open_3mf(src)?);
    let src_name = file_name_str(src);
    let dst_label = dst.display().to_string();

    atomic_write_via(dst, |temporary| {
        let mut src_archive = open_3mf(src)?;
        let out_file = File::create(temporary)
            .map_err(|e| Error::Threemf(format!("{dst_label}: cannot write ({e})")))?;
        rewrite_3mf_archive_to(
            &mut src_archive,
            &src_name,
            out_file,
            &dst_label,
            replacements,
            max_total_bytes,
        )
    })
}

fn attr_value(elem: &BytesStart<'_>, name: &[u8]) -> Option<String> {
    for attr in elem.attributes().flatten() {
        if attr.key.as_ref() == name {
            return attr.unescape_value().ok().map(|v| v.into_owned());
        }
    }
    None
}

fn clone_with_updated_attrs(
    elem: &BytesStart<'_>,
    updates: &[(&[u8], &str)],
) -> (BytesStart<'static>, bool) {
    let tag_name = std::str::from_utf8(elem.name().as_ref())
        .unwrap_or("")
        .to_string();
    let mut out = BytesStart::new(tag_name);
    let mut changed = false;
    for attr in elem.attributes().flatten() {
        let key = attr.key.as_ref();
        if let Some(&(_, new_val)) = updates.iter().find(|(k, _)| *k == key) {
            out.push_attribute((std::str::from_utf8(key).unwrap_or(""), new_val));
            changed = true;
        } else if let Ok(val) = attr.unescape_value() {
            out.push_attribute((std::str::from_utf8(key).unwrap_or(""), val.as_ref()));
        }
    }
    (out.into_owned(), changed)
}

#[derive(Clone)]
struct SliceInfoEvent {
    plate_idx: Option<usize>,
    event: Event<'static>,
}

fn update_slice_info(
    raw_xml: &[u8],
    plate: u32,
    filament_mm: Option<f64>,
    filament_g: Option<f64>,
) -> Option<Vec<u8>> {
    if filament_mm.is_none() && filament_g.is_none() {
        return None;
    }
    let text = String::from_utf8_lossy(raw_xml);
    let mut reader = Reader::from_str(&text);
    reader.config_mut().trim_text(false);

    // Parse events, track plate blocks and their index metadata + filament counts.
    let mut events: Vec<SliceInfoEvent> = Vec::new();
    let mut current_plate: Option<usize> = None;
    let mut plate_count = 0usize;
    let mut plate_index_meta: Vec<Option<String>> = Vec::new();
    let mut plate_filament_counts: Vec<usize> = Vec::new();
    let mut buf = Vec::new();
    let mut depth_in_plate = 0usize;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(Event::Decl(_)) => {}
            Ok(Event::Start(e)) => {
                let name = e.name().as_ref().to_vec();
                if current_plate.is_none() && name == b"plate" {
                    let pidx = plate_count;
                    plate_count += 1;
                    plate_index_meta.push(None);
                    plate_filament_counts.push(0);
                    current_plate = Some(pidx);
                    depth_in_plate = 1;
                } else if let Some(pidx) = current_plate {
                    depth_in_plate += 1;
                    if depth_in_plate == 2 && name == b"filament" {
                        plate_filament_counts[pidx] += 1;
                    } else if depth_in_plate == 2
                        && name == b"metadata"
                        && attr_value(&e, b"key").as_deref() == Some("index")
                    {
                        plate_index_meta[pidx] = attr_value(&e, b"value");
                    }
                }
                events.push(SliceInfoEvent {
                    plate_idx: current_plate,
                    event: Event::Start(e.into_owned()),
                });
            }
            Ok(Event::Empty(e)) => {
                let name = e.name().as_ref().to_vec();
                if let Some(pidx) = current_plate {
                    if depth_in_plate == 1 && name == b"filament" {
                        plate_filament_counts[pidx] += 1;
                    } else if depth_in_plate == 1
                        && name == b"metadata"
                        && attr_value(&e, b"key").as_deref() == Some("index")
                    {
                        plate_index_meta[pidx] = attr_value(&e, b"value");
                    }
                }
                events.push(SliceInfoEvent {
                    plate_idx: current_plate,
                    event: Event::Empty(e.into_owned()),
                });
            }
            Ok(Event::End(e)) => {
                let closing_plate = current_plate.is_some() && depth_in_plate == 1;
                events.push(SliceInfoEvent {
                    plate_idx: current_plate,
                    event: Event::End(e.into_owned()),
                });
                if closing_plate {
                    current_plate = None;
                    depth_in_plate = 0;
                } else if current_plate.is_some() {
                    depth_in_plate -= 1;
                }
            }
            Ok(ev) => {
                events.push(SliceInfoEvent {
                    plate_idx: current_plate,
                    event: ev.into_owned(),
                });
            }
            Err(_) => return None,
        }
        buf.clear();
    }

    let plate_str = plate.to_string();
    let target = plate_index_meta
        .iter()
        .position(|v| v.as_deref() == Some(plate_str.as_str()))
        .or_else(|| (plate_count == 1).then_some(0))?;

    let used_m = filament_mm.map(|mm| format!("{:.2}", mm / 1000.0));
    let used_g = filament_g.map(|g| format!("{g:.2}"));
    let single_filament = plate_filament_counts[target] == 1;
    let mut changed = false;

    let mut writer = Writer::new(Vec::new());
    writer
        .write_event(Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), None)))
        .ok()?;
    writer.get_mut().push(b'\n');

    let mut elem_depth = 0usize;
    for item in events {
        let in_target = item.plate_idx == Some(target);
        match item.event {
            Event::Start(e) => {
                let mut out_e = e;
                if in_target && elem_depth == 1 {
                    let (updated, c) = rewrite_plate_child(
                        &out_e,
                        used_m.as_deref(),
                        used_g.as_deref(),
                        single_filament,
                    );
                    out_e = updated;
                    changed |= c;
                }
                if in_target {
                    elem_depth += 1;
                }
                writer.write_event(Event::Start(out_e)).ok()?;
            }
            Event::Empty(e) => {
                let mut out_e = e;
                if in_target && elem_depth == 1 {
                    let (updated, c) = rewrite_plate_child(
                        &out_e,
                        used_m.as_deref(),
                        used_g.as_deref(),
                        single_filament,
                    );
                    out_e = updated;
                    changed |= c;
                }
                writer.write_event(Event::Empty(out_e)).ok()?;
            }
            Event::End(e) => {
                if in_target {
                    elem_depth = elem_depth.saturating_sub(1);
                }
                writer.write_event(Event::End(e)).ok()?;
            }
            other => {
                writer.write_event(other).ok()?;
            }
        }
    }

    if !changed {
        return None;
    }
    let mut bytes = writer.into_inner();
    if bytes.last() != Some(&b'\n') {
        bytes.push(b'\n');
    }
    Some(bytes)
}

fn rewrite_plate_child(
    elem: &BytesStart<'static>,
    used_m: Option<&str>,
    used_g: Option<&str>,
    single_filament: bool,
) -> (BytesStart<'static>, bool) {
    let name = elem.name();
    if name.as_ref() == b"metadata" {
        let key = attr_value(elem, b"key");
        match (key.as_deref(), used_m, used_g) {
            (Some("used_m"), Some(m), _) => {
                return clone_with_updated_attrs(elem, &[(b"value", m)]);
            }
            (Some("used_g") | Some("weight"), _, Some(g)) => {
                return clone_with_updated_attrs(elem, &[(b"value", g)]);
            }
            _ => {}
        }
    } else if single_filament && name.as_ref() == b"filament" {
        let mut updates: Vec<(&[u8], &str)> = Vec::new();
        if let Some(m) = used_m {
            if attr_value(elem, b"used_m").is_some() {
                updates.push((b"used_m", m));
            }
        }
        if let Some(g) = used_g {
            if attr_value(elem, b"used_g").is_some() {
                updates.push((b"used_g", g));
            }
        }
        if !updates.is_empty() {
            return clone_with_updated_attrs(elem, &updates);
        }
    }
    (elem.clone(), false)
}

fn build_repack_replacements<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    src_name: &str,
    welded_text: &str,
    plate: u32,
    filament_mm: Option<f64>,
    filament_g: Option<f64>,
) -> Result<BTreeMap<String, Vec<u8>>> {
    let gcode_bytes = welded_text.as_bytes();
    // OrcaSlicer and BambuStudio format plate_<N>.gcode.md5 with "%02X" (bbs_3mf.cpp).
    let md5_hex = format!("{:X}", Md5::digest(gcode_bytes));

    let mut replacements = BTreeMap::new();
    replacements.insert(
        format!("Metadata/plate_{plate}.gcode"),
        gcode_bytes.to_vec(),
    );
    replacements.insert(
        format!("Metadata/plate_{plate}.gcode.md5"),
        md5_hex.into_bytes(),
    );

    if archive.file_names().any(|n| n == ORCA_SLICE_INFO) {
        let label = format!("{src_name}: ");
        let raw_info =
            read_zip_member_bytes(archive, ORCA_SLICE_INFO, MAX_CONFIG_BYTES_SHARED, &label)?;
        if let Some(updated) = update_slice_info(&raw_info, plate, filament_mm, filament_g) {
            replacements.insert(ORCA_SLICE_INFO.to_string(), updated);
        }
    }
    Ok(replacements)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn repack_gcode_3mf(
    template_3mf: &Path,
    welded_text: &str,
    dest_path: &Path,
    plate: u32,
    filament_mm: Option<f64>,
    filament_g: Option<f64>,
) -> Result<PathBuf> {
    let mut archive = open_3mf(template_3mf)?;
    let replacements = build_repack_replacements(
        &mut archive,
        &file_name_str(template_3mf),
        welded_text,
        plate,
        filament_mm,
        filament_g,
    )?;
    drop(archive);

    rewrite_3mf_archive(template_3mf, dest_path, &replacements, MAX_ARCHIVE_BYTES)?;
    Ok(dest_path.to_path_buf())
}

pub fn repack_gcode_3mf_bytes(
    name: &str,
    template_raw: &[u8],
    welded_text: &str,
    plate: u32,
    filament_mm: Option<f64>,
    filament_g: Option<f64>,
) -> Result<Vec<u8>> {
    let mut archive = open_3mf_bytes(name, template_raw)?;
    let replacements = build_repack_replacements(
        &mut archive,
        name,
        welded_text,
        plate,
        filament_mm,
        filament_g,
    )?;
    let mut out = Cursor::new(Vec::new());
    rewrite_3mf_archive_to(
        &mut archive,
        name,
        &mut out,
        name,
        &replacements,
        MAX_ARCHIVE_BYTES,
    )?;
    Ok(out.into_inner())
}

#[cfg(not(target_arch = "wasm32"))]
pub fn patch_orca_project_3mf(
    src_3mf: &Path,
    dst_3mf: &Path,
    overrides: &BTreeMap<String, String>,
) -> Result<PathBuf> {
    let mut config = read_orca_project_config(src_3mf)?;
    for (key, value) in overrides {
        match config.get(key) {
            Some(Value::Array(existing)) => {
                let len = existing.len().max(1);
                config.insert(
                    key.clone(),
                    Value::Array(vec![Value::String(value.clone()); len]),
                );
            }
            _ => {
                config.insert(key.clone(), Value::String(value.clone()));
            }
        }
    }
    let payload = format_json_pretty_sorted(&Value::Object(config))?;
    let mut replacements = BTreeMap::new();
    replacements.insert(ORCA_PROJECT_CONFIG.to_string(), payload.into_bytes());
    rewrite_3mf_archive(src_3mf, dst_3mf, &replacements, MAX_ARCHIVE_BYTES)?;
    Ok(dst_3mf.to_path_buf())
}
