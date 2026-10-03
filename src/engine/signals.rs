//! Shutdown signals (SIGTERM, SIGHUP, SIGINT) and process-wide child tracking.
//!
//! On the first signal the handler thread records it, sets the cancellation
//! flag, starts a 15s watchdog that force-exits if shutdown stalls, starts one
//! bounded kill thread against [`registry`], then runs the caller's callback.
//! A second signal exits immediately with `128 + sig`.
//!
//! Known limitations: a child that is spawned but not yet registered,
//! grandchildren of ffmpeg, and short capability probes are not tracked.
//! On Windows `install` is a no-op.

use crate::engine::worker::PidRegistry;
use std::collections::HashSet;
use std::io;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

static RECEIVED: AtomicI32 = AtomicI32::new(0);
static CANCELLED: AtomicBool = AtomicBool::new(false);
static REGISTRY: OnceLock<PidRegistry> = OnceLock::new();

/// Registry of every tracked child process, shared by all encode paths.
pub fn registry() -> &'static PidRegistry {
    REGISTRY.get_or_init(|| Arc::new(Mutex::new(HashSet::new())))
}

/// The first shutdown signal received, if any.
pub fn received() -> Option<i32> {
    match RECEIVED.load(Ordering::SeqCst) {
        0 => None,
        sig => Some(sig),
    }
}

/// True once a shutdown signal has been received; encodes must not start new
/// passes or publish output after this.
pub fn cancelled() -> bool {
    CANCELLED.load(Ordering::SeqCst)
}

/// Conventional shell exit status for death by `sig`.
pub fn exit_code(sig: i32) -> i32 {
    128 + sig
}

/// Like `Command::output`, but the child is in [`registry`] while it runs.
pub fn output_tracked(cmd: &mut Command) -> io::Result<Output> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = cmd.spawn()?;
    let pid = child.id();
    registry().lock().unwrap().insert(pid);
    let output = child.wait_with_output();
    registry().lock().unwrap().remove(&pid);
    output
}

fn hard_exit(sig: i32) -> ! {
    let _ = crossterm::terminal::disable_raw_mode();
    std::process::exit(exit_code(sig))
}

/// Install the shutdown handler. `on_signal` runs once, on the handler
/// thread, for the first signal and must return quickly.
#[cfg(unix)]
pub fn install<F>(on_signal: F) -> io::Result<()>
where
    F: Fn(i32) + Send + 'static,
{
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    use std::thread;
    use std::time::Duration;

    let mut signals = signal_hook::iterator::Signals::new([SIGTERM, SIGHUP, SIGINT])?;
    thread::Builder::new()
        .name("ffdash-signals".to_string())
        .spawn(move || {
            for sig in signals.forever() {
                if RECEIVED
                    .compare_exchange(0, sig, Ordering::SeqCst, Ordering::SeqCst)
                    .is_err()
                {
                    hard_exit(sig);
                }
                CANCELLED.store(true, Ordering::SeqCst);

                let _ = thread::Builder::new()
                    .name("ffdash-watchdog".to_string())
                    .spawn(move || {
                        thread::sleep(Duration::from_secs(15));
                        hard_exit(sig);
                    });
                let _ = thread::Builder::new()
                    .name("ffdash-reaper".to_string())
                    .spawn(|| kill_registered(registry(), 3));

                on_signal(sig);
            }
        })?;
    Ok(())
}

#[cfg(not(unix))]
pub fn install<F>(_on_signal: F) -> io::Result<()>
where
    F: Fn(i32) + Send + 'static,
{
    Ok(())
}

/// Up to `sweeps` rounds of: SIGTERM every registered pid, wait up to 2s for
/// them to leave the registry (their waiter reaps and removes them), SIGKILL
/// the survivors. Later rounds catch children registered after the first.
#[cfg(unix)]
pub fn kill_registered(registry: &PidRegistry, sweeps: usize) {
    use std::thread;
    use std::time::{Duration, Instant};

    let alive = |pid: u32| {
        registry.lock().unwrap().contains(&pid) && unsafe { libc::kill(pid as i32, 0) } == 0
    };

    for sweep in 0..sweeps {
        let pids: Vec<u32> = registry.lock().unwrap().iter().copied().collect();
        if pids.is_empty() {
            if sweep + 1 < sweeps {
                thread::sleep(Duration::from_millis(500));
            }
            continue;
        }
        for &pid in &pids {
            unsafe {
                libc::kill(pid as i32, libc::SIGTERM);
            }
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && pids.iter().any(|&p| alive(p)) {
            thread::sleep(Duration::from_millis(50));
        }
        for &pid in pids.iter().filter(|&&p| alive(p)) {
            unsafe {
                libc::kill(pid as i32, libc::SIGKILL);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_code_is_128_plus_signal() {
        assert_eq!(exit_code(15), 143);
        assert_eq!(exit_code(1), 129);
        assert_eq!(exit_code(2), 130);
    }

    #[cfg(unix)]
    #[test]
    fn kill_registered_terminates_a_registered_child() {
        use std::os::unix::process::ExitStatusExt;
        use std::time::{Duration, Instant};

        let registry: PidRegistry = Arc::new(Mutex::new(HashSet::new()));
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let pid = child.id();
        registry.lock().unwrap().insert(pid);

        let waiter_registry = registry.clone();
        let waiter = std::thread::spawn(move || {
            let status = child.wait().unwrap();
            waiter_registry.lock().unwrap().remove(&pid);
            status
        });

        let start = Instant::now();
        kill_registered(&registry, 1);
        let status = waiter.join().unwrap();

        assert_eq!(status.signal(), Some(libc::SIGTERM));
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(registry.lock().unwrap().is_empty());
    }
}
