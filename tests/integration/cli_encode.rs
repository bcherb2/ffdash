//! Black-box tests for `encode`, the headless sequential batch, and its
//! `--json` event stream.

use crate::common::cli::{
    CliEnv, files_with_prefix, has_encoder, json_lines, stderr, stdout, write_fast_vp9_profile,
};
use crate::common::ffmpeg_runner::{generate_test_video, is_ffmpeg_available};
use serde_json::Value;

fn encode(env: &CliEnv, extra: &[&str]) -> std::process::Output {
    let media = env.media_arg();
    let logs = env.cwd().join("L").to_string_lossy().into_owned();
    let mut args = vec!["encode", media.as_str(), "--log-dir", logs.as_str()];
    args.extend_from_slice(extra);
    env.run(&args)
}

fn events(lines: &[Value]) -> Vec<&str> {
    lines.iter().map(|l| l["event"].as_str().unwrap()).collect()
}

fn encode_json(env: &CliEnv, extra: &[&str]) -> std::process::Output {
    let mut args = vec!["--json"];
    args.extend_from_slice(extra);
    encode(env, &args)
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

#[test]
fn json_empty_dir_exits_3_with_started_and_finished() {
    let env = CliEnv::new().with_profile("vp9-good");

    let out = encode_json(&env, &[]);

    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    let lines = json_lines(&out);
    assert_eq!(events(&lines), ["run_started", "run_finished"]);
    assert_eq!(lines[1]["exit_code"], 3);
    assert_eq!(lines[0]["seq"], 1);
    assert_eq!(lines[1]["seq"], 2);
    assert_eq!(lines[0]["run_id"], lines[1]["run_id"]);
}

#[test]
fn json_all_skipped_exits_3_with_job_skipped_lines() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");
    env.touch_media("a.webm", b"existing");

    let out = encode_json(&env, &[]);

    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    let lines = json_lines(&out);
    assert_eq!(
        events(&lines),
        ["run_started", "job_skipped", "job_skipped", "run_finished"]
    );
    assert_eq!(lines[0]["skipped"], 2);
    assert_eq!(lines[3]["skipped"], 2);
    assert_eq!(
        std::fs::read(env.media().join("a.webm")).unwrap(),
        b"existing"
    );
}

#[test]
fn json_unknown_profile_exits_2_with_empty_stdout() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");

    let out = encode_json(&env, &["--profile", "nope"]);

    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert_eq!(stdout(&out), "");
}

#[test]
fn json_failed_job_without_ffmpeg_exits_1_and_reports_it() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");
    let media = env.media_arg();
    let logs = env.cwd().join("L").to_string_lossy().into_owned();

    let out = env.run_with_env(
        &["encode", &media, "--json", "--log-dir", &logs],
        &[("PATH", "")],
    );

    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    let lines = json_lines(&out);
    assert_eq!(
        events(&lines),
        ["run_started", "job_started", "job_finished", "run_finished"]
    );
    let finished = &lines[2];
    assert_eq!(finished["outcome"], "failed");
    assert!(finished["error"].is_string());
    let log = finished["log"].as_str().unwrap();
    assert!(std::path::Path::new(log).is_file(), "{log}");
    let run = &lines[3];
    assert_eq!(run["failed"], 1);
    assert_eq!(run["exit_code"], 1);
    assert!(!env.cwd().join("ffdash.log").exists());
}

#[test]
fn human_encode_without_ffmpeg_reports_failure_on_stderr() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");
    let media = env.media_arg();

    let out = env.run_with_env(&["encode", &media], &[("PATH", "")]);

    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("Encoding failed for"),
        "{}",
        stderr(&out)
    );
    assert!(!stdout(&out).contains("\"schema\""), "{}", stdout(&out));
}

#[test]
fn json_encode_two_clips_streams_a_complete_run() {
    if !vp9_ready() {
        return;
    }
    let env = CliEnv::new().with_profile("vp9-good");
    generate_test_video(&env.media().join("a.mp4"), 0.5, 160, 120).unwrap();
    generate_test_video(&env.media().join("b.mp4"), 0.5, 160, 120).unwrap();
    let profile = env.cwd().join("fast_vp9.json");
    write_fast_vp9_profile(&profile);

    let out = encode_json(&env, &["--profile-file", &profile.to_string_lossy()]);

    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let lines = json_lines(&out);
    for (i, line) in lines.iter().enumerate() {
        assert_eq!(line["seq"], i as u64 + 1, "{line}");
        assert_eq!(line["schema"], 1);
    }
    let names = events(&lines);
    assert_eq!(names.first(), Some(&"run_started"));
    assert_eq!(names.last(), Some(&"run_finished"));
    let run = lines.last().unwrap();
    assert_eq!(
        (run["done"].clone(), run["failed"].clone()),
        (2.into(), 0.into())
    );
    assert_eq!(run["exit_code"], 0);

    // Each job_started is closed by exactly one job_finished before the next.
    let mut open: Option<&Value> = None;
    for line in &lines {
        match line["event"].as_str().unwrap() {
            "job_started" => {
                assert!(open.is_none(), "nested job_started");
                open = Some(&line["job_id"]);
            }
            "job_progress" => assert_eq!(Some(&line["job_id"]), open),
            "job_finished" => {
                assert_eq!(Some(&line["job_id"]), open);
                assert_eq!(line["outcome"], "done");
                let log = std::fs::read_to_string(line["log"].as_str().unwrap()).unwrap();
                assert!(log.contains("ffmpeg "), "{log}");
                open = None;
            }
            _ => {}
        }
    }
    assert!(open.is_none());
    assert!(env.media().join("a.webm").is_file());
    assert!(env.media().join("b.webm").is_file());
    assert!(files_with_prefix(&env.media(), ".ffdash_tmp_").is_empty());
}

#[test]
fn json_limit_1_runs_one_job() {
    if !vp9_ready() {
        return;
    }
    let env = CliEnv::new().with_profile("vp9-good");
    generate_test_video(&env.media().join("a.mp4"), 0.5, 160, 120).unwrap();
    generate_test_video(&env.media().join("b.mp4"), 0.5, 160, 120).unwrap();
    let profile = env.cwd().join("fast_vp9.json");
    write_fast_vp9_profile(&profile);

    let out = encode_json(
        &env,
        &["--profile-file", &profile.to_string_lossy(), "--limit", "1"],
    );

    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let lines = json_lines(&out);
    let run = lines.last().unwrap();
    assert_eq!(run["done"], 1);
    assert_eq!(run["not_started"], 1);
    assert_eq!(lines[0]["limit"], 1);
}

#[cfg(target_os = "linux")]
#[test]
fn sigterm_during_encode_json_ends_with_run_finished_143() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    if !vp9_ready() {
        return;
    }
    let env = CliEnv::new().with_profile("vp9-good");
    generate_test_video(&env.media().join("clip.mp4"), 60.0, 320, 240).unwrap();
    let media = env.media();

    let child = env
        .command()
        .args(["encode", &env.media_arg(), "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();

    let deadline = Instant::now() + Duration::from_secs(30);
    while files_with_prefix(&media, ".ffdash_tmp_").is_empty() {
        assert!(Instant::now() < deadline, "encode never started");
        std::thread::sleep(Duration::from_millis(50));
    }
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
    }
    let out = child.wait_with_output().unwrap();

    assert_eq!(out.status.code(), Some(143));
    let lines = json_lines(&out);
    let last = lines.last().unwrap();
    assert_eq!(last["event"], "run_finished");
    assert_eq!(last["exit_code"], 143);
    assert_eq!(last["cancelled"], 1);
    let finished = &lines[lines.len() - 2];
    assert_eq!(finished["event"], "job_finished");
    assert_eq!(finished["outcome"], "cancelled");
    assert!(files_with_prefix(&media, ".ffdash_tmp_").is_empty());
    assert!(!media.join("clip.webm").exists());
}

#[test]
fn help_documents_the_exit_codes() {
    let env = CliEnv::new();

    let out = env.run(&["--help"]);

    assert!(out.status.success());
    let help = stdout(&out);
    assert!(help.contains("Exit codes:"), "{help}");
    assert!(help.contains("75 "), "{help}");
    assert!(help.contains("128+N"), "{help}");
}

#[test]
fn encode_accepts_a_single_file() {
    let env = CliEnv::new().with_profile("vp9-good");
    let file = env.touch_media("sub/a.mp4", b"");
    env.touch_media("b.mp4", b"");
    let logs = env.cwd().join("L").to_string_lossy().into_owned();

    let out = env.run_with_env(
        &[
            "encode",
            &file.to_string_lossy(),
            "--json",
            "--log-dir",
            &logs,
        ],
        &[("PATH", "")],
    );

    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    let lines = json_lines(&out);
    assert_eq!(lines[0]["total"], 1);
    assert!(env.media().join("sub/.ffdash.lock").exists());
}
