//! Crash-safe file writes.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Replace `path` with `bytes` so readers see either the old or the new
/// contents, never a truncated file: write a temp file in the same directory
/// (`.name.tmp.<pid>.<n>`), fsync it, rename it over `path`, then fsync the
/// directory (best effort). The temp file is removed on any error.
///
/// An existing file's permissions are kept. If `path` is a symlink, the file
/// it points to is replaced and the link is left alone; a dangling symlink is
/// an error rather than being silently turned into a regular file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let target = resolve_symlink(path)?;
    let dir = match target.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let name = target.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("not a file path: {}", path.display()),
        )
    })?;
    let existing_permissions = fs::metadata(&target).ok().map(|m| m.permissions());

    let (temp_path, mut file) = create_temp(dir, &name.to_string_lossy())?;
    let result = (|| {
        if let Some(permissions) = existing_permissions {
            file.set_permissions(permissions)?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp_path, &target)
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&temp_path);
        return Err(e);
    }

    // Persist the rename itself; not all platforms can open a directory.
    if let Ok(dir_handle) = File::open(dir) {
        let _ = dir_handle.sync_all();
    }
    Ok(())
}

/// Move `from` to `to` only if nothing exists at `to`. An occupied `to` of
/// any kind (file, directory, dangling symlink) is refused with
/// `ErrorKind::AlreadyExists` and both paths are left untouched.
///
/// Linux uses `renameat2(RENAME_NOREPLACE)`; where the filesystem or kernel
/// does not support it, and on other platforms, `hard_link` + unlink is used.
/// There is deliberately no check-then-rename fallback: if neither primitive
/// is available the error is returned.
pub fn rename_no_clobber(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        match renameat2_noreplace(from, to) {
            Err(e)
                if matches!(
                    e.raw_os_error(),
                    Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP)
                ) => {}
            result => return result,
        }
    }
    link_then_unlink(from, to)
}

#[cfg(target_os = "linux")]
fn renameat2_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let c_path = |p: &Path| {
        CString::new(p.as_os_str().as_bytes())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))
    };
    let (from_c, to_c) = (c_path(from)?, c_path(to)?);
    // SAFETY: both pointers are valid NUL-terminated strings for the call.
    let rc = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from_c.as_ptr(),
            libc::AT_FDCWD,
            to_c.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn link_then_unlink(from: &Path, to: &Path) -> io::Result<()> {
    fs::hard_link(from, to)?;
    if let Err(e) = fs::remove_file(from) {
        let _ = super::log::write_debug_log(&format!(
            "[publish] {} is published but the temp link {} could not be removed: {}\n",
            to.display(),
            from.display(),
            e
        ));
    }
    Ok(())
}

fn resolve_symlink(path: &Path) -> io::Result<PathBuf> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => fs::canonicalize(path).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("{} is a dangling symlink: {}", path.display(), e),
            )
        }),
        _ => Ok(path.to_path_buf()),
    }
}

fn create_temp(dir: &Path, name: &str) -> io::Result<(PathBuf, File)> {
    loop {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp_path = dir.join(format!(".{}.tmp.{}.{}", name, std::process::id(), n));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(file) => return Ok((temp_path, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn leftovers(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".tmp."))
            .collect()
    }

    #[test]
    fn write_atomic_creates_and_replaces_without_leftovers() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("state.json");

        write_atomic(&path, b"first").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"first");
        write_atomic(&path, b"second, longer contents").unwrap();
        write_atomic(&path, b"third").unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"third");
        assert!(leftovers(dir.path()).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn write_atomic_preserves_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, b"old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();

        write_atomic(&path, b"new").unwrap();

        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }

    #[test]
    fn write_atomic_onto_directory_fails_without_leftovers() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("occupied");
        fs::create_dir(&path).unwrap();

        assert!(write_atomic(&path, b"x").is_err());
        assert!(path.is_dir());
        assert!(leftovers(dir.path()).is_empty());
    }

    /// Exercise a no-clobber move implementation against the shared contract.
    fn check_no_clobber(rename: fn(&Path, &Path) -> io::Result<()>) {
        let dir = TempDir::new().unwrap();
        let from = dir.path().join(".ffdash_tmp_out.webm");
        let to = dir.path().join("out.webm");

        // Absent target: content moves.
        fs::write(&from, b"encoded").unwrap();
        rename(&from, &to).unwrap();
        assert_eq!(fs::read(&to).unwrap(), b"encoded");
        assert!(!from.exists());

        // Present target: refused, target and source untouched.
        fs::write(&from, b"second encode").unwrap();
        let err = rename(&from, &to).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&to).unwrap(), b"encoded");
        assert_eq!(fs::read(&from).unwrap(), b"second encode");

        // Dangling symlink target: still occupied, still refused.
        #[cfg(unix)]
        {
            let link = dir.path().join("dangling.webm");
            std::os::unix::fs::symlink(dir.path().join("gone"), &link).unwrap();
            let err = rename(&from, &link).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
            assert!(
                fs::symlink_metadata(&link)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert!(from.exists());
        }
    }

    #[test]
    fn rename_no_clobber_contract() {
        check_no_clobber(rename_no_clobber);
    }

    #[test]
    fn link_then_unlink_contract() {
        check_no_clobber(link_then_unlink);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn renameat2_noreplace_contract() {
        check_no_clobber(renameat2_noreplace);
    }

    #[test]
    fn write_atomic_missing_parent_fails() {
        let dir = TempDir::new().unwrap();
        assert!(write_atomic(&dir.path().join("missing/state.json"), b"x").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn write_atomic_writes_through_symlink_and_rejects_dangling() {
        let dir = TempDir::new().unwrap();
        let real = dir.path().join("real.json");
        let link = dir.path().join("link.json");
        fs::write(&real, b"old").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();

        write_atomic(&link, b"new").unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(&real).unwrap(), b"new");

        let dangling = dir.path().join("dangling.json");
        std::os::unix::fs::symlink(dir.path().join("gone.json"), &dangling).unwrap();
        assert!(write_atomic(&dangling, b"x").is_err());
        assert!(
            fs::symlink_metadata(&dangling)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }
}
