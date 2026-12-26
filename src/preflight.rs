//! Refuse a plate `auto` cannot weld before spending two slices on it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use regex::Regex;
use zip::ZipArchive;

use crate::compat::{SINGLE_MATERIAL_MSG, SINGLE_OBJECT_MSG};
use crate::error::{Error, Result};
use crate::threemf::{file_name_str, read_zip_member_bytes, MAX_CONFIG_BYTES, ORCA_MODEL_CONFIG};

pub const MODEL_CONFIG: &str = "Metadata/Slic3r_PE_model.config";
pub const MODEL_FILE: &str = "3D/3dmodel.model";
const CHUNK: usize = 1 << 20;

static OBJECT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"<object\b[^>]*\bid="(\d+)"[^>]*\binstances_count="(\d+)""#).expect("valid")
});
static BUILD_ITEM_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"<item\b[^>]*?\bobjectid="(\d+)"[^>]*>"#).expect("valid"));
static UNPRINTABLE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\bprintable="0""#).expect("valid"));
static OBJECT_BLOCK_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<object\b.*?</object>|<object\b[^<]*").expect("valid"));
static VOLUME_BLOCK_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<volume\b.*?</volume>").expect("valid"));
static EXTRUDER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"<metadata\b[^>]*\bkey="extruder"[^>]*\bvalue="(\d+)""#).expect("valid")
});
static VOLUME_TYPE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"<metadata\b[^>]*\bkey="volume_type"[^>]*\bvalue="(\w+)""#).expect("valid")
});

#[derive(Debug, Clone)]
pub struct Plate {
    pub path: PathBuf,
    pub objects: usize,
    pub instances: usize,
    pub extruders: BTreeSet<u32>,
    pub inspected: bool,
    pub plate_id: Option<u32>,
}

impl Plate {
    pub fn describe(&self) -> String {
        let name = file_name_str(&self.path);
        if !self.inspected {
            return format!("{name}: single mesh");
        }
        let noun = if self.objects == 1 {
            "object"
        } else {
            "objects"
        };
        let copies = if self.instances == self.objects {
            String::new()
        } else {
            format!(", {} instances", self.instances)
        };
        let plate_note = self
            .plate_id
            .map(|p| format!(" (plate {p})"))
            .unwrap_or_default();
        format!("{name}: {} {noun}{copies}{plate_note}", self.objects)
    }
}

fn attr_str(elem: &BytesStart<'_>, name: &[u8]) -> Option<String> {
    elem.attributes()
        .flatten()
        .find(|a| a.key.as_ref() == name)
        .and_then(|a| a.unescape_value().ok().map(|v| v.into_owned()))
}

fn parse_u32(val: Option<&str>, default: u32) -> u32 {
    val.and_then(|s| s.parse::<u32>().ok()).unwrap_or(default)
}

fn inspect_orca_model_config(
    path: &Path,
    config_xml: &str,
    model_build: &str,
    plate: Option<u32>,
) -> Result<Plate> {
    let fname = file_name_str(path);
    let mut reader = Reader::from_str(config_xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();

    let mut object_extruders: HashMap<String, BTreeSet<u32>> = HashMap::new();
    let mut by_plate: BTreeMap<u32, Vec<String>> = BTreeMap::new();
    let mut has_plates = false;
    let mut plate_seq = 0u32;

    let mut cur_obj_id: Option<String> = None;
    let mut cur_obj_ext: Option<u32> = None;
    let mut cur_obj_parts: Vec<(String, Option<u32>)> = Vec::new();
    let mut in_part = false;
    let mut cur_part_subtype = String::new();
    let mut cur_part_ext: Option<u32> = None;

    let mut in_plate = false;
    let mut cur_plate_id: Option<u32> = None;
    let mut cur_plate_objs: Vec<String> = Vec::new();
    let mut in_instance = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => match e.name().as_ref() {
                b"object" => {
                    cur_obj_id = attr_str(&e, b"id");
                    cur_obj_ext = None;
                    cur_obj_parts.clear();
                }
                b"part" if cur_obj_id.is_some() => {
                    in_part = true;
                    cur_part_subtype =
                        attr_str(&e, b"subtype").unwrap_or_else(|| "normal_part".into());
                    cur_part_ext = None;
                }
                b"plate" => {
                    has_plates = true;
                    in_plate = true;
                    plate_seq += 1;
                    cur_plate_id = None;
                    cur_plate_objs.clear();
                }
                b"model_instance" if in_plate => in_instance = true,
                b"metadata" => {
                    let key = attr_str(&e, b"key");
                    let val = attr_str(&e, b"value");
                    if in_part && key.as_deref() == Some("extruder") {
                        cur_part_ext = Some(parse_u32(val.as_deref(), 0));
                    } else if cur_obj_id.is_some() && !in_part && key.as_deref() == Some("extruder")
                    {
                        cur_obj_ext = Some(parse_u32(val.as_deref(), 0));
                    } else if in_instance && key.as_deref() == Some("object_id") {
                        if let Some(oid) = val.filter(|s| !s.is_empty()) {
                            cur_plate_objs.push(oid);
                        }
                    } else if in_plate && !in_instance && key.as_deref() == Some("plater_id") {
                        cur_plate_id = Some(parse_u32(val.as_deref(), plate_seq));
                    }
                }
                _ => {}
            },
            Ok(Event::Empty(e)) => {
                if e.name().as_ref() == b"metadata" {
                    let key = attr_str(&e, b"key");
                    let val = attr_str(&e, b"value");
                    if in_part && key.as_deref() == Some("extruder") {
                        cur_part_ext = Some(parse_u32(val.as_deref(), 0));
                    } else if cur_obj_id.is_some() && !in_part && key.as_deref() == Some("extruder")
                    {
                        cur_obj_ext = Some(parse_u32(val.as_deref(), 0));
                    } else if in_instance && key.as_deref() == Some("object_id") {
                        if let Some(oid) = val.filter(|s| !s.is_empty()) {
                            cur_plate_objs.push(oid);
                        }
                    } else if in_plate && !in_instance && key.as_deref() == Some("plater_id") {
                        cur_plate_id = Some(parse_u32(val.as_deref(), plate_seq));
                    }
                }
            }
            Ok(Event::End(e)) => match e.name().as_ref() {
                b"part" if in_part => {
                    in_part = false;
                    cur_obj_parts.push((std::mem::take(&mut cur_part_subtype), cur_part_ext));
                }
                b"object" => {
                    if let Some(oid) = cur_obj_id.take().filter(|s| !s.is_empty()) {
                        let default_ext = cur_obj_ext.filter(|&v| v > 0).unwrap_or(1);
                        let mut used = BTreeSet::new();
                        if cur_obj_parts.is_empty() {
                            used.insert(default_ext);
                        } else {
                            for (subtype, pext) in cur_obj_parts.drain(..) {
                                if subtype == "normal_part" {
                                    used.insert(pext.filter(|&v| v > 0).unwrap_or(default_ext));
                                }
                            }
                            if used.is_empty() {
                                used.insert(default_ext);
                            }
                        }
                        object_extruders.insert(oid, used);
                    }
                }
                b"model_instance" if in_instance => in_instance = false,
                b"plate" if in_plate => {
                    in_plate = false;
                    let pid = cur_plate_id.unwrap_or(plate_seq);
                    by_plate.insert(pid, std::mem::take(&mut cur_plate_objs));
                }
                _ => {}
            },
            Err(e) => {
                return Err(Error::Preflight(format!(
                    "{fname}: not a readable 3MF (malformed {ORCA_MODEL_CONFIG}: {e})"
                )));
            }
            _ => {}
        }
        buf.clear();
    }

    if has_plates {
        let chosen = if let Some(p) = plate {
            if !by_plate.contains_key(&p) {
                let avail = by_plate
                    .keys()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(Error::Preflight(format!(
                    "{fname}: plate {p} not found (available plates: {avail})"
                )));
            }
            p
        } else {
            let populated: Vec<u32> = by_plate
                .iter()
                .filter(|(_, items)| !items.is_empty())
                .map(|(&pid, _)| pid)
                .collect();
            if populated.len() > 1 {
                let listed = populated
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(Error::Preflight(format!(
                    "{fname} contains multiple plates ({listed}). Pass --plate N to choose one."
                )));
            }
            populated
                .first()
                .copied()
                .or_else(|| by_plate.keys().next().copied())
                .unwrap_or(1)
        };

        let selected = by_plate.get(&chosen).cloned().unwrap_or_default();
        let unique: HashSet<&str> = selected.iter().map(String::as_str).collect();
        let mut extruders = BTreeSet::new();
        for obj_id in &selected {
            if let Some(exts) = object_extruders.get(obj_id) {
                extruders.extend(exts.iter().copied());
            } else {
                extruders.insert(1);
            }
        }
        return Ok(Plate {
            path: path.to_path_buf(),
            objects: unique.len(),
            instances: selected.len(),
            extruders,
            inspected: true,
            plate_id: Some(chosen),
        });
    }

    let (selected_ids, objects, instances) = match printable_items(model_build) {
        None => {
            let ids: Vec<String> = object_extruders.keys().cloned().collect();
            let count = ids.len().max(1);
            (ids, count, count)
        }
        Some(live) => {
            let unique: HashSet<&str> = live.iter().map(String::as_str).collect();
            let objects = unique.len();
            let instances = live.len();
            (live, objects, instances)
        }
    };
    let mut extruders = BTreeSet::new();
    for obj_id in &selected_ids {
        if let Some(exts) = object_extruders.get(obj_id) {
            extruders.extend(exts.iter().copied());
        } else {
            extruders.insert(1);
        }
    }
    Ok(Plate {
        path: path.to_path_buf(),
        objects,
        instances,
        extruders,
        inspected: true,
        plate_id: None,
    })
}

fn read_member(
    archive: &mut ZipArchive<File>,
    name: &str,
    names: &HashSet<String>,
    label: &str,
) -> Result<String> {
    if !names.contains(name) {
        return Ok(String::new());
    }
    let raw = read_zip_member_bytes(archive, name, MAX_CONFIG_BYTES, label)?;
    Ok(String::from_utf8_lossy(&raw).into_owned())
}

fn read_build(archive: &mut ZipArchive<File>, names: &HashSet<String>) -> Result<String> {
    if !names.contains(MODEL_FILE) {
        return Ok(String::new());
    }
    let mut entry = archive
        .by_name(MODEL_FILE)
        .map_err(|e| Error::Threemf(format!("cannot read {MODEL_FILE} ({e})")))?;
    let mut buf = vec![0u8; CHUNK];
    let mut pending = String::new();
    let mut found = false;
    loop {
        let n = entry
            .read(&mut buf)
            .map_err(|e| Error::Threemf(format!("cannot read {MODEL_FILE} ({e})")))?;
        if n == 0 {
            break;
        }
        pending.push_str(&String::from_utf8_lossy(&buf[..n]));
        if !found {
            if let Some(start) = pending.find("<build") {
                pending.drain(..start);
                found = true;
            } else {
                let keep = "</build>".len();
                if pending.len() > keep {
                    let mut cut = pending.len() - keep;
                    while !pending.is_char_boundary(cut) {
                        cut += 1;
                    }
                    pending.drain(..cut);
                }
                continue;
            }
        }
        if let Some(end) = pending.find("</build>") {
            pending.truncate(end + "</build>".len());
            return Ok(pending);
        }
    }
    Ok(if found { pending } else { String::new() })
}

fn printable_items(model: &str) -> Option<Vec<String>> {
    if !model.contains("<build") {
        return None;
    }
    let items = BUILD_ITEM_RE
        .captures_iter(model)
        .filter(|caps| !UNPRINTABLE_RE.is_match(&caps[0]))
        .map(|caps| caps[1].to_string())
        .collect();
    Some(items)
}

fn extract_extruder(block: &str) -> u32 {
    EXTRUDER_RE
        .captures(block)
        .and_then(|c| c[1].parse::<u32>().ok())
        .unwrap_or(0)
}

fn is_part(volume: &str) -> bool {
    VOLUME_TYPE_RE
        .captures(volume)
        .is_none_or(|c| &c[1] == "ModelPart")
}

fn extruders_used(config: &str) -> BTreeSet<u32> {
    let mut used = BTreeSet::new();
    // Match Python's lookahead split on `<object\b`.
    let starts: Vec<usize> = Regex::new(r"<object\b")
        .expect("valid")
        .find_iter(config)
        .map(|m| m.start())
        .collect();
    for (idx, &start) in starts.iter().enumerate() {
        let end = starts.get(idx + 1).copied().unwrap_or(config.len());
        let block = &config[start..end];
        let head = match block.find("<volume") {
            Some(pos) => &block[..pos],
            None => block,
        };
        let default = match extract_extruder(head) {
            0 => 1,
            v => v,
        };
        for m in VOLUME_BLOCK_RE.find_iter(block) {
            let vol = m.as_str();
            if is_part(vol) {
                let ext = extract_extruder(vol);
                used.insert(if ext == 0 { default } else { ext });
            }
        }
    }
    let _ = &*OBJECT_BLOCK_RE;
    used
}

pub fn inspect_plate(path: &Path, plate: Option<u32>) -> Result<Plate> {
    if !path.exists() {
        return Err(Error::Preflight(format!(
            "{}: no such file",
            path.display()
        )));
    }
    if path.is_dir() {
        return Err(Error::Preflight(format!(
            "{} is a directory, not a model",
            path.display()
        )));
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext != "3mf" {
        return Ok(Plate {
            path: path.to_path_buf(),
            objects: 1,
            instances: 1,
            extruders: BTreeSet::new(),
            inspected: false,
            plate_id: None,
        });
    }

    let fname = file_name_str(path);
    let label = format!("{fname}: ");
    let read_res = (|| -> Result<(String, String, String)> {
        let f = File::open(path).map_err(|e| Error::Threemf(e.to_string()))?;
        let mut archive = ZipArchive::new(f).map_err(|e| Error::Threemf(e.to_string()))?;
        let names: HashSet<String> = archive.file_names().map(ToOwned::to_owned).collect();
        let prusa = read_member(&mut archive, MODEL_CONFIG, &names, &label)?;
        let orca = if prusa.is_empty() {
            read_member(&mut archive, ORCA_MODEL_CONFIG, &names, &label)?
        } else {
            String::new()
        };
        let model = read_build(&mut archive, &names)?;
        Ok((prusa, orca, model))
    })();

    let (prusa_config, orca_config, model) = read_res.map_err(|e| {
        Error::Preflight(format!(
            "{fname}: not a readable 3MF ({e}). Re-save the project from your slicer, or pass the model file instead."
        ))
    })?;

    if prusa_config.is_empty() && !orca_config.is_empty() {
        return inspect_orca_model_config(path, &orca_config, &model, plate);
    }

    let grouped: HashMap<String, usize> = OBJECT_RE
        .captures_iter(&prusa_config)
        .filter_map(|c| Some((c[1].to_string(), c[2].parse::<usize>().ok()?)))
        .collect();
    let (objects, instances) = match printable_items(&model) {
        None => (grouped.len().max(1), grouped.values().sum::<usize>().max(1)),
        Some(live) => {
            let instances = live.len();
            let named: HashSet<&str> = live
                .iter()
                .filter(|id| grouped.contains_key(*id))
                .map(String::as_str)
                .collect();
            let unique_live: HashSet<&str> = live.iter().map(String::as_str).collect();
            let objects = if !named.is_empty() {
                named.len()
            } else if !unique_live.is_empty() {
                unique_live.len()
            } else if !grouped.is_empty() {
                grouped.len()
            } else {
                1
            };
            (objects, instances)
        }
    };
    Ok(Plate {
        path: path.to_path_buf(),
        objects,
        instances,
        extruders: extruders_used(&prusa_config),
        inspected: true,
        plate_id: None,
    })
}

pub fn check_plate(path: &Path, plate: Option<u32>) -> Result<Plate> {
    let info = inspect_plate(path, plate)?;
    let fname = file_name_str(&info.path);
    if info.instances < 1 {
        return Err(Error::Preflight(format!(
            "{fname} has nothing on it set to print. Set the object printable in your slicer and save the project again."
        )));
    }
    if info.instances > 1 || info.objects > 1 {
        let what = if info.objects > 1 {
            format!("{} objects", info.objects)
        } else {
            format!("{} copies of one object", info.instances)
        };
        return Err(Error::Preflight(format!(
            "{fname} is a plate with {what}. {SINGLE_OBJECT_MSG} Slice the plate you actually want to weld, with one object on it."
        )));
    }
    if info.extruders.len() > 1 {
        let used = info
            .extruders
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        return Err(Error::Preflight(format!(
            "{fname} assigns its parts to extruders {used}. {SINGLE_MATERIAL_MSG}"
        )));
    }
    Ok(info)
}
