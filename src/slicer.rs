//! Drive PrusaSlicer, OrcaSlicer, or BambuStudio so `auto` can produce both slices.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::thread;
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::Value;
use zip::ZipArchive;

use crate::error::{Error, Result};
use crate::threemf::{
    format_json_pretty_sorted, patch_orca_project_3mf, read_orca_project_config,
    ORCA_PROJECT_CONFIG,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlicerFlavor {
    Prusa,
    Orca,
    Bambu,
}

pub const ALL_FLAVORS: &[SlicerFlavor] =
    &[SlicerFlavor::Prusa, SlicerFlavor::Orca, SlicerFlavor::Bambu];

pub const SPIRAL_VASE_OVERRIDES: &[&str] = &[
    "--spiral-vase=1",
    "--perimeters=1",
    "--top-solid-layers=0",
    "--fill-density=0",
    "--support-material=0",
    "--support-material-enforce-layers=0",
    "--thin-walls=0",
];

const NORMAL_OVERRIDES: &[&str] = &["--spiral-vase=0"];

const VASE_CLOBBERED: &[(&str, &str)] = &[
    ("perimeters", "3"),
    ("top_solid_layers", "3"),
    ("fill_density", "20%"),
    ("retract_layer_change", "0"),
    ("filament_retract_layer_change", "nil"),
];

const PRUSA_OWNED: &[&str] = &[
    "perimeters",
    "top_solid_layers",
    "fill_density",
    "retract_layer_change",
    "filament_retract_layer_change",
    "spiral_vase",
    "support_material",
    "support_material_enforce_layers",
    "thin_walls",
];

const ORCA_OWNED: &[&str] = &[
    "spiral_mode",
    "wall_loops",
    "top_shell_layers",
    "sparse_infill_density",
    "enable_support",
    "enforce_support_layers",
    "detect_thin_wall",
    "retract_when_changing_layer",
    "filament_retract_when_changing_layer",
];

pub const ORCA_SPIRAL_OVERRIDES: &[(&str, &str)] = &[
    ("spiral_mode", "1"),
    ("wall_loops", "1"),
    ("top_shell_layers", "0"),
    ("sparse_infill_density", "0%"),
    ("enable_support", "0"),
    ("detect_thin_wall", "0"),
];

pub const ORCA_NORMAL_OVERRIDES: &[(&str, &str)] = &[("spiral_mode", "0")];

const VERIFIED_SERIES: (u32, u32) = (2, 9);
const REFACTORED_SERIES: (u32, u32) = (3, 0);
const PRINT_CONFIG: &str = "Metadata/Slic3r_PE.config";
const PROBE_TIMEOUT_S: f64 = 60.0;

static SETTING_KEY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9_]*$").expect("valid"));
static PRUSA_BANNER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"PrusaSlicer-(\d+)\.(\d+)\.(\d+)(\S*)").expect("valid"));
static ORCA_BANNER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)OrcaSlicer[- ]v?(\d+)\.(\d+)\.(\d+)([^\s:]*)").expect("valid")
});
static BAMBU_BANNER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)BambuStudio[- ]v?(\d+)\.(\d+)\.(\d+)([^\s:]*)").expect("valid")
});
#[cfg(not(target_os = "macos"))]
static NUMBERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9]+").expect("valid"));
static PROJECT_SETTING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^;\s*([a-z][a-z0-9_]*)\s*=\s*(.*?)\s*$").expect("valid"));
static INI_SETTING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([a-z][a-z0-9_]*)\s*=\s*(.*?)\s*$").expect("valid"));
static PROGRESS_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d+\s*=>").expect("valid"));

#[allow(dead_code)]
struct FlavorSpec {
    name: &'static str,
    download_url: &'static str,
    exe_names: &'static [&'static str],
    bundle_binary: &'static str,
    win_globs: &'static [&'static str],
    win_exes: &'static [&'static str],
    mac_apps: &'static [&'static str],
    linux_paths: &'static [&'static str],
    linux_appimage_glob: &'static str,
    win_hint: &'static str,
    mac_hint: &'static str,
    linux_hint: &'static str,
}

fn spec(flavor: SlicerFlavor) -> FlavorSpec {
    match flavor {
        SlicerFlavor::Prusa => FlavorSpec {
            name: "PrusaSlicer",
            download_url: "https://www.prusa3d.com/prusaslicer/",
            exe_names: &[
                "prusa-slicer-console.exe",
                "prusa-slicer",
                "prusa-slicer.exe",
                "PrusaSlicer",
            ],
            bundle_binary: "Contents/MacOS/PrusaSlicer",
            win_globs: &["Prusa3D/PrusaSlicer*", "PrusaSlicer*"],
            win_exes: &["prusa-slicer-console.exe", "prusa-slicer.exe"],
            mac_apps: &["PrusaSlicer.app", "Original Prusa Drivers/PrusaSlicer.app"],
            linux_paths: &[
                "/usr/bin/prusa-slicer",
                "/usr/local/bin/prusa-slicer",
                "/opt/PrusaSlicer/prusa-slicer",
                "/var/lib/flatpak/exports/bin/com.prusa3d.PrusaSlicer",
                "~/.local/share/flatpak/exports/bin/com.prusa3d.PrusaSlicer",
                "~/.local/bin/prusa-slicer",
            ],
            linux_appimage_glob: "PrusaSlicer*.AppImage",
            win_hint: "prusa-slicer-console.exe",
            mac_hint: "PrusaSlicer.app, or the Contents/MacOS/PrusaSlicer inside it",
            linux_hint: "prusa-slicer",
        },
        SlicerFlavor::Orca => FlavorSpec {
            name: "OrcaSlicer",
            download_url: "https://github.com/OrcaSlicer/OrcaSlicer/releases",
            exe_names: &["orca-slicer.exe", "orca-slicer", "OrcaSlicer"],
            bundle_binary: "Contents/MacOS/OrcaSlicer",
            win_globs: &["OrcaSlicer*"],
            win_exes: &["orca-slicer.exe"],
            mac_apps: &["OrcaSlicer.app"],
            linux_paths: &[
                "/usr/bin/orca-slicer",
                "/usr/local/bin/orca-slicer",
                "/opt/OrcaSlicer/orca-slicer",
                "/var/lib/flatpak/exports/bin/io.github.softfever.OrcaSlicer",
                "~/.local/share/flatpak/exports/bin/io.github.softfever.OrcaSlicer",
                "~/.local/bin/orca-slicer",
            ],
            linux_appimage_glob: "OrcaSlicer*.AppImage",
            win_hint: "orca-slicer.exe",
            mac_hint: "OrcaSlicer.app, or the Contents/MacOS/OrcaSlicer inside it",
            linux_hint: "orca-slicer",
        },
        SlicerFlavor::Bambu => FlavorSpec {
            name: "BambuStudio",
            download_url: "https://github.com/bambulab/BambuStudio/releases",
            exe_names: &["bambu-studio.exe", "bambu-studio", "BambuStudio"],
            bundle_binary: "Contents/MacOS/BambuStudio",
            win_globs: &["Bambu Studio*", "BambuStudio*"],
            win_exes: &["bambu-studio.exe"],
            mac_apps: &["BambuStudio.app"],
            linux_paths: &[
                "/usr/bin/bambu-studio",
                "/usr/local/bin/bambu-studio",
                "/opt/BambuStudio/bambu-studio",
                "/var/lib/flatpak/exports/bin/com.bambulab.BambuStudio",
                "~/.local/share/flatpak/exports/bin/com.bambulab.BambuStudio",
                "~/.local/bin/bambu-studio",
            ],
            linux_appimage_glob: "Bambu_Studio*.AppImage",
            win_hint: "bambu-studio.exe",
            mac_hint: "BambuStudio.app, or the Contents/MacOS/BambuStudio inside it",
            linux_hint: "bambu-studio",
        },
    }
}

pub fn flavor_from_str(s: &str) -> Option<SlicerFlavor> {
    match s {
        "prusa" => Some(SlicerFlavor::Prusa),
        "orca" => Some(SlicerFlavor::Orca),
        "bambu" => Some(SlicerFlavor::Bambu),
        _ => None,
    }
}

pub fn slicer_display_name(flavor: SlicerFlavor) -> &'static str {
    spec(flavor).name
}

#[derive(Debug, Clone)]
pub struct Slicer {
    pub path: PathBuf,
    pub banner: String,
    pub release: Option<(u32, u32, u32)>,
    pub suffix: String,
    pub flavor: SlicerFlavor,
}

impl Slicer {
    pub fn version(&self) -> String {
        match self.release {
            None => "unknown version".to_string(),
            Some((a, b, c)) => format!("{a}.{b}.{c}{}", self.suffix),
        }
    }

    pub fn series(&self) -> Option<(u32, u32)> {
        self.release.map(|(a, b, _)| (a, b))
    }
}

pub struct VersionComplaint {
    pub message: String,
    pub fatal: bool,
}

#[cfg(not(target_os = "macos"))]
fn newest_first(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    paths.sort_by(|a, b| {
        let key = |p: &Path| -> Vec<u32> {
            let name = p
                .file_name()
                .map(|s| s.to_string_lossy())
                .unwrap_or_default();
            NUMBERS
                .find_iter(&name)
                .filter_map(|m| m.as_str().parse::<u32>().ok())
                .collect()
        };
        key(b).cmp(&key(a))
    });
    paths
}

fn home_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(h) = std::env::var_os("USERPROFILE") {
            return PathBuf::from(h);
        }
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        home_dir().join(rest)
    } else {
        PathBuf::from(path)
    }
}

#[cfg(not(target_os = "macos"))]
fn glob_paths(base: &Path, pattern: &str) -> Vec<PathBuf> {
    let full = base.join(pattern).to_string_lossy().to_string();
    glob::glob(&full)
        .map(|iter| iter.filter_map(std::result::Result::ok).collect())
        .unwrap_or_default()
}

pub fn slicer_candidates_for(flavor: SlicerFlavor) -> Vec<PathBuf> {
    let sp = spec(flavor);
    let mut found = Vec::new();
    #[cfg(windows)]
    {
        let mut roots = Vec::new();
        for (var, fallback) in [
            ("ProgramFiles", Some(r"C:\Program Files")),
            ("ProgramFiles(x86)", Some(r"C:\Program Files (x86)")),
            ("ProgramW6432", None),
        ] {
            if let Ok(v) = std::env::var(var) {
                if !v.is_empty() {
                    roots.push(PathBuf::from(v));
                }
            } else if let Some(fb) = fallback {
                roots.push(PathBuf::from(fb));
            }
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            if !local.is_empty() {
                roots.push(PathBuf::from(local).join("Programs"));
            }
        }
        for root in roots {
            for pattern in sp.win_globs {
                for dir in newest_first(glob_paths(&root, pattern)) {
                    for exe in sp.win_exes {
                        found.push(dir.join(exe));
                    }
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let apps = [
            PathBuf::from("/Applications"),
            home_dir().join("Applications"),
        ];
        for base in apps {
            for name in sp.mac_apps {
                found.push(base.join(name).join(sp.bundle_binary));
            }
        }
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        for p in sp.linux_paths {
            found.push(expand_tilde(p));
        }
        let images = newest_first(glob_paths(
            &home_dir().join("Applications"),
            sp.linux_appimage_glob,
        ));
        found.extend(images);
    }
    let _ = expand_tilde;
    let mut seen = HashSet::new();
    found
        .into_iter()
        .filter(|p| seen.insert(p.clone()))
        .collect()
}

fn binary_hint(flavor: SlicerFlavor) -> &'static str {
    let sp = spec(flavor);
    if cfg!(windows) {
        sp.win_hint
    } else if cfg!(target_os = "macos") {
        sp.mac_hint
    } else {
        sp.linux_hint
    }
}

fn find_in_dir(dir: &Path, flavor: SlicerFlavor) -> Option<PathBuf> {
    let sp = spec(flavor);
    let cand = dir.join(sp.bundle_binary);
    if cand.is_file() {
        return Some(cand);
    }
    for name in sp.exe_names {
        let c = dir.join(name);
        if c.is_file() {
            return Some(c);
        }
    }
    None
}

fn which_exe(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

pub fn find_slicer(explicit: Option<&Path>, flavor: SlicerFlavor) -> Result<PathBuf> {
    let sp = spec(flavor);
    if let Some(path) = explicit {
        if path.is_dir() {
            return find_in_dir(path, flavor).ok_or_else(|| {
                Error::Slicer(format!(
                    "{} is a directory with no {} binary in it. Point --slicer-path at {}.",
                    path.display(),
                    sp.name,
                    binary_hint(flavor)
                ))
            });
        }
        if !path.is_file() {
            return Err(Error::Slicer(format!(
                "{}: no such file. Check --slicer-path.",
                path.display()
            )));
        }
        return Ok(path.to_path_buf());
    }
    for name in sp.exe_names {
        if let Some(found) = which_exe(name) {
            return Ok(found);
        }
    }
    for cand in slicer_candidates_for(flavor) {
        if cand.is_file() {
            return Ok(cand);
        }
    }
    Err(Error::Slicer(format!(
        "{} not found. Pass --slicer-path, or install it from {}",
        sp.name, sp.download_url
    )))
}

pub fn infer_flavor_from_path(path: &Path) -> Option<SlicerFlavor> {
    let lowered = path
        .file_name()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if lowered.contains("orca") {
        Some(SlicerFlavor::Orca)
    } else if lowered.contains("bambu") {
        Some(SlicerFlavor::Bambu)
    } else if lowered.contains("prusa") {
        Some(SlicerFlavor::Prusa)
    } else {
        None
    }
}

fn auto_flavor_order(project_flavor: Option<SlicerFlavor>) -> &'static [SlicerFlavor] {
    match project_flavor {
        Some(SlicerFlavor::Prusa) => &[SlicerFlavor::Prusa],
        Some(SlicerFlavor::Orca) => &[SlicerFlavor::Orca, SlicerFlavor::Bambu],
        Some(SlicerFlavor::Bambu) => &[SlicerFlavor::Bambu, SlicerFlavor::Orca],
        None => ALL_FLAVORS,
    }
}

pub fn find_auto_slicer(
    explicit: Option<&Path>,
    project_flavor: Option<SlicerFlavor>,
    requested: &str,
) -> Result<(PathBuf, Option<SlicerFlavor>)> {
    if requested != "auto" {
        let flavor = flavor_from_str(requested)
            .ok_or_else(|| Error::Slicer(format!("unknown slicer {requested}")))?;
        return Ok((find_slicer(explicit, flavor)?, Some(flavor)));
    }
    if let Some(path) = explicit {
        if path.is_dir() {
            let mut order = Vec::new();
            if let Some(pf) = project_flavor {
                order.push(pf);
            }
            for &cand in ALL_FLAVORS {
                if !order.contains(&cand) {
                    order.push(cand);
                }
            }
            for cand in order {
                if let Some(m) = find_in_dir(path, cand) {
                    return Ok((m, Some(cand)));
                }
            }
            let primary = project_flavor.unwrap_or(SlicerFlavor::Prusa);
            return Err(Error::Slicer(format!(
                "{} is a directory with no {} binary in it. Point --slicer-path at {}.",
                path.display(),
                spec(primary).name,
                binary_hint(primary)
            )));
        }
        if !path.is_file() {
            return Err(Error::Slicer(format!(
                "{}: no such file. Check --slicer-path.",
                path.display()
            )));
        }
        return Ok((path.to_path_buf(), None));
    }

    let order = auto_flavor_order(project_flavor);
    let mut last_err = None;
    for &cand in order {
        match find_slicer(None, cand) {
            Ok(p) => return Ok((p, Some(cand))),
            Err(e) => last_err = Some(e),
        }
    }
    if order.len() == 1 {
        if let Some(e) = last_err {
            return Err(e);
        }
    }
    let names = order
        .iter()
        .map(|&f| spec(f).name)
        .collect::<Vec<_>>()
        .join(", ");
    Err(Error::Slicer(format!(
        "No supported slicer ({names}) found. Pass --slicer-path, or install one first."
    )))
}

struct Captured {
    code: i32,
    stdout: String,
    stderr: String,
}

enum CaptureErr {
    Timeout,
    InvalidTimeout(f64),
    Io(std::io::Error),
}

fn capture(argv: &[String], timeout_s: Option<f64>) -> std::result::Result<Captured, CaptureErr> {
    let deadline = match timeout_s {
        Some(s) => {
            let dur = Duration::try_from_secs_f64(s).map_err(|_| CaptureErr::InvalidTimeout(s))?;
            Some(
                Instant::now()
                    .checked_add(dur)
                    .ok_or(CaptureErr::InvalidTimeout(s))?,
            )
        }
        None => None,
    };

    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(CaptureErr::Io)?;

    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let out_thread = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = out_pipe.take() {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });
    let err_thread = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = err_pipe.take() {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });

    let status = loop {
        match child.try_wait().map_err(CaptureErr::Io)? {
            Some(st) => break st,
            None => {
                if deadline.is_some_and(|d| Instant::now() >= d) {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_thread.join();
                    let _ = err_thread.join();
                    return Err(CaptureErr::Timeout);
                }
                thread::sleep(Duration::from_millis(25));
            }
        }
    };

    let stdout_bytes = out_thread.join().unwrap_or_default();
    let stderr_bytes = err_thread.join().unwrap_or_default();
    Ok(Captured {
        code: status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&stdout_bytes).into_owned(),
        stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
    })
}

fn match_banner(text: &str, flavor: SlicerFlavor) -> Option<((u32, u32, u32), String)> {
    let re = match flavor {
        SlicerFlavor::Prusa => &*PRUSA_BANNER,
        SlicerFlavor::Orca => &*ORCA_BANNER,
        SlicerFlavor::Bambu => &*BAMBU_BANNER,
    };
    let caps = re.captures(text)?;
    let release = (
        caps[1].parse().ok()?,
        caps[2].parse().ok()?,
        caps[3].parse().ok()?,
    );
    Some((release, caps[4].to_string()))
}

pub fn probe_slicer(
    path: &Path,
    flavor: Option<SlicerFlavor>,
    fallback_flavor: Option<SlicerFlavor>,
) -> Result<Slicer> {
    let argv = vec![path.to_string_lossy().to_string(), "--help".to_string()];
    let done = capture(&argv, Some(PROBE_TIMEOUT_S)).map_err(|e| match e {
        CaptureErr::Timeout => {
            let target = flavor.map(|f| spec(f).name).unwrap_or("a supported slicer");
            Error::Slicer(format!(
                "{} did not answer --help within {PROBE_TIMEOUT_S}s. Check --slicer-path points at {target}.",
                path.display()
            ))
        }
        CaptureErr::InvalidTimeout(s) => Error::Slicer(format!("invalid slicer timeout {s}s")),
        CaptureErr::Io(err) => Error::Slicer(format!("{}: cannot run it ({err})", path.display())),
    })?;

    let combined = format!("{}\n{}", done.stdout, done.stderr);
    let banner = combined
        .lines()
        .find(|l| !l.trim().is_empty())
        .map(|l| l.trim().to_string())
        .unwrap_or_default();

    if let Some(f) = flavor {
        let (release, suffix) = match match_banner(&combined, f) {
            Some((r, s)) => (Some(r), s),
            None => (None, String::new()),
        };
        return Ok(Slicer {
            path: path.to_path_buf(),
            banner,
            release,
            suffix,
            flavor: f,
        });
    }

    for &cand in ALL_FLAVORS {
        if let Some((r, s)) = match_banner(&combined, cand) {
            return Ok(Slicer {
                path: path.to_path_buf(),
                banner,
                release: Some(r),
                suffix: s,
                flavor: cand,
            });
        }
    }
    let inferred = infer_flavor_from_path(path)
        .or(fallback_flavor)
        .unwrap_or(SlicerFlavor::Prusa);
    Ok(Slicer {
        path: path.to_path_buf(),
        banner,
        release: None,
        suffix: String::new(),
        flavor: inferred,
    })
}

pub fn version_complaint(found: &Slicer) -> Option<VersionComplaint> {
    if found.flavor != SlicerFlavor::Prusa {
        if found.release.is_some() {
            return None;
        }
        if found.banner.is_empty() && cfg!(windows) {
            return None;
        }
        let said = if found.banner.is_empty() {
            "it printed nothing".to_string()
        } else {
            format!("it said '{}'", found.banner)
        };
        return Some(VersionComplaint {
            message: format!(
                "{} does not identify itself as {} ({said}).",
                found.path.display(),
                spec(found.flavor).name
            ),
            fatal: true,
        });
    }

    let Some(series) = found.series() else {
        let said = if found.banner.is_empty() {
            "it printed nothing".to_string()
        } else {
            format!("it said '{}'", found.banner)
        };
        let fname = found
            .path
            .file_name()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let hint = if cfg!(windows) && fname == "prusa-slicer.exe" {
            " On Windows, point --slicer-path at prusa-slicer-console.exe instead."
        } else {
            ""
        };
        return Some(VersionComplaint {
            message: format!(
                "{} does not identify itself as PrusaSlicer ({said}). vaseweld auto drives PrusaSlicer {}.{}x only.{hint}",
                found.path.display(),
                VERIFIED_SERIES.0,
                VERIFIED_SERIES.1
            ),
            fatal: true,
        });
    };

    if series >= REFACTORED_SERIES {
        return Some(VersionComplaint {
            message: format!(
                "PrusaSlicer {} rewrote its command line argument parsing (3.0.0-alpha11: \"The whole code for parsing and evaluating the command line arguments was completely refactored\"), so vaseweld auto is unverified there.",
                found.version()
            ),
            fatal: true,
        });
    }
    if series != VERIFIED_SERIES {
        let side = if series < VERIFIED_SERIES {
            "older than"
        } else {
            "newer than"
        };
        return Some(VersionComplaint {
            message: format!(
                "PrusaSlicer {} is {side} the {}.{}.x that vaseweld auto is verified against.",
                found.version(),
                VERIFIED_SERIES.0,
                VERIFIED_SERIES.1
            ),
            fatal: false,
        });
    }
    None
}

fn json_val_to_str(val: &Value) -> Option<String> {
    match val {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(if *b { "True" } else { "False" }.to_string()),
        Value::Number(n) => Some(n.to_string()),
        Value::Array(arr) => arr.first().and_then(json_val_to_str),
        Value::Object(_) => Some(val.to_string()),
    }
}

fn flatten_json_config(map: &serde_json::Map<String, Value>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for (k, v) in map {
        if let Some(s) = json_val_to_str(v) {
            out.insert(k.clone(), s);
        }
    }
    out
}

fn parse_kv_lines(text: &str, re: &Regex) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in text.lines() {
        if let Some(caps) = re.captures(line) {
            map.insert(caps[1].to_string(), caps[2].to_string());
        }
    }
    map
}

pub fn print_config(path: &Path) -> HashMap<String, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "3mf" {
        let Ok(file) = std::fs::File::open(path) else {
            return HashMap::new();
        };
        let Ok(mut archive) = ZipArchive::new(file) else {
            return HashMap::new();
        };
        let names: HashSet<String> = archive.file_names().map(ToOwned::to_owned).collect();
        if names.contains(PRINT_CONFIG) {
            if let Ok(mut entry) = archive.by_name(PRINT_CONFIG) {
                let mut raw = Vec::new();
                if entry.read_to_end(&mut raw).is_ok() {
                    let text = String::from_utf8_lossy(&raw);
                    return parse_kv_lines(&text, &PROJECT_SETTING);
                }
            }
            return HashMap::new();
        }
        if names.contains(ORCA_PROJECT_CONFIG) {
            return read_orca_project_config(path)
                .map(|m| flatten_json_config(&m))
                .unwrap_or_default();
        }
        return HashMap::new();
    }
    if ext == "json" {
        let Ok(text) = std::fs::read_to_string(path) else {
            return HashMap::new();
        };
        return match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(map)) => flatten_json_config(&map),
            _ => HashMap::new(),
        };
    }
    let Ok(bytes) = std::fs::read(path) else {
        return HashMap::new();
    };
    let text = String::from_utf8_lossy(&bytes);
    parse_kv_lines(&text, &INI_SETTING)
}

pub fn merged_config(source: &Path, load: &[PathBuf]) -> HashMap<String, String> {
    let is_3mf = source
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("3mf"));
    let mut cfg = if is_3mf {
        print_config(source)
    } else {
        HashMap::new()
    };
    for p in load {
        cfg.extend(print_config(p));
    }
    cfg
}

fn is_on(value: Option<&String>) -> bool {
    let norm = value
        .map(|s| s.trim().to_lowercase())
        .unwrap_or_else(|| "0".to_string());
    !matches!(norm.as_str(), "" | "0" | "false" | "nil")
}

pub fn supports_are_on(config: &HashMap<String, String>) -> bool {
    [
        "support_material",
        "support_material_enforce_layers",
        "enable_support",
        "enforce_support_layers",
    ]
    .iter()
    .any(|k| is_on(config.get(*k)))
}

pub fn dropped_supports(config: &HashMap<String, String>, flavor: SlicerFlavor) -> Option<String> {
    if !supports_are_on(config) {
        return None;
    }
    Some(format!(
        "this profile has support material on. {} refuses to slice spiral vase with supports at all, so the spiral pass is sliced without them. Supports also move the layer Zs, and the two passes have to agree on those, so this plate will probably be refused after both passes have run. Turn supports off, or pass a profile with --load that has.",
        spec(flavor).name
    ))
}

pub fn normal_overrides(config: &HashMap<String, String>) -> Vec<String> {
    let mut out: Vec<String> = NORMAL_OVERRIDES.iter().map(|s| (*s).to_string()).collect();
    for &(key, default) in VASE_CLOBBERED {
        let val = config
            .get(key)
            .filter(|v| !v.is_empty())
            .map(String::as_str)
            .unwrap_or(default);
        out.push(format!("--{}={val}", key.replace('_', "-")));
    }
    out
}

pub fn unrecoverable_vase(
    config: &HashMap<String, String>,
    flavor: SlicerFlavor,
) -> Option<String> {
    let matches_vase = if flavor == SlicerFlavor::Prusa {
        config.get("perimeters").map(String::as_str) == Some("1")
            && config.get("top_solid_layers").map(String::as_str) == Some("0")
            && matches!(
                config.get("fill_density").map(String::as_str),
                Some("0" | "0%")
            )
    } else {
        config.get("wall_loops").map(String::as_str) == Some("1")
            && config.get("top_shell_layers").map(String::as_str) == Some("0")
            && matches!(
                config.get("sparse_infill_density").map(String::as_str),
                Some("0" | "0%")
            )
    };
    if !matches_vase {
        return None;
    }
    Some(format!(
        "the settings coming in are the spiral vase set, one perimeter and no top layers or infill. A project saved with spiral vase switched on no longer records what it had before. The normal pass can only be sliced the way these read, which is a single wall with no infill. Untick Spiral Vase in {} and save the project again, or pass a normal profile with --load.",
        spec(flavor).name
    ))
}

pub fn parse_setting(item: &str, flavor: Option<SlicerFlavor>) -> Result<(String, String)> {
    let Some((raw_k, raw_v)) = item.split_once('=') else {
        return Err(Error::Slicer(format!(
            "--set {item}: expected KEY=VALUE, like --set layer_height=0.25"
        )));
    };
    let key = raw_k.trim().replace('-', "_").to_lowercase();
    let value = raw_v.trim().to_string();
    if key.is_empty() || value.is_empty() {
        return Err(Error::Slicer(format!(
            "--set {item}: expected KEY=VALUE, like --set layer_height=0.25"
        )));
    }
    let name = flavor.map(|f| spec(f).name).unwrap_or("slicer");
    if !SETTING_KEY.is_match(&key) {
        return Err(Error::Slicer(format!(
            "--set {item}: '{key}' is not a {name} setting name"
        )));
    }
    if let Some(f) = flavor {
        let owned = if f == SlicerFlavor::Prusa {
            PRUSA_OWNED
        } else {
            ORCA_OWNED
        };
        if owned.contains(&key.as_str()) {
            return Err(Error::Slicer(format!(
                "--set {item}: {key} is one of the settings the two passes have to own between them, because spiral vase mode and its companions are applied per pass. Set it in the profile, or in a --load config, rather than with --set."
            )));
        }
    }
    Ok((key, value))
}

pub fn partition_orca_loads(
    load: &[PathBuf],
) -> Result<(Vec<PathBuf>, Vec<PathBuf>, Vec<PathBuf>)> {
    let mut machines = Vec::new();
    let mut processes = Vec::new();
    let mut filaments = Vec::new();
    for p in load {
        let text = std::fs::read_to_string(p).map_err(|e| {
            Error::Slicer(format!(
                "{}: OrcaSlicer/BambuStudio --load expects a JSON profile ({e})",
                p.display()
            ))
        })?;
        let val: Value = serde_json::from_str(&text).map_err(|e| {
            Error::Slicer(format!(
                "{}: OrcaSlicer/BambuStudio --load expects a JSON profile ({e})",
                p.display()
            ))
        })?;
        let Value::Object(map) = val else {
            return Err(Error::Slicer(format!(
                "{}: expected a JSON object in profile",
                p.display()
            )));
        };
        let kind = map
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_lowercase();
        if kind == "filament"
            || (kind.is_empty()
                && (map.contains_key("filament_settings_id") || map.contains_key("filament_type")))
        {
            filaments.push(p.clone());
        } else if kind == "machine"
            || (kind.is_empty()
                && (map.contains_key("printer_model") || map.contains_key("machine_start_gcode")))
        {
            machines.push(p.clone());
        } else {
            processes.push(p.clone());
        }
    }
    Ok((machines, processes, filaments))
}

fn write_patched_json(
    src_json: Option<&Path>,
    dst_json: &Path,
    label: &str,
    overrides: &BTreeMap<String, String>,
) -> Result<PathBuf> {
    let mut map = match src_json {
        Some(p) => {
            let text = std::fs::read_to_string(p)
                .map_err(|e| Error::Slicer(format!("{}: cannot read ({e})", p.display())))?;
            match serde_json::from_str::<Value>(&text) {
                Ok(Value::Object(m)) => m,
                _ => {
                    return Err(Error::Slicer(format!(
                        "{}: expected a JSON object in profile",
                        p.display()
                    )));
                }
            }
        }
        None => {
            let mut m = serde_json::Map::new();
            m.insert("type".into(), Value::String("process".into()));
            m.insert("from".into(), Value::String("User".into()));
            m.insert("name".into(), Value::String(format!("vaseweld_{label}")));
            m
        }
    };
    for (k, v) in overrides {
        match map.get(k) {
            Some(Value::Array(existing)) => {
                let len = existing.len().max(1);
                map.insert(k.clone(), Value::Array(vec![Value::String(v.clone()); len]));
            }
            _ => {
                map.insert(k.clone(), Value::String(v.clone()));
            }
        }
    }
    let payload = format_json_pretty_sorted(&Value::Object(map))?;
    std::fs::write(dst_json, payload)
        .map_err(|e| Error::Slicer(format!("{}: cannot write ({e})", dst_json.display())))?;
    Ok(dst_json.to_path_buf())
}

pub fn stage_orca_pass(
    source: &Path,
    stagedir: &Path,
    label: &str,
    overrides: &BTreeMap<String, String>,
    load: &[PathBuf],
) -> Result<(PathBuf, Vec<PathBuf>, Vec<PathBuf>)> {
    let (machines, processes, filaments) = if load.is_empty() {
        (Vec::new(), Vec::new(), Vec::new())
    } else {
        partition_orca_loads(load)?
    };
    let stem = source
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "plate".to_string());
    let is_3mf = source
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("3mf"));

    if is_3mf {
        let staged_3mf = stagedir.join(format!("{stem}-{label}.3mf"));
        patch_orca_project_3mf(source, &staged_3mf, overrides)?;
        let mut settings_files = machines;
        if let Some((last_proc, rest)) = processes.split_last() {
            settings_files.extend_from_slice(rest);
            let patched = write_patched_json(
                Some(last_proc),
                &stagedir.join(format!("{stem}-{label}-process.json")),
                label,
                overrides,
            )?;
            settings_files.push(patched);
        }
        return Ok((staged_3mf, settings_files, filaments));
    }

    let mut settings_files = machines;
    let last_proc = processes.split_last().map(|(last, rest)| {
        settings_files.extend_from_slice(rest);
        last.as_path()
    });
    let patched = write_patched_json(
        last_proc,
        &stagedir.join(format!("{stem}-{label}-process.json")),
        label,
        overrides,
    )?;
    settings_files.push(patched);
    Ok((source.to_path_buf(), settings_files, filaments))
}

pub fn slicer_argv(
    found: &Slicer,
    source: &Path,
    destination: &Path,
    overrides: &[String],
    load: &[PathBuf],
    settings: &[String],
) -> Vec<String> {
    let mut argv = vec![
        found.path.to_string_lossy().to_string(),
        "--export-gcode".to_string(),
    ];
    for cfg in load {
        argv.push("--load".to_string());
        argv.push(cfg.to_string_lossy().to_string());
    }
    argv.extend_from_slice(overrides);
    argv.extend_from_slice(settings);
    argv.push("--output".to_string());
    argv.push(destination.to_string_lossy().to_string());
    argv.push(source.to_string_lossy().to_string());
    argv
}

pub fn orca_slicer_argv(
    found: &Slicer,
    source: &Path,
    destination: &Path,
    plate: u32,
    settings_files: &[PathBuf],
    filament_files: &[PathBuf],
) -> Vec<String> {
    let mut argv = vec![
        found.path.to_string_lossy().to_string(),
        "--slice".to_string(),
        plate.to_string(),
    ];
    if !settings_files.is_empty() {
        argv.push("--load-settings".to_string());
        argv.push(
            settings_files
                .iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect::<Vec<_>>()
                .join(";"),
        );
    }
    if !filament_files.is_empty() {
        argv.push("--load-filaments".to_string());
        argv.push(
            filament_files
                .iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect::<Vec<_>>()
                .join(";"),
        );
    }
    argv.push("--export-3mf".to_string());
    argv.push(destination.to_string_lossy().to_string());
    argv.push(source.to_string_lossy().to_string());
    argv
}

pub fn quoted(argv: &[String]) -> String {
    argv.iter()
        .map(|arg| {
            if arg.is_empty() || arg.contains([' ', '\t', '"', '\'']) {
                format!("\"{}\"", arg.replace('"', "\\\""))
            } else {
                arg.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn last_meaningful_line(text: &str) -> String {
    for line in text.lines().rev() {
        let trimmed = line.trim();
        if !trimmed.is_empty() && !PROGRESS_LINE.is_match(trimmed) {
            return trimmed.to_string();
        }
    }
    String::new()
}

fn execute_slice(
    found: &Slicer,
    source: &Path,
    destination: &Path,
    argv: &[String],
    timeout_s: Option<f64>,
    echo: Option<&mut dyn Write>,
) -> Result<PathBuf> {
    let mut echo_opt = echo;
    if let Some(ref mut w) = echo_opt {
        let _ = writeln!(w, "  $ {}", quoted(argv));
    }
    if destination.exists() {
        std::fs::remove_file(destination).map_err(|e| {
            Error::Slicer(format!(
                "{}: cannot replace it ({e})",
                destination.display()
            ))
        })?;
    }
    let name = spec(found.flavor).name;
    let done = capture(argv, timeout_s).map_err(|e| match e {
        CaptureErr::Timeout => Error::Slicer(format!(
            "{name} did not finish within {}s. Raise --slicer-timeout, or slice by hand and use `vaseweld weld`.",
            timeout_s.unwrap_or(0.0)
        )),
        CaptureErr::InvalidTimeout(s) => Error::Slicer(format!("invalid slicer timeout {s}s")),
        CaptureErr::Io(err) => {
            Error::Slicer(format!("{}: cannot run it ({err})", found.path.display()))
        }
    })?;

    if let Some(ref mut w) = echo_opt {
        for stream in [&done.stdout, &done.stderr] {
            for line in stream.lines() {
                if !line.trim().is_empty() {
                    let _ = writeln!(w, "  {}", line.trim_end());
                }
            }
        }
    }

    if done.code != 0 || !destination.is_file() {
        let detail = {
            let e = last_meaningful_line(&done.stderr);
            if e.is_empty() {
                last_meaningful_line(&done.stdout)
            } else {
                e
            }
        };
        let status = if done.code != 0 {
            "failed"
        } else {
            "produced no G-code"
        };
        let src_name = source
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| source.display().to_string());
        let head = format!("{name} {status} for {src_name} (exit {})", done.code);
        return Err(Error::Slicer(if detail.is_empty() {
            format!(
                "{head}. It printed nothing; run {} on the file by hand to see why.",
                found.path.display()
            )
        } else {
            format!("{head}: {detail}")
        }));
    }
    Ok(destination.to_path_buf())
}

#[allow(clippy::too_many_arguments)]
pub fn run_slice(
    found: &Slicer,
    source: &Path,
    destination: &Path,
    overrides: &[String],
    load: &[PathBuf],
    settings: &[String],
    timeout_s: Option<f64>,
    echo: Option<&mut dyn Write>,
) -> Result<PathBuf> {
    let argv = slicer_argv(found, source, destination, overrides, load, settings);
    execute_slice(found, source, destination, &argv, timeout_s, echo)
}

#[allow(clippy::too_many_arguments)]
pub fn run_orca_slice(
    found: &Slicer,
    source: &Path,
    destination: &Path,
    plate: u32,
    settings_files: &[PathBuf],
    filament_files: &[PathBuf],
    timeout_s: Option<f64>,
    echo: Option<&mut dyn Write>,
) -> Result<PathBuf> {
    let argv = orca_slicer_argv(
        found,
        source,
        destination,
        plate,
        settings_files,
        filament_files,
    );
    execute_slice(found, source, destination, &argv, timeout_s, echo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_rejects_huge_and_invalid_timeouts_without_panicking() {
        let argv = vec!["nonexistent-binary-for-timeout-check".to_string()];
        for bad in [1e100, f64::MAX, f64::INFINITY, f64::NAN, -1.0] {
            let err = capture(&argv, Some(bad));
            assert!(
                matches!(err, Err(CaptureErr::InvalidTimeout(_))),
                "expected InvalidTimeout for {bad}"
            );
        }
    }
}
