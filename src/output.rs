//! Machine-readable output: every `--json` line goes through [`emit`].
//!
//! Each line is one compact JSON object whose first key is `"schema": 1`.
//! Field names and enum spellings here are a public contract (README); the
//! insta snapshots in this module pin them.

use ffdash::engine::{self, JobStatus, VideoJob};
use serde::Serialize;
use std::io::Write;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

pub const SCHEMA: u32 = 1;

static STDOUT_GONE: AtomicBool = AtomicBool::new(false);

#[derive(Serialize)]
struct Doc<'a, T: Serialize> {
    schema: u32,
    #[serde(flatten)]
    body: &'a T,
}

/// Serialize `{schema, ..body}` as one line on stdout and flush.
///
/// A write error (e.g. the reader went away) is logged once and further
/// output is dropped; it never panics and never changes the exit code.
pub fn emit<T: Serialize>(body: &T) {
    if let Some(line) = to_line(body) {
        print_line(&line);
    }
}

/// The `{schema, ..body}` line `emit` would print (no newline); `None` (and a
/// log line) if serialization fails.
pub fn to_line<T: Serialize>(body: &T) -> Option<String> {
    match serde_json::to_string(&Doc {
        schema: SCHEMA,
        body,
    }) {
        Ok(line) => Some(line),
        Err(e) => {
            let _ = engine::write_debug_log(&format!("[json] serialization failed: {}", e));
            None
        }
    }
}

/// Print one already-serialized line on stdout and flush (see [`emit`]).
pub fn print_line(line: &str) {
    if STDOUT_GONE.load(Ordering::Relaxed) {
        return;
    }
    let mut out = std::io::stdout().lock();
    if let Err(e) = writeln!(out, "{}", line).and_then(|_| out.flush()) {
        if !STDOUT_GONE.swap(true, Ordering::Relaxed) {
            let _ = engine::write_debug_log(&format!(
                "[json] stdout write failed, dropping further output: {}",
                e
            ));
        }
    }
}

/// Contract spelling of a job status (never the Rust variant name).
pub fn status_str(status: &JobStatus) -> &'static str {
    match status {
        JobStatus::Pending => "pending",
        JobStatus::Calibrating => "calibrating",
        JobStatus::Running => "running",
        JobStatus::Done => "done",
        JobStatus::Failed => "failed",
        JobStatus::Skipped => "skipped",
    }
}

/// Program + arguments of `cmd` (lossy UTF-8).
pub fn argv(cmd: &Command) -> Vec<String> {
    std::iter::once(cmd.get_program())
        .chain(cmd.get_args())
        .map(|s| s.to_string_lossy().into_owned())
        .collect()
}

/// A POSIX-shell-quoted rendering of `argv` that `shlex::split` round-trips.
pub fn shell_line(argv: &[String]) -> String {
    shlex::try_join(argv.iter().map(String::as_str)).unwrap_or_else(|_| format!("{:?}", argv))
}

fn lossy(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

fn skip_detail(job: &VideoJob) -> Option<String> {
    match job.status {
        JobStatus::Skipped => job.last_error.clone(),
        _ => None,
    }
}

/// One `scan --json` line.
#[derive(Serialize)]
pub struct JobView {
    job_id: String,
    input: String,
    output: String,
    profile: String,
    status: &'static str,
    skip_reason: Option<&'static str>,
    skip_detail: Option<String>,
    duration_s: Option<f64>,
    input_bytes: Option<u64>,
}

impl JobView {
    pub fn new(job: &VideoJob) -> Self {
        Self {
            job_id: job.id.to_string(),
            input: lossy(&job.input_path),
            output: lossy(&job.output_path),
            profile: job.profile.clone(),
            status: status_str(&job.status),
            skip_reason: engine::skip_reason(job),
            skip_detail: skip_detail(job),
            duration_s: job.duration_s.filter(|d| d.is_finite()),
            input_bytes: std::fs::metadata(&job.input_path).ok().map(|m| m.len()),
        }
    }
}

/// One `dry-run --json` line.
#[derive(Serialize)]
pub struct DryRunView {
    job_id: String,
    input: String,
    output: String,
    profile: String,
    status: &'static str,
    skip_reason: Option<&'static str>,
    encoder: Option<String>,
    commands: Vec<Vec<String>>,
    vmaf_calibration: bool,
}

impl DryRunView {
    /// `commands` is empty for a skipped job.
    pub fn new(job: &VideoJob, commands: Vec<Vec<String>>, vmaf_calibration: bool) -> Self {
        let encoder = commands.last().and_then(|argv| {
            argv.iter()
                .rposition(|a| a == "-c:v")
                .and_then(|i| argv.get(i + 1))
                .cloned()
        });
        Self {
            job_id: job.id.to_string(),
            input: lossy(&job.input_path),
            output: lossy(&job.output_path),
            profile: job.profile.clone(),
            status: status_str(&job.status),
            skip_reason: engine::skip_reason(job),
            encoder,
            commands,
            vmaf_calibration,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixed_job(status: JobStatus) -> VideoJob {
        let mut job = VideoJob::new(
            PathBuf::from("/media/in.mp4"),
            PathBuf::from("/media/in.webm"),
            "vp9-good".to_string(),
        );
        job.id = uuid::Uuid::nil();
        job.status = status;
        job.duration_s = Some(12.5);
        job
    }

    /// The exact line `emit` would print (key order included).
    fn line<T: Serialize>(body: &T) -> String {
        serde_json::to_string(&Doc {
            schema: SCHEMA,
            body,
        })
        .unwrap()
    }

    fn argv_of(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn job_view_pending_snapshot() {
        insta::assert_snapshot!(line(&JobView::new(&fixed_job(JobStatus::Pending))));
    }

    #[test]
    fn job_view_skipped_snapshot() {
        let mut job = fixed_job(JobStatus::Skipped);
        job.last_error = Some("Already VP9 encoded".to_string());
        insta::assert_snapshot!(line(&JobView::new(&job)));
    }

    #[test]
    fn dry_run_view_one_pass_snapshot() {
        let cmds = vec![argv_of(&[
            "ffmpeg",
            "-i",
            "/media/in.mp4",
            "-c:v",
            "libvpx-vp9",
            "/media/in.webm",
        ])];
        insta::assert_snapshot!(line(&DryRunView::new(
            &fixed_job(JobStatus::Pending),
            cmds,
            false
        )));
    }

    #[test]
    fn dry_run_view_two_pass_snapshot() {
        let cmds = vec![
            argv_of(&[
                "ffmpeg",
                "-i",
                "/media/in.mp4",
                "-c:v",
                "libvpx-vp9",
                "-pass",
                "1",
                "/dev/null",
            ]),
            argv_of(&[
                "ffmpeg",
                "-i",
                "/media/in.mp4",
                "-c:v",
                "libvpx-vp9",
                "-pass",
                "2",
                "/media/in.webm",
            ]),
        ];
        insta::assert_snapshot!(line(&DryRunView::new(
            &fixed_job(JobStatus::Pending),
            cmds,
            true
        )));
    }

    #[test]
    fn dry_run_view_skipped_has_no_commands_or_encoder() {
        let view: serde_json::Value = serde_json::from_str(&line(&DryRunView::new(
            &fixed_job(JobStatus::Skipped),
            vec![],
            false,
        )))
        .unwrap();
        assert_eq!(view["commands"], serde_json::json!([]));
        assert_eq!(view["encoder"], serde_json::Value::Null);
        assert_eq!(view["skip_reason"], "output_exists");
    }

    #[test]
    fn status_str_covers_every_status() {
        for (status, want) in [
            (JobStatus::Pending, "pending"),
            (JobStatus::Calibrating, "calibrating"),
            (JobStatus::Running, "running"),
            (JobStatus::Done, "done"),
            (JobStatus::Failed, "failed"),
            (JobStatus::Skipped, "skipped"),
        ] {
            assert_eq!(status_str(&status), want);
        }
    }

    #[test]
    fn shell_line_round_trips_through_shlex() {
        let argv = argv_of(&[
            "ffmpeg",
            "-i",
            "/media/my movie.mp4",
            "-metadata",
            "title=it's \"quoted\"",
            "-vf",
            "scale=$W:*",
            "",
            "plain",
        ]);
        let line = shell_line(&argv);
        assert_eq!(shlex::split(&line).unwrap(), argv, "{line}");
    }

    #[test]
    fn argv_includes_program_first() {
        let mut cmd = Command::new("ffmpeg");
        cmd.arg("-i").arg("a b.mp4");
        assert_eq!(argv(&cmd), argv_of(&["ffmpeg", "-i", "a b.mp4"]));
    }
}
