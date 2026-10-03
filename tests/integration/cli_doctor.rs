//! Black-box tests for `ffdash doctor`.

use crate::common::cli::{CliEnv, has_encoder, json_lines, stderr, stdout};
use crate::common::ffmpeg_runner::is_ffmpeg_available;
use serde_json::{Value, json};

fn check<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("no {name} check: {report}"))
}

#[test]
fn without_ffmpeg_doctor_is_not_ready() {
    let env = CliEnv::new();
    let media = env.media_arg();

    let out = env.run_with_env(&["doctor", &media, "--json"], &[("PATH", "")]);

    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    let lines = json_lines(&out);
    assert_eq!(lines.len(), 1, "{}", stdout(&out));
    let report = &lines[0];
    assert_eq!(report["ready"], false);
    assert_eq!(check(report, "ffmpeg")["status"], "fail");
    assert_eq!(check(report, "encoders")["status"], "fail");
    assert_eq!(check(report, "config")["status"], "warn");
    assert!(!env.config_path().exists(), "doctor created the config");
}

#[test]
fn doctor_json_shape_snapshot() {
    let env = CliEnv::new();
    let media = env.media_arg();

    let out = env.run_with_env(&["doctor", &media, "--json"], &[("PATH", "")]);

    let report = &json_lines(&out)[0];
    let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    let names: Vec<Value> = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].clone())
        .collect();
    let shape = json!({
        "top_level": keys(report),
        "checks": names,
        "check_keys": keys(&report["checks"][0]),
        "facts": keys(&report["facts"]),
        "encoders": keys(&report["facts"]["encoders"]),
    });
    insta::assert_json_snapshot!(shape);
}

#[test]
fn unknown_profile_fails_the_profile_check() {
    let env = CliEnv::new();

    let out = env.run(&["doctor", &env.media_arg(), "--profile", "nope", "--json"]);

    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    let report = &json_lines(&out)[0];
    assert_eq!(check(report, "profile")["status"], "fail");
    assert_eq!(report["facts"]["profile"], "nope");
}

#[test]
fn unwritable_output_dir_fails() {
    let env = CliEnv::new();
    let missing = env.cwd().join("does/not/exist");

    let out = env.run(&["doctor", &missing.to_string_lossy(), "--json"]);

    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert_eq!(check(&json_lines(&out)[0], "output_dir")["status"], "fail");
}

#[test]
fn ready_with_ffmpeg_and_a_software_profile() {
    if !is_ffmpeg_available() || !has_encoder("libvpx-vp9") {
        eprintln!("Skipping test: FFmpeg with libvpx-vp9 not available");
        return;
    }
    let env = CliEnv::new();

    let out = env.run(&[
        "doctor",
        "--profile",
        "vp9-good",
        "--json",
        &env.media_arg(),
    ]);

    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    let report = &json_lines(&out)[0];
    assert_eq!(report["ready"], true);
    assert_eq!(report["facts"]["encoders"]["libvpx-vp9"], true);
    let leftovers: Vec<_> = std::fs::read_dir(env.media()).unwrap().collect();
    assert!(leftovers.is_empty(), "probe file left behind");
}

#[test]
fn human_output_lists_each_check() {
    let env = CliEnv::new();

    let out = env.run_with_env(&["doctor", &env.media_arg()], &[("PATH", "")]);

    assert_eq!(out.status.code(), Some(1));
    let text = stdout(&out);
    assert!(text.contains("[FAIL] ffmpeg"), "{text}");
    assert!(text.contains("[WARN] config"), "{text}");
    assert!(text.trim_end().ends_with("Not ready."), "{text}");
}
