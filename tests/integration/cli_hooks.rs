//! Black-box tests for `encode --on-job-done / --on-queue-drained`.
//!
//! No ffmpeg needed: with `PATH` empty every job fails, which still
//! finishes it. Hook commands use absolute paths for the same reason.

use crate::common::cli::{CliEnv, json_lines, stderr};
use std::time::{Duration, Instant};

/// Shell script that copies its stdin to `<dir>/<name>.stdin` and
/// `$FFDASH_EVENT $FFDASH_SCHEMA` to `<dir>/<name>.env`, then exits `code`.
fn recorder(env: &CliEnv, name: &str, code: i32) -> String {
    let dir = env.cwd();
    let script = dir.join(format!("{name}.sh"));
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n/bin/cat > '{d}/{name}.stdin'\necho \"$FFDASH_EVENT $FFDASH_SCHEMA\" > '{d}/{name}.env'\nexit {code}\n",
            d = dir.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script.to_string_lossy().into_owned()
}

fn encode(env: &CliEnv, extra: &[&str]) -> std::process::Output {
    let media = env.media_arg();
    let logs = env.cwd().join("L").to_string_lossy().into_owned();
    let mut args = vec![
        "encode",
        media.as_str(),
        "--json",
        "--log-dir",
        logs.as_str(),
    ];
    args.extend_from_slice(extra);
    env.run_with_env(&args, &[("PATH", "")])
}

fn main_log(env: &CliEnv) -> String {
    std::fs::read_to_string(env.cwd().join("L/ffdash.log")).unwrap_or_default()
}

#[test]
fn job_done_hook_gets_the_job_finished_line_and_env() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");
    let hook = recorder(&env, "done", 0);

    let out = encode(&env, &["--on-job-done", &hook]);

    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    let stdin = std::fs::read_to_string(env.cwd().join("done.stdin")).unwrap();
    assert_eq!(stdin.lines().count(), 1, "{stdin}");
    assert!(stdin.ends_with('\n'));
    let event: serde_json::Value = serde_json::from_str(stdin.trim_end()).unwrap();
    assert_eq!(event["event"], "job_finished");
    let streamed = json_lines(&out);
    assert!(streamed.contains(&event), "hook line differs from stdout");
    let hook_env = std::fs::read_to_string(env.cwd().join("done.env")).unwrap();
    assert_eq!(hook_env.trim(), "job_finished 1");
}

#[test]
fn drained_hook_fires_on_an_empty_dir() {
    let env = CliEnv::new().with_profile("vp9-good");
    let hook = recorder(&env, "drained", 0);

    let out = encode(&env, &["--on-queue-drained", &hook]);

    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    let stdin = std::fs::read_to_string(env.cwd().join("drained.stdin")).unwrap();
    let event: serde_json::Value = serde_json::from_str(stdin.trim_end()).unwrap();
    assert_eq!(event["event"], "run_finished");
    assert_eq!(event["exit_code"], 3);
    assert_eq!(&event, json_lines(&out).last().unwrap());
}

#[test]
fn failing_hook_does_not_change_the_exit_code() {
    let env = CliEnv::new().with_profile("vp9-good");
    let hook = recorder(&env, "seven", 7);

    let out = encode(&env, &["--on-queue-drained", &hook]);

    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    assert!(
        main_log(&env).contains("exited with status 7"),
        "{}",
        main_log(&env)
    );
    assert!(
        stderr(&out).contains("exited with status 7"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn missing_hook_binary_is_logged_and_the_run_completes() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");

    let out = encode(&env, &["--on-job-done", "/nonexistent/ffdash-hook"]);

    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert_eq!(json_lines(&out).last().unwrap()["event"], "run_finished");
    assert!(
        main_log(&env).contains("could not start"),
        "{}",
        main_log(&env)
    );
}

#[cfg(target_os = "linux")]
#[test]
fn hung_hook_is_killed_after_the_timeout() {
    let env = CliEnv::new().with_profile("vp9-good");
    let started = Instant::now();

    let out = encode(
        &env,
        &[
            "--on-queue-drained",
            "/bin/sleep 29.731",
            "--hook-timeout",
            "1",
        ],
    );

    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(main_log(&env).contains("timed out"), "{}", main_log(&env));
    let ps = std::process::Command::new("ps")
        .args(["-eo", "args="])
        .output()
        .unwrap();
    let orphans: Vec<String> = String::from_utf8_lossy(&ps.stdout)
        .lines()
        .filter(|l| l.trim_start().starts_with("/bin/sleep 29.731"))
        .map(str::to_string)
        .collect();
    assert!(orphans.is_empty(), "orphaned hook: {orphans:?}");
}

#[test]
fn hook_output_goes_to_the_log_not_stdout() {
    let env = CliEnv::new().with_profile("vp9-good");

    let out = encode(&env, &["--on-queue-drained", "/bin/echo HELLO"]);

    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    json_lines(&out); // every stdout line still parses
    assert!(!String::from_utf8_lossy(&out.stdout).contains("HELLO"));
    assert!(main_log(&env).contains("HELLO"), "{}", main_log(&env));
}

#[test]
fn unbalanced_hook_command_exits_2() {
    let env = CliEnv::new().with_profile("vp9-good");

    let out = encode(&env, &["--on-job-done", "'oops"]);

    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(out.stdout.is_empty());
}
