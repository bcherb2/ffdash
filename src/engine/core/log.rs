//! Debug log.
//!
//! Until [`init`] is called (the TUI never calls it) every line goes to
//! `./ffdash.log` in the cwd. After `init(dir)` lines go to `dir/ffdash.log`;
//! while a [`JobScope`] is active they are tagged `[job <id8>]` and also
//! appended to `dir/jobs/<id>.log`, together with the job's raw ffmpeg stderr.
//! The scope is process-global (lines from stderr-reader and VMAF threads are
//! tagged too), which is correct because only the sequential headless runner
//! enters one.

use anyhow::Result;
use chrono::Local;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use uuid::Uuid;

static LOG_DIR: OnceLock<PathBuf> = OnceLock::new();
static JOB: Mutex<Option<JobLog>> = Mutex::new(None);

struct JobLog {
    id: Uuid,
    file: File,
}

/// Send the log to `dir` (creating `dir/jobs`) for the rest of the process.
/// Fails if the directory cannot be created or written; later calls after a
/// successful one are no-ops.
pub fn init(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir.join("jobs"))?;
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("ffdash.log"))?;
    let _ = LOG_DIR.set(dir.to_path_buf());
    Ok(())
}

/// Default headless log dir: `$XDG_STATE_HOME/ffdash/logs` (Linux falls back
/// to `~/.local/state`), else the platform's local data dir.
pub fn default_log_dir() -> Option<PathBuf> {
    dirs::state_dir()
        .or_else(dirs::data_local_dir)
        .map(|d| d.join("ffdash").join("logs"))
}

/// The directory passed to [`init`], if any.
pub fn log_dir() -> Option<&'static Path> {
    LOG_DIR.get().map(PathBuf::as_path)
}

/// Where [`write_debug_log`] appends right now.
pub fn main_log_path() -> PathBuf {
    match LOG_DIR.get() {
        Some(dir) => dir.join("ffdash.log"),
        None => std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("ffdash.log"),
    }
}

/// While alive, log lines are tagged with `id` and copied to `jobs/<id>.log`.
pub struct JobScope(());

impl JobScope {
    /// Open `jobs/<id>.log` (append) under the [`init`] dir, or the cwd's
    /// `jobs/` if `init` was never called. Returns the scope and the path.
    pub fn enter(id: Uuid) -> io::Result<(JobScope, PathBuf)> {
        let dir = LOG_DIR
            .get()
            .cloned()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("jobs");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{}.log", id));
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let mut slot = JOB.lock().unwrap_or_else(|p| p.into_inner());
        *slot = Some(JobLog { id, file });
        Ok((JobScope(()), path))
    }
}

impl Drop for JobScope {
    fn drop(&mut self) {
        let mut slot = JOB.lock().unwrap_or_else(|p| p.into_inner());
        *slot = None;
    }
}

/// Append `[ts] [job <id8>] msg` to `main` (untagged without a job) and, in a
/// job, `[ts] msg` to the job file.
fn write_line(main: &Path, job: Option<(&Uuid, &mut File)>, msg: &str) -> io::Result<()> {
    let timestamp = Local::now().format("%Y-%m-%d %H:%M:%S");
    let tag = job
        .as_ref()
        .map(|(id, _)| format!("[job {}] ", &id.simple().to_string()[..8]))
        .unwrap_or_default();
    let mut file = OpenOptions::new().create(true).append(true).open(main)?;
    writeln!(file, "[{}] {}{}", timestamp, tag, msg)?;
    if let Some((_, job_file)) = job {
        writeln!(job_file, "[{}] {}", timestamp, msg)?;
    }
    Ok(())
}

/// Append a timestamped line to the debug log (see the module docs for where).
pub fn write_debug_log(message: &str) -> Result<()> {
    let main = main_log_path();
    match JOB.lock() {
        Ok(mut slot) => {
            let job = slot.as_mut().map(|j| (&j.id, &mut j.file));
            write_line(&main, job, message)?;
        }
        Err(_) => write_line(&main, None, message)?,
    }
    Ok(())
}

/// Append `line` verbatim to the active job file; no-op outside a job.
pub(crate) fn job_raw(line: &str) {
    if let Ok(mut slot) = JOB.lock() {
        if let Some(job) = slot.as_mut() {
            let _ = writeln!(job.file, "{}", line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_line_outside_a_job_writes_one_untagged_line() {
        let dir = tempfile::TempDir::new().unwrap();
        let main = dir.path().join("ffdash.log");

        write_line(&main, None, "hello").unwrap();

        let text = std::fs::read_to_string(&main).unwrap();
        assert_eq!(text.lines().count(), 1);
        assert!(text.ends_with("] hello\n"), "{text}");
        assert!(!text.contains("[job "), "{text}");
    }

    #[test]
    fn write_line_in_a_job_tags_main_and_copies_to_job_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let main = dir.path().join("ffdash.log");
        let job_path = dir.path().join("job.log");
        let mut job_file = File::create(&job_path).unwrap();
        let id = Uuid::parse_str("0123abcd-0000-4000-8000-000000000000").unwrap();

        write_line(&main, Some((&id, &mut job_file)), "encoding").unwrap();

        let main_text = std::fs::read_to_string(&main).unwrap();
        assert!(
            main_text.ends_with("] [job 0123abcd] encoding\n"),
            "{main_text}"
        );
        let job_text = std::fs::read_to_string(&job_path).unwrap();
        assert!(job_text.ends_with("] encoding\n"), "{job_text}");
        assert!(!job_text.contains("[job "), "{job_text}");
    }
}
