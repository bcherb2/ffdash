//! Single-instance lock for a headless run over one tree, and the startup
//! janitor for crash-leftover temp outputs.
//!
//! The lock is `flock(LOCK_EX | LOCK_NB)` on `<dir>/.ffdash.lock`, released
//! when the [`RunLock`] (its fd) is dropped. The file is never unlinked:
//! unlinking a flock file races with a concurrent opener. On non-unix
//! platforms [`acquire`] returns an unlocked handle ([`LOCKING_SUPPORTED`]).
//! NFS/SMB flock semantics are not relied on or handled.

use super::ffmpeg_cmd::TEMP_OUTPUT_PREFIX;
use super::log::write_debug_log;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use walkdir::WalkDir;

/// Name of the lock file inside the locked directory.
pub const LOCK_FILE: &str = ".ffdash.lock";

/// Temp outputs younger than this are assumed to belong to a live encode.
pub const JANITOR_MIN_AGE: Duration = Duration::from_secs(60 * 60);

/// Whether [`acquire`] really excludes other processes on this platform.
pub const LOCKING_SUPPORTED: bool = cfg!(unix);

/// A held run lock; dropping it releases the lock.
#[derive(Debug)]
pub struct RunLock {
    _file: File,
    path: PathBuf,
}

impl RunLock {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[derive(Debug)]
pub enum LockError {
    /// Another process holds the lock; `holder` is its recorded pid, if any.
    Held {
        path: PathBuf,
        holder: Option<String>,
    },
    Io(io::Error),
}

impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LockError::Held { path, holder } => write!(
                f,
                "another ffdash run holds {} (pid {})",
                path.display(),
                holder.as_deref().unwrap_or("unknown")
            ),
            LockError::Io(e) => write!(f, "{}", e),
        }
    }
}

/// Take the run lock on `dir` without blocking.
pub fn acquire(dir: &Path) -> Result<RunLock, LockError> {
    let path = dir.join(LOCK_FILE);
    #[allow(clippy::suspicious_open_options)] // never truncate: the holder's pid lives there
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .open(&path)
        .map_err(LockError::Io)?;
    lock_file(file, path)
}

#[cfg(unix)]
fn lock_file(mut file: File, path: PathBuf) -> Result<RunLock, LockError> {
    use std::io::{Read, Seek, Write};
    use std::os::unix::io::AsRawFd;

    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::WouldBlock {
            return Err(LockError::Io(err));
        }
        let mut contents = String::new();
        let _ = file.read_to_string(&mut contents);
        let holder = contents
            .lines()
            .find_map(|l| l.strip_prefix("pid="))
            .map(str::to_string);
        return Err(LockError::Held { path, holder });
    }

    // Best-effort holder record for whoever finds the lock taken.
    let started = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let _ = file.set_len(0).and_then(|_| file.rewind()).and_then(|_| {
        write!(file, "pid={}\nstarted={}\n", std::process::id(), started)?;
        file.flush()
    });
    Ok(RunLock { _file: file, path })
}

#[cfg(not(unix))]
fn lock_file(file: File, path: PathBuf) -> Result<RunLock, LockError> {
    Ok(RunLock { _file: file, path })
}

/// Remove stale temp outputs: regular files (symlinks excluded) named
/// `.ffdash_tmp_*`, modified at least `min_age` ago, anywhere under `root`
/// (links not followed) and directly inside `extra`. Call only while holding
/// the run lock. Returns the removed paths; every removal or failure is logged.
pub fn janitor(root: &Path, extra: Option<&Path>, min_age: Duration) -> Vec<PathBuf> {
    let cutoff = SystemTime::now().checked_sub(min_age);
    let walks =
        std::iter::once(WalkDir::new(root)).chain(extra.map(|d| WalkDir::new(d).max_depth(1)));
    let mut removed = Vec::new();
    for entry in walks.flat_map(|w| w.follow_links(false).into_iter().filter_map(|e| e.ok())) {
        let is_temp = entry
            .file_name()
            .to_str()
            .is_some_and(|n| n.starts_with(TEMP_OUTPUT_PREFIX));
        if !is_temp || !entry.file_type().is_file() {
            continue;
        }
        let mtime = entry.metadata().ok().and_then(|m| m.modified().ok());
        let old_enough = matches!((mtime, cutoff), (Some(m), Some(c)) if m <= c);
        if !old_enough || removed.iter().any(|p| p == entry.path()) {
            continue;
        }
        match std::fs::remove_file(entry.path()) {
            Ok(()) => {
                let _ = write_debug_log(&format!(
                    "[janitor] removed stale temp output {}",
                    entry.path().display()
                ));
                removed.push(entry.path().to_path_buf());
            }
            Err(e) => {
                let _ = write_debug_log(&format!(
                    "[janitor] failed to remove {}: {}",
                    entry.path().display(),
                    e
                ));
            }
        }
    }
    removed
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn touch(path: &Path, age: Duration) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let file = File::create(path).unwrap();
        file.set_modified(SystemTime::now() - age).unwrap();
    }

    #[test]
    fn second_acquire_reports_the_holder_pid() {
        let dir = tempfile::TempDir::new().unwrap();

        let first = acquire(dir.path()).unwrap();
        match acquire(dir.path()) {
            Err(LockError::Held { path, holder }) => {
                assert_eq!(path, dir.path().join(LOCK_FILE));
                assert_eq!(holder, Some(std::process::id().to_string()));
            }
            other => panic!("expected Held, got {other:?}"),
        }

        drop(first);
        // A child forked by a concurrent test shares the open file description
        // until it execs (O_CLOEXEC), so the release can lag for a moment.
        let mut again = acquire(dir.path());
        for _ in 0..100 {
            if again.is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
            again = acquire(dir.path());
        }
        let again = again.unwrap();
        assert_eq!(again.path(), dir.path().join(LOCK_FILE));
        assert!(dir.path().join(LOCK_FILE).exists());
    }

    #[test]
    fn janitor_removes_only_old_regular_temp_files() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path().join("root");
        let extra = dir.path().join("extra");
        let old = Duration::from_secs(2 * 60 * 60);
        let fresh = Duration::from_secs(60);

        touch(&root.join(".ffdash_tmp_a.webm"), old);
        touch(&root.join(".ffdash_tmp_b.webm"), fresh);
        touch(&root.join(".ffdash_tmpc.webm"), old);
        touch(&root.join("x.webm"), old);
        touch(&root.join("sub/.ffdash_tmp_nested.mkv"), old);
        std::fs::create_dir_all(root.join(".ffdash_tmp_dir")).unwrap();
        touch(&dir.path().join("outside.webm"), old);
        std::os::unix::fs::symlink(
            dir.path().join("outside.webm"),
            root.join(".ffdash_tmp_link"),
        )
        .unwrap();
        touch(&extra.join(".ffdash_tmp_out.webm"), old);
        touch(&extra.join("deep/.ffdash_tmp_deep.webm"), old);

        let mut removed = janitor(&root, Some(&extra), JANITOR_MIN_AGE);
        removed.sort();

        let mut want = vec![
            extra.join(".ffdash_tmp_out.webm"),
            root.join(".ffdash_tmp_a.webm"),
            root.join("sub/.ffdash_tmp_nested.mkv"),
        ];
        want.sort();
        assert_eq!(removed, want);
        for kept in [
            root.join(".ffdash_tmp_b.webm"),
            root.join(".ffdash_tmpc.webm"),
            root.join("x.webm"),
            root.join(".ffdash_tmp_dir"),
            dir.path().join("outside.webm"),
            extra.join("deep/.ffdash_tmp_deep.webm"),
        ] {
            assert!(kept.exists(), "{} was removed", kept.display());
        }
        assert!(root.join(".ffdash_tmp_link").symlink_metadata().is_ok());
    }
}
