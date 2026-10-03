//! Black-box tests for `--log-dir` and the default headless log location.

use crate::common::cli::{CliEnv, stderr};

#[test]
fn log_dir_flag_receives_the_log_instead_of_cwd() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b""); // ffprobe fails on it, which is logged
    let logs = env.cwd().join("L");

    let out = env.run(&[
        "scan",
        &env.media_arg(),
        "--log-dir",
        &logs.to_string_lossy(),
    ]);

    assert!(out.status.success(), "{}", stderr(&out));
    let text = std::fs::read_to_string(logs.join("ffdash.log")).unwrap();
    assert!(text.contains("a.mp4"), "{text}");
    assert!(logs.join("jobs").is_dir());
    assert!(!env.cwd().join("ffdash.log").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn default_log_dir_is_xdg_state_home() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");

    let out = env.run(&["scan", &env.media_arg()]);

    assert!(out.status.success(), "{}", stderr(&out));
    let log = env.root().join("home/.local/state/ffdash/logs/ffdash.log");
    assert!(log.is_file(), "missing {}", log.display());
    assert!(!env.cwd().join("ffdash.log").exists());
}

#[test]
fn unusable_log_dir_warns_for_scan_and_fails_encode_one() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");
    let blocker = env.cwd().join("not_a_dir");
    std::fs::write(&blocker, b"file").unwrap();
    let bad = blocker.to_string_lossy().into_owned();

    let scan = env.run(&["scan", &env.media_arg(), "--log-dir", &bad]);
    assert!(scan.status.success(), "{}", stderr(&scan));
    assert!(
        stderr(&scan).contains("cannot use log dir"),
        "{}",
        stderr(&scan)
    );

    let encode = env.run(&["encode-one", &env.media_arg(), "--log-dir", &bad]);
    assert_eq!(encode.status.code(), Some(1), "{}", stderr(&encode));
    assert!(env.media().join("a.mp4").exists());
    assert!(!env.media().join("a.webm").exists());
}
