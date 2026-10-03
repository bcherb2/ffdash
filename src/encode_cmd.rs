//! `ffdash encode` / `encode-one`: a sequential headless run over the Pending
//! jobs of one tree, reporting through an NDJSON event stream (`--json`).
//!
//! Every event is built in both modes (hooks get the exact line on stdin);
//! only `--json` prints them. Hooks run synchronously. Continue-through-failures is the only policy.

use crate::app::{JobPlan, init_logging, job_root, plan_jobs, resolve_plan};
use crate::cli::JobArgs;
use crate::hooks::{self, Hooks};
use crate::{exit_code, output};
use ffdash::engine::core::log::{self, JobScope};
use ffdash::engine::core::run_lock::{self, LockError, RunLock};
use ffdash::engine::{self, JobStatus, VideoJob};
use serde::Serialize;
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Minimum spacing of `job_progress` events for one job (status changes
/// always emit).
const PROGRESS_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum Event {
    RunStarted {
        root: String,
        profile: String,
        total: usize,
        pending: usize,
        skipped: usize,
        limit: Option<u64>,
        log_dir: Option<String>,
        pid: u32,
        janitor_removed: Vec<String>,
    },
    JobSkipped {
        job_id: String,
        input: String,
        output: String,
        skip_reason: Option<&'static str>,
        skip_detail: Option<String>,
    },
    JobStarted {
        job_id: String,
        input: String,
        output: String,
        index: usize,
        of: usize,
    },
    JobProgress {
        job_id: String,
        status: &'static str,
        pct: f64,
        out_time_s: f64,
        speed: Option<f64>,
        fps: Option<f64>,
        eta_s: Option<f64>,
    },
    JobFinished {
        job_id: String,
        input: String,
        output: String,
        outcome: &'static str,
        error: Option<String>,
        elapsed_s: f64,
        input_bytes: Option<u64>,
        output_bytes: Option<u64>,
        log: Option<String>,
    },
    RunFinished {
        done: usize,
        failed: usize,
        cancelled: usize,
        skipped: usize,
        not_started: usize,
        exit_code: i32,
        elapsed_s: f64,
        error: Option<String>,
    },
}

#[derive(Serialize)]
struct Envelope<'a> {
    seq: u64,
    ts: String,
    run_id: String,
    #[serde(flatten)]
    event: &'a Event,
}

/// Numbers, stamps and (in `--json`) prints events.
struct Events {
    run_id: Uuid,
    seq: u64,
    json: bool,
    clock: fn() -> String,
}

fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

impl Events {
    fn new(run_id: Uuid, json: bool, clock: fn() -> String) -> Self {
        Self {
            run_id,
            seq: 0,
            json,
            clock,
        }
    }

    /// The event's exact line (without newline); printed in `--json` mode.
    fn emit(&mut self, event: Event) -> Option<String> {
        self.seq += 1;
        let line = output::to_line(&Envelope {
            seq: self.seq,
            ts: (self.clock)(),
            run_id: self.run_id.to_string(),
            event: &event,
        })?;
        if self.json {
            output::print_line(&line);
        }
        Some(line)
    }
}

fn lossy(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn file_len(path: &Path) -> Option<u64> {
    std::fs::metadata(path).ok().map(|m| m.len())
}

/// Emit a progress event on any status change, else at most once per interval.
fn should_emit(last: Option<&(Instant, JobStatus)>, now: Instant, status: &JobStatus) -> bool {
    match last {
        None => true,
        Some((at, last_status)) => {
            last_status != status || now.duration_since(*at) >= PROGRESS_INTERVAL
        }
    }
}

/// Naive remaining time from pass-scaled `pct`; unknown while calibrating or
/// below 1%.
fn eta_s(elapsed_s: f64, pct: f64, status: &JobStatus) -> Option<f64> {
    if *status == JobStatus::Calibrating || !(1.0..=100.0).contains(&pct) {
        return None;
    }
    Some(elapsed_s * (100.0 - pct) / pct)
}

/// Indices of the jobs to run, in order: the Pending ones, at most `limit`.
fn select(jobs: &[VideoJob], limit: Option<u64>) -> Vec<usize> {
    let limit = limit.map_or(usize::MAX, |l| usize::try_from(l).unwrap_or(usize::MAX));
    jobs.iter()
        .enumerate()
        .filter(|(_, j)| j.status == JobStatus::Pending)
        .map(|(i, _)| i)
        .take(limit)
        .collect()
}

fn final_exit(failed: usize, signal: Option<i32>) -> i32 {
    match signal {
        Some(sig) => engine::signals::exit_code(sig),
        None if failed > 0 => exit_code::FAILURE,
        None => exit_code::SUCCESS,
    }
}

#[derive(Default)]
struct Tally {
    done: usize,
    failed: usize,
    cancelled: usize,
    skipped: usize,
    not_started: usize,
}

impl Tally {
    /// Emit `run_finished`; on exits 0/1/3 also run the drained hook.
    fn finish(
        &self,
        events: &mut Events,
        hooks: &Hooks,
        exit_code: i32,
        started: Instant,
        error: Option<String>,
    ) {
        let line = events.emit(Event::RunFinished {
            done: self.done,
            failed: self.failed,
            cancelled: self.cancelled,
            skipped: self.skipped,
            not_started: self.not_started,
            exit_code,
            elapsed_s: started.elapsed().as_secs_f64(),
            error,
        });
        let drained = matches!(
            exit_code,
            exit_code::SUCCESS | exit_code::FAILURE | exit_code::NOTHING_TO_DO
        );
        if let (true, Some(argv), Some(line)) = (drained, &hooks.on_queue_drained, line) {
            hooks::run(argv, "run_finished", line.as_bytes(), hooks.timeout);
        }
    }
}

/// Lock the tree (the root dir, or a FILE's parent). If the lock file cannot
/// be created there for permission/read-only reasons, lock `--output-dir`
/// instead. `Err` is (exit code, `run_finished.error`).
fn take_lock(root: &Path, plan: &JobPlan) -> Result<RunLock, (i32, String)> {
    let dir = if root.is_file() {
        root.parent().unwrap_or(Path::new("."))
    } else {
        root
    };
    let fallback = plan.output_dir.as_deref().map(Path::new);
    let result = match (run_lock::acquire(dir), fallback) {
        (Err(LockError::Io(e)), Some(out))
            if matches!(
                e.kind(),
                io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
            ) =>
        {
            std::fs::create_dir_all(out)
                .map_err(LockError::Io)
                .and_then(|_| run_lock::acquire(out))
        }
        (result, _) => result,
    };
    match result {
        Ok(lock) => {
            if !run_lock::LOCKING_SUPPORTED {
                eprintln!("Warning: single-instance locking is not supported on this platform");
            }
            Ok(lock)
        }
        Err(e @ LockError::Held { .. }) => {
            eprintln!("Error: {}", e);
            Err((exit_code::LOCKED, "locked".to_string()))
        }
        Err(LockError::Io(e)) => {
            let msg = format!("cannot create lock in {}: {}", dir.display(), e);
            eprintln!("Error: {}", msg);
            Err((exit_code::FAILURE, msg))
        }
    }
}

/// Remove stale temp outputs under the root and `--output-dir` (unix only;
/// call with the lock held). Each removal is reported on stderr.
fn sweep(root: &Path, plan: &JobPlan) -> Vec<String> {
    if !run_lock::LOCKING_SUPPORTED {
        return Vec::new();
    }
    let extra = plan.output_dir.as_deref().map(Path::new);
    run_lock::janitor(root, extra, run_lock::JANITOR_MIN_AGE)
        .into_iter()
        .map(|p| {
            eprintln!("Removed stale temp output {}", p.display());
            lossy(&p)
        })
        .collect()
}

/// Run the batch and return the process exit code.
pub fn run(args: &JobArgs, limit: Option<u64>, log_dir: Option<&Path>, hooks: &Hooks) -> i32 {
    // Children are killed by the handler; we exit 128+sig once the encode unwinds.
    if let Err(e) = engine::signals::install(|_| {}) {
        eprintln!("Warning: could not install signal handler: {}", e);
    }
    let started = Instant::now();
    let cfg = ffdash::config::Config::load().unwrap_or_default();
    let plan = match resolve_plan(args, &cfg) {
        Ok(plan) => plan,
        Err(e) => {
            eprintln!("Error: {}", e);
            return exit_code::USAGE;
        }
    };
    let mut events = Events::new(Uuid::new_v4(), args.json, now_rfc3339);
    let mut tally = Tally::default();

    if let Err(e) = init_logging(log_dir) {
        eprintln!("Error: {}", e);
        tally.finish(&mut events, hooks, exit_code::FAILURE, started, Some(e));
        return exit_code::FAILURE;
    }

    let root = job_root(args);
    let _lock = match take_lock(&root, &plan) {
        Ok(lock) => lock,
        Err((code, error)) => {
            tally.finish(&mut events, hooks, code, started, Some(error));
            return code;
        }
    };
    let janitor_removed = sweep(&root, &plan);

    let mut jobs = match plan_jobs(&root, &plan) {
        Ok(jobs) => jobs,
        Err(e) => {
            eprintln!("Error scanning directory: {:#}", e);
            tally.finish(
                &mut events,
                hooks,
                exit_code::FAILURE,
                started,
                Some(format!("{:#}", e)),
            );
            return exit_code::FAILURE;
        }
    };

    let pending = jobs
        .iter()
        .filter(|j| j.status == JobStatus::Pending)
        .count();
    tally.skipped = jobs.len() - pending;
    events.emit(Event::RunStarted {
        root: lossy(&root),
        profile: plan.profile_name.clone(),
        total: jobs.len(),
        pending,
        skipped: tally.skipped,
        limit,
        log_dir: log::log_dir().map(lossy),
        pid: std::process::id(),
        janitor_removed,
    });
    for job in jobs.iter().filter(|j| j.status == JobStatus::Skipped) {
        events.emit(Event::JobSkipped {
            job_id: job.id.to_string(),
            input: lossy(&job.input_path),
            output: lossy(&job.output_path),
            skip_reason: engine::skip_reason(job),
            skip_detail: job.last_error.clone(),
        });
    }

    if pending == 0 {
        if jobs.is_empty() {
            eprintln!("No video files found in {}", root.display());
        } else {
            eprintln!(
                "No pending jobs in {} ({} file(s) found, all skipped)",
                root.display(),
                jobs.len()
            );
        }
        tally.finish(&mut events, hooks, exit_code::NOTHING_TO_DO, started, None);
        return exit_code::NOTHING_TO_DO;
    }

    let todo = select(&jobs, limit);
    let of = todo.len();
    tally.not_started = pending;
    for (i, &idx) in todo.iter().enumerate() {
        if engine::signals::received().is_some() {
            break;
        }
        tally.not_started -= 1;
        match run_job(
            &mut jobs[idx],
            i + 1,
            of,
            &plan,
            args.json,
            &mut events,
            hooks,
        ) {
            Outcome::Done => tally.done += 1,
            Outcome::Failed => tally.failed += 1,
            Outcome::Cancelled => tally.cancelled += 1,
        }
    }

    let signal = engine::signals::received();
    if let Some(sig) = signal {
        eprintln!("Interrupted by signal {}", sig);
    }
    let code = final_exit(tally.failed, signal);
    tally.finish(&mut events, hooks, code, started, None);
    code
}

enum Outcome {
    Done,
    Failed,
    Cancelled,
}

fn run_job(
    job: &mut VideoJob,
    index: usize,
    of: usize,
    plan: &JobPlan,
    json: bool,
    events: &mut Events,
    hooks: &Hooks,
) -> Outcome {
    let job_id = job.id.to_string();
    events.emit(Event::JobStarted {
        job_id: job_id.clone(),
        input: lossy(&job.input_path),
        output: lossy(&job.output_path),
        index,
        of,
    });
    let (scope, log_path) = match JobScope::enter(job.id) {
        Ok((scope, path)) => (Some(scope), Some(path)),
        Err(e) => {
            eprintln!("Warning: cannot open job log: {}", e);
            (None, None)
        }
    };

    let started = Instant::now();
    let mut last: Option<(Instant, JobStatus)> = None;
    let result = engine::encode_job_with_callback_and_profile(
        job,
        json,
        None,
        Some(&plan.profile),
        Some(engine::signals::registry().clone()),
        |job, _| {
            let status = match job.status {
                JobStatus::Calibrating => "calibrating",
                JobStatus::Running => "running",
                _ => return,
            };
            let now = Instant::now();
            if !should_emit(last.as_ref(), now, &job.status) {
                return;
            }
            last = Some((now, job.status.clone()));
            events.emit(Event::JobProgress {
                job_id: job_id.clone(),
                status,
                pct: job.progress_pct,
                out_time_s: job.out_time_s,
                speed: job.speed,
                fps: job.fps,
                eta_s: eta_s(
                    started.elapsed().as_secs_f64(),
                    job.progress_pct,
                    &job.status,
                ),
            });
        },
    );
    drop(scope);

    let (outcome, error) = match &result {
        Ok(()) => {
            if !json {
                println!("Encoded: {}", job.output_path.display());
            }
            (Outcome::Done, None)
        }
        Err(_) if engine::signals::received().is_some() => {
            (Outcome::Cancelled, Some("cancelled".to_string()))
        }
        Err(e) => {
            eprintln!("Encoding failed for {}: {:#}", job.input_path.display(), e);
            (
                Outcome::Failed,
                Some(job.last_error.clone().unwrap_or_else(|| format!("{:#}", e))),
            )
        }
    };
    let line = events.emit(Event::JobFinished {
        job_id,
        input: lossy(&job.input_path),
        output: lossy(&job.output_path),
        outcome: match outcome {
            Outcome::Done => "done",
            Outcome::Failed => "failed",
            Outcome::Cancelled => "cancelled",
        },
        error,
        elapsed_s: started.elapsed().as_secs_f64(),
        input_bytes: file_len(&job.input_path),
        output_bytes: match outcome {
            Outcome::Done => file_len(&job.output_path),
            _ => None,
        },
        log: log_path.as_deref().map(lossy),
    });
    if let (Some(argv), Some(line)) = (&hooks.on_job_done, line) {
        hooks::run(argv, "job_finished", line.as_bytes(), hooks.timeout);
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(name: &str, status: JobStatus) -> VideoJob {
        let mut job = VideoJob::new(
            format!("/in/{name}.mp4").into(),
            format!("/out/{name}.webm").into(),
            "vp9-good".to_string(),
        );
        job.status = status;
        job
    }

    #[test]
    fn select_skips_leading_and_trailing_skipped_jobs() {
        let jobs = vec![
            job("a", JobStatus::Skipped),
            job("b", JobStatus::Pending),
            job("c", JobStatus::Skipped),
        ];
        assert_eq!(select(&jobs, Some(1)), [1]);
        assert_eq!(select(&jobs, None), [1]);
    }

    #[test]
    fn select_none_when_all_skipped() {
        let jobs = vec![job("a", JobStatus::Skipped), job("b", JobStatus::Skipped)];
        assert!(select(&jobs, Some(1)).is_empty());
    }

    #[test]
    fn select_honours_limit_in_order() {
        let jobs = vec![
            job("a", JobStatus::Pending),
            job("b", JobStatus::Skipped),
            job("c", JobStatus::Pending),
            job("d", JobStatus::Pending),
        ];
        assert_eq!(select(&jobs, Some(2)), [0, 2]);
        assert_eq!(select(&jobs, None), [0, 2, 3]);
    }

    fn fixed_clock() -> String {
        "2026-01-02T03:04:05.678Z".to_string()
    }

    #[test]
    fn should_emit_on_status_change_or_after_interval() {
        let t0 = Instant::now();
        let last = (t0, JobStatus::Running);
        assert!(should_emit(None, t0, &JobStatus::Running));
        assert!(!should_emit(
            Some(&last),
            t0 + Duration::from_millis(500),
            &JobStatus::Running
        ));
        assert!(should_emit(
            Some(&last),
            t0 + Duration::from_millis(1000),
            &JobStatus::Running
        ));
        assert!(should_emit(
            Some(&(t0, JobStatus::Calibrating)),
            t0 + Duration::from_millis(10),
            &JobStatus::Running
        ));
    }

    #[test]
    fn eta_is_naive_and_null_when_unknown() {
        assert_eq!(eta_s(10.0, 0.5, &JobStatus::Running), None);
        assert_eq!(eta_s(10.0, 50.0, &JobStatus::Calibrating), None);
        assert_eq!(eta_s(10.0, 50.0, &JobStatus::Running), Some(10.0));
        assert_eq!(eta_s(30.0, 25.0, &JobStatus::Running), Some(90.0));
        assert_eq!(eta_s(10.0, 100.0, &JobStatus::Running), Some(0.0));
    }

    #[test]
    fn final_exit_table() {
        assert_eq!(final_exit(0, None), 0);
        assert_eq!(final_exit(2, None), 1);
        assert_eq!(final_exit(0, Some(15)), 143);
        assert_eq!(final_exit(3, Some(1)), 129);
    }

    #[test]
    fn event_lines_snapshot() {
        let mut events = Events::new(Uuid::nil(), false, fixed_clock);
        let job = "00000000-0000-0000-0000-000000000001".to_string();
        let lines: Vec<String> = [
            Event::RunStarted {
                root: "/media".into(),
                profile: "vp9-good".into(),
                total: 3,
                pending: 2,
                skipped: 1,
                limit: None,
                log_dir: Some("/logs".into()),
                pid: 4242,
                janitor_removed: vec!["/media/.ffdash_tmp_old.webm".into()],
            },
            Event::JobSkipped {
                job_id: job.clone(),
                input: "/media/c.mp4".into(),
                output: "/media/c.webm".into(),
                skip_reason: Some("output_exists"),
                skip_detail: None,
            },
            Event::JobStarted {
                job_id: job.clone(),
                input: "/media/a.mp4".into(),
                output: "/media/a.webm".into(),
                index: 1,
                of: 2,
            },
            Event::JobProgress {
                job_id: job.clone(),
                status: "running",
                pct: 50.0,
                out_time_s: 1.5,
                speed: Some(2.0),
                fps: Some(30.0),
                eta_s: Some(3.0),
            },
            Event::JobFinished {
                job_id: job.clone(),
                input: "/media/a.mp4".into(),
                output: "/media/a.webm".into(),
                outcome: "done",
                error: None,
                elapsed_s: 6.0,
                input_bytes: Some(1000),
                output_bytes: Some(500),
                log: Some("/logs/jobs/x.log".into()),
            },
            Event::RunFinished {
                done: 1,
                failed: 0,
                cancelled: 0,
                skipped: 1,
                not_started: 1,
                exit_code: 0,
                elapsed_s: 7.0,
                error: None,
            },
        ]
        .into_iter()
        .map(|e| events.emit(e).unwrap())
        .collect();
        insta::assert_snapshot!(lines.join("\n"));
    }
}
