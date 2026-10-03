//! Black-box tests for `encode`, the headless sequential batch.

use crate::common::cli::{
    CliEnv, files_with_prefix, has_encoder, stderr, stdout, write_fast_vp9_profile,
};
use crate::common::ffmpeg_runner::{generate_test_video, is_ffmpeg_available};

fn encode(env: &CliEnv, extra: &[&str]) -> std::process::Output {
    let media = env.media_arg();
    let logs = env.cwd().join("L").to_string_lossy().into_owned();
    let mut args = vec!["encode", media.as_str(), "--log-dir", logs.as_str()];
    args.extend_from_slice(extra);
    env.run(&args)
}

fn vp9_ready() -> bool {
    if !is_ffmpeg_available() || !has_encoder("libvpx-vp9") {
        eprintln!("Skipping test: FFmpeg with libvpx-vp9 not available");
        return false;
    }
    true
}

fn job_logs(env: &CliEnv) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(env.cwd().join("L/jobs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect()
}

#[test]
fn empty_dir_exits_3() {
    let env = CliEnv::new().with_profile("vp9-good");

    let out = encode(&env, &[]);

    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
}

#[test]
fn all_skipped_exits_3_and_leaves_files() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");
    env.touch_media("a.webm", b"existing");

    let out = encode(&env, &[]);

    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    assert_eq!(
        std::fs::read(env.media().join("a.webm")).unwrap(),
        b"existing"
    );
}

#[test]
fn unknown_profile_exits_2_with_empty_stdout() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");

    let out = encode(&env, &["--profile", "nope"]);

    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert_eq!(stdout(&out), "");
}

#[test]
fn workers_flag_is_rejected() {
    let env = CliEnv::new().with_profile("vp9-good");

    let out = encode(&env, &["--workers", "1"]);

    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert_eq!(stdout(&out), "");
}

#[test]
fn limit_0_is_rejected() {
    let env = CliEnv::new().with_profile("vp9-good");

    let out = encode(&env, &["--limit", "0"]);

    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
}

#[test]
fn failed_jobs_without_ffmpeg_exit_1_after_trying_each() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");
    env.touch_media("b.mp4", b"");
    let media = env.media_arg();
    let logs = env.cwd().join("L").to_string_lossy().into_owned();

    let out = env.run_with_env(&["encode", &media, "--log-dir", &logs], &[("PATH", "")]);

    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    let err = stderr(&out);
    assert!(err.contains("a.mp4") && err.contains("b.mp4"), "{err}");
    assert_eq!(job_logs(&env).len(), 2);
    assert!(!env.cwd().join("ffdash.log").exists());
}

#[test]
fn encode_two_clips_exits_0() {
    if !vp9_ready() {
        return;
    }
    let env = CliEnv::new().with_profile("vp9-good");
    generate_test_video(&env.media().join("a.mp4"), 0.5, 160, 120).unwrap();
    generate_test_video(&env.media().join("b.mp4"), 0.5, 160, 120).unwrap();
    let profile = env.cwd().join("fast_vp9.json");
    write_fast_vp9_profile(&profile);

    let out = encode(&env, &["--profile-file", &profile.to_string_lossy()]);

    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(env.media().join("a.webm").is_file());
    assert!(env.media().join("b.webm").is_file());
    assert!(files_with_prefix(&env.media(), ".ffdash_tmp_").is_empty());
    let logs = job_logs(&env);
    assert_eq!(logs.len(), 2);
    for log in logs {
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.contains("ffmpeg "), "{}: {text}", log.display());
    }
}

#[test]
fn limit_1_encodes_one_clip() {
    if !vp9_ready() {
        return;
    }
    let env = CliEnv::new().with_profile("vp9-good");
    generate_test_video(&env.media().join("a.mp4"), 0.5, 160, 120).unwrap();
    generate_test_video(&env.media().join("b.mp4"), 0.5, 160, 120).unwrap();
    let profile = env.cwd().join("fast_vp9.json");
    write_fast_vp9_profile(&profile);

    let out = encode(
        &env,
        &["--profile-file", &profile.to_string_lossy(), "--limit", "1"],
    );

    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let outputs = ["a.webm", "b.webm"]
        .iter()
        .filter(|n| env.media().join(n).exists())
        .count();
    assert_eq!(outputs, 1);
}
