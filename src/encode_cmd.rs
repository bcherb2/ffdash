//! `ffdash encode` / `encode-one`: a sequential headless run over the Pending
//! jobs of one tree. Continue-through-failures is the only policy.

use crate::app::{JobPlan, init_logging, job_root, plan_jobs, resolve_plan};
use crate::cli::JobArgs;
use crate::exit_code;
use ffdash::engine::core::log::JobScope;
use ffdash::engine::{self, JobStatus, VideoJob};
use std::path::Path;
use uuid::Uuid;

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

/// Run the batch and return the process exit code.
pub fn run(args: &JobArgs, limit: Option<u64>, log_dir: Option<&Path>) -> i32 {
    // Children are killed by the handler; we exit 128+sig once the encode unwinds.
    if let Err(e) = engine::signals::install(|_| {}) {
        eprintln!("Warning: could not install signal handler: {}", e);
    }
    let cfg = ffdash::config::Config::load().unwrap_or_default();
    let plan = match resolve_plan(args, &cfg) {
        Ok(plan) => plan,
        Err(e) => {
            eprintln!("Error: {}", e);
            return exit_code::USAGE;
        }
    };

    if let Err(e) = init_logging(log_dir) {
        eprintln!("Error: {}", e);
        return exit_code::FAILURE;
    }

    let root = job_root(args);
    let mut jobs = match plan_jobs(&root, &plan) {
        Ok(jobs) => jobs,
        Err(e) => {
            eprintln!("Error scanning directory: {:#}", e);
            return exit_code::FAILURE;
        }
    };

    let todo = select(&jobs, limit);
    if todo.is_empty() {
        if jobs.is_empty() {
            eprintln!("No video files found in {}", root.display());
        } else {
            eprintln!(
                "No pending jobs in {} ({} file(s) found, all skipped)",
                root.display(),
                jobs.len()
            );
        }
        return exit_code::NOTHING_TO_DO;
    }

    let mut failed = 0;
    for &idx in &todo {
        if engine::signals::received().is_some() {
            break;
        }
        if !run_job(&mut jobs[idx], &plan) {
            failed += 1;
        }
    }

    let signal = engine::signals::received();
    if let Some(sig) = signal {
        eprintln!("Interrupted by signal {}", sig);
    }
    final_exit(failed, signal)
}

/// Encode one job inside its log scope; true on success.
fn run_job(job: &mut VideoJob, plan: &JobPlan) -> bool {
    let _scope = enter_scope(job.id);
    let result = engine::encode_job_with_callback_and_profile(
        job,
        false,
        None,
        Some(&plan.profile),
        Some(engine::signals::registry().clone()),
        |_, _| {},
    );
    match result {
        Ok(()) => {
            println!("Encoded: {}", job.output_path.display());
            true
        }
        Err(_) if engine::signals::received().is_some() => false,
        Err(e) => {
            eprintln!("Encoding failed for {}: {:#}", job.input_path.display(), e);
            false
        }
    }
}

fn enter_scope(id: Uuid) -> Option<JobScope> {
    match JobScope::enter(id) {
        Ok((scope, _)) => Some(scope),
        Err(e) => {
            eprintln!("Warning: cannot open job log: {}", e);
            None
        }
    }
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

    #[test]
    fn final_exit_table() {
        assert_eq!(final_exit(0, None), 0);
        assert_eq!(final_exit(2, None), 1);
        assert_eq!(final_exit(0, Some(15)), 143);
        assert_eq!(final_exit(3, Some(1)), 129);
    }
}
