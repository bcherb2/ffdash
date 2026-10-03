//! `encode` hooks: run a user command with one event line on stdin.
//!
//! The command is an argv (parsed with shell-like quoting by the CLI, never
//! run through a shell). Its stdout/stderr go to the main log, it is killed
//! after a timeout, and no outcome ever changes the run's exit code.

use ffdash::engine::{self, core::log};
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(50);

#[derive(Debug, PartialEq)]
pub enum HookOutcome {
    Ok,
    Exit(i32),
    TimedOut,
    Spawn(String),
}

/// The hooks configured for one run.
#[derive(Default)]
pub struct Hooks {
    pub on_job_done: Option<Vec<String>>,
    pub on_queue_drained: Option<Vec<String>>,
    pub timeout: Duration,
}

/// Log sink for the hook's stdout and stderr (null if the log can't be opened).
fn log_stdio() -> (Stdio, Stdio) {
    let open = || {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log::main_log_path())
    };
    match open().and_then(|f| Ok((f.try_clone()?, f))) {
        Ok((out, err)) => (out.into(), err.into()),
        Err(_) => (Stdio::null(), Stdio::null()),
    }
}

/// Run `argv` with `line` + `\n` on stdin, `FFDASH_EVENT=<event>` and
/// `FFDASH_SCHEMA=1` in its environment, for at most `timeout`.
pub fn run(argv: &[String], event: &str, line: &[u8], timeout: Duration) -> HookOutcome {
    let outcome = run_inner(argv, event, line, timeout);
    let desc = match &outcome {
        HookOutcome::Ok => "ok".to_string(),
        HookOutcome::Exit(code) => format!("exited with status {}", code),
        HookOutcome::TimedOut => format!("timed out after {}s and was killed", timeout.as_secs()),
        HookOutcome::Spawn(e) => format!("could not start: {}", e),
    };
    let msg = format!("[hook] {} {:?}: {}", event, argv, desc);
    let _ = engine::write_debug_log(&msg);
    if outcome != HookOutcome::Ok {
        eprintln!("Warning: {}", msg);
    }
    outcome
}

fn run_inner(argv: &[String], event: &str, line: &[u8], timeout: Duration) -> HookOutcome {
    let Some((program, args)) = argv.split_first() else {
        return HookOutcome::Spawn("empty command".to_string());
    };
    let (stdout, stderr) = log_stdio();
    let mut child = match Command::new(program)
        .args(args)
        .env("FFDASH_EVENT", event)
        .env("FFDASH_SCHEMA", crate::output::SCHEMA.to_string())
        .stdin(Stdio::piped())
        .stdout(stdout)
        .stderr(stderr)
        .spawn()
    {
        Ok(child) => child,
        Err(e) => return HookOutcome::Spawn(e.to_string()),
    };
    let pid = child.id();
    engine::signals::registry().lock().unwrap().insert(pid);

    // A hook that never reads stdin must not block us: write on a thread and
    // ignore EPIPE.
    if let Some(mut stdin) = child.stdin.take() {
        let mut payload = line.to_vec();
        payload.push(b'\n');
        std::thread::spawn(move || {
            let _ = stdin.write_all(&payload);
        });
    }

    let deadline = Instant::now() + timeout;
    let outcome = loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break HookOutcome::Ok,
            Ok(Some(status)) => break HookOutcome::Exit(status.code().unwrap_or(-1)),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break HookOutcome::TimedOut;
            }
            Ok(None) => std::thread::sleep(POLL),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                break HookOutcome::Spawn(e.to_string());
            }
        }
    };
    engine::signals::registry().lock().unwrap().remove(&pid);
    outcome
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn argv(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn outcomes() {
        let t = Duration::from_secs(5);
        assert_eq!(
            run_inner(&argv(&["/bin/cat"]), "e", b"{}", t),
            HookOutcome::Ok
        );
        assert_eq!(
            run_inner(&argv(&["/bin/false"]), "e", b"", t),
            HookOutcome::Exit(1)
        );
        assert!(matches!(
            run_inner(&argv(&["/nonexistent/hook"]), "e", b"", t),
            HookOutcome::Spawn(_)
        ));
        assert!(matches!(run_inner(&[], "e", b"", t), HookOutcome::Spawn(_)));
        let start = Instant::now();
        assert_eq!(
            run_inner(
                &argv(&["/bin/sleep", "30"]),
                "e",
                b"",
                Duration::from_millis(200)
            ),
            HookOutcome::TimedOut
        );
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
