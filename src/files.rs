use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use tempfile::Builder;

use crate::error::{Error, Result};

/// Follow an existing symlink without failing when the target does not exist yet.
fn resolve_target(path: &Path) -> PathBuf {
    if let Ok(resolved) = fs::canonicalize(path) {
        return resolved;
    }
    if path.is_absolute() {
        return path.to_path_buf();
    }
    std::env::current_dir()
        .map(|cwd| cwd.join(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

pub fn atomic_write_via<F>(path: &Path, writer: F) -> Result<()>
where
    F: FnOnce(&Path) -> Result<()>,
{
    let target = resolve_target(path);
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let mut temp = Builder::new()
        .prefix(".vaseweld-")
        .tempfile_in(parent)
        .map_err(|e| Error::Gcode(format!("{}: cannot write ({e})", path.display())))?;
    temp.flush()
        .map_err(|e| Error::Gcode(format!("{}: cannot write ({e})", path.display())))?;
    let temp_path = temp.into_temp_path();

    writer(&temp_path)?;

    if let Ok(meta) = fs::metadata(&target) {
        let _ = fs::set_permissions(&temp_path, meta.permissions());
    }
    temp_path
        .persist(&target)
        .map_err(|e| Error::Gcode(format!("{}: cannot write ({})", path.display(), e.error)))?;
    Ok(())
}

pub fn atomic_write_bytes(path: &Path, data: &[u8]) -> Result<()> {
    atomic_write_via(path, |temp_path| {
        let mut f = fs::File::create(temp_path)
            .map_err(|e| Error::Gcode(format!("{}: cannot write ({e})", path.display())))?;
        f.write_all(data)
            .map_err(|e| Error::Gcode(format!("{}: cannot write ({e})", path.display())))?;
        Ok(())
    })
}

pub fn atomic_write_text(path: &Path, text: &str) -> Result<()> {
    atomic_write_bytes(path, text.as_bytes())
}

/// Format an IO error message matching Python's `exc.strerror or exc` concisely.
pub fn io_detail(err: &std::io::Error) -> String {
    err.to_string()
}

/// Compare two paths for identity, matching hard links and normalized canonical spellings.
pub fn same_file(left: &Path, right: &Path) -> bool {
    if let (Ok(lm), Ok(rm)) = (fs::metadata(left), fs::metadata(right)) {
        if let (Ok(l), Ok(r)) = (fs::canonicalize(left), fs::canonicalize(right)) {
            if l == r {
                return true;
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if lm.dev() == rm.dev() && lm.ino() == rm.ino() {
                return true;
            }
        }
        #[cfg(not(unix))]
        let _ = (lm, rm);
    }
    let norm = |p: &Path| {
        let abs = resolve_target(p);
        let s = abs.to_string_lossy().to_string();
        if cfg!(windows) {
            s.to_lowercase()
        } else {
            s
        }
    };
    norm(left) == norm(right)
}
