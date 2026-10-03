//! Black-box tests for the run lock (exit 75) and the startup janitor.

use crate::common::cli::{CliEnv, json_lines, stderr, stdout};
use ffdash::engine::core::run_lock;
use std::time::{Duration, SystemTime};

fn aged(path: &std::path::Path, age: Duration) {
    let file = std::fs::File::create(path).unwrap();
    file.set_modified(SystemTime::now() - age).unwrap();
}

#[test]
fn held_lock_exits_75_without_touching_the_tree() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"input");
    let _held = run_lock::acquire(&env.media()).unwrap();

    let out = env.run(&["encode", &env.media_arg(), "--json"]);

    assert_eq!(out.status.code(), Some(75), "{}", stderr(&out));
    let lines = json_lines(&out);
    assert_eq!(lines.len(), 1, "{}", stdout(&out));
    assert_eq!(lines[0]["event"], "run_finished");
    assert_eq!(lines[0]["exit_code"], 75);
    assert_eq!(lines[0]["error"], "locked");
    assert!(
        stderr(&out).contains("another ffdash run holds"),
        "{}",
        stderr(&out)
    );
    assert!(stderr(&out).contains(&format!("pid {}", std::process::id())));
    let mut names: Vec<String> = std::fs::read_dir(env.media())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, [".ffdash.lock", "a.mp4"]);
}

#[test]
fn encode_one_also_exits_75_when_locked() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"input");
    let _held = run_lock::acquire(&env.media()).unwrap();

    let out = env.run_on_media("encode-one");

    assert_eq!(out.status.code(), Some(75), "{}", stderr(&out));
    assert!(!env.media().join("a.webm").exists());
}

#[test]
fn janitor_removes_stale_temps_and_lists_them() {
    let env = CliEnv::new().with_profile("vp9-good");
    let stale = env.media().join(".ffdash_tmp_old.webm");
    let fresh = env.media().join(".ffdash_tmp_new.webm");
    aged(&stale, Duration::from_secs(2 * 60 * 60));
    aged(&fresh, Duration::from_secs(10));

    let out = env.run(&["encode", &env.media_arg(), "--json"]);

    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    let lines = json_lines(&out);
    assert_eq!(lines[0]["event"], "run_started");
    assert_eq!(
        lines[0]["janitor_removed"],
        serde_json::json!([stale.to_string_lossy()])
    );
    assert!(!stale.exists());
    assert!(fresh.exists());
}
