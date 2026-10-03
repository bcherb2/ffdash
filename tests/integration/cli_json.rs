//! Black-box tests for `scan --json` and `dry-run --json` (schema 1).

use crate::common::cli::{CliEnv, json_lines, normalize, stderr, stdout};
use ffdash::engine::core::Profile;
use serde_json::Value;

/// media: a.mp4, b.mp4; out/b.webm already exists (so b is skipped).
fn tree() -> (CliEnv, String) {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");
    env.touch_media("b.mp4", b"");
    let out_dir = env.cwd().join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    std::fs::write(out_dir.join("b.webm"), b"existing").unwrap();
    (env, out_dir.to_string_lossy().into_owned())
}

fn by_input<'a>(lines: &'a [Value], name: &str) -> &'a Value {
    lines
        .iter()
        .find(|l| l["input"].as_str().unwrap().ends_with(name))
        .unwrap_or_else(|| panic!("no line for {name}: {lines:?}"))
}

fn two_pass_profile(env: &CliEnv) -> String {
    let mut value = serde_json::to_value(Profile::get("vp9-good")).unwrap();
    value["two_pass"] = true.into();
    value["video_target_bitrate"] = 2000.into();
    let path = env.cwd().join("two_pass.json");
    std::fs::write(&path, serde_json::to_string(&value).unwrap()).unwrap();
    path.to_string_lossy().into_owned()
}

#[test]
fn scan_json_one_line_per_job_with_skip_reason() {
    let (env, out_dir) = tree();
    let media = env.media_arg();

    let out = env.run(&[
        "scan",
        &media,
        "--profile",
        "vp9-good",
        "--output-dir",
        &out_dir,
        "--json",
    ]);

    assert!(out.status.success(), "{}", stderr(&out));
    let lines = json_lines(&out);
    assert_eq!(lines.len(), 2, "{}", stdout(&out));
    for line in &lines {
        assert_eq!(line["schema"], 1);
    }
    let a = by_input(&lines, "a.mp4");
    assert_eq!(a["status"], "pending");
    assert_eq!(a["skip_reason"], Value::Null);
    assert_eq!(a["input_bytes"], 0);
    let b = by_input(&lines, "b.mp4");
    assert_eq!(b["status"], "skipped");
    assert_eq!(b["skip_reason"], "output_exists");
}

#[test]
fn scan_json_line_snapshot() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");

    let out = env.run(&["scan", &env.media_arg(), "--json"]);

    assert!(out.status.success(), "{}", stderr(&out));
    let mut lines = json_lines(&out);
    assert_eq!(lines.len(), 1);
    normalize(&mut lines[0], env.root());
    insta::assert_json_snapshot!(lines[0]);
}

#[test]
fn scan_json_accepts_a_single_file() {
    let env = CliEnv::new().with_profile("vp9-good");
    let file = env.touch_media("sub/a.mp4", b"");
    env.touch_media("b.mp4", b"");

    let out = env.run(&["scan", &file.to_string_lossy(), "--json"]);

    assert!(out.status.success(), "{}", stderr(&out));
    let lines = json_lines(&out);
    assert_eq!(lines.len(), 1, "{}", stdout(&out));
    assert_eq!(lines[0]["input"], file.to_string_lossy().as_ref());
}

#[test]
fn dry_run_json_two_pass_has_two_argv_arrays() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");
    let profile = two_pass_profile(&env);

    let out = env.run(&[
        "dry-run",
        &env.media_arg(),
        "--profile-file",
        &profile,
        "--json",
    ]);

    assert!(out.status.success(), "{}", stderr(&out));
    let lines = json_lines(&out);
    assert_eq!(lines.len(), 1, "{}", stdout(&out));
    let line = &lines[0];
    let commands = line["commands"].as_array().unwrap();
    assert_eq!(commands.len(), 2);
    let pass1: Vec<&str> = commands[0]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(pass1.windows(2).any(|w| w == ["-pass", "1"]), "{pass1:?}");
    let pass2 = commands[1].as_array().unwrap();
    assert_eq!(pass2.last().unwrap(), &line["output"]);
    assert_eq!(line["encoder"], "libvpx-vp9");
    assert_eq!(line["vmaf_calibration"], false);
}

#[test]
fn dry_run_json_skipped_job_has_no_commands() {
    let (env, out_dir) = tree();

    let out = env.run(&[
        "dry-run",
        &env.media_arg(),
        "--output-dir",
        &out_dir,
        "--json",
    ]);

    assert!(out.status.success(), "{}", stderr(&out));
    let lines = json_lines(&out);
    assert_eq!(lines.len(), 2);
    let b = by_input(&lines, "b.mp4");
    assert_eq!(b["skip_reason"], "output_exists");
    assert_eq!(b["commands"], serde_json::json!([]));
    assert_eq!(b["encoder"], Value::Null);
}

/// Human `dry-run` lines and `--json` argv arrays are two renderings of
/// the same commands (only the per-invocation job UUID differs).
#[test]
fn dry_run_human_lines_split_to_the_json_argv() {
    let (env, out_dir) = tree();
    let profile = two_pass_profile(&env);
    let base = [
        "dry-run",
        &env.media_arg(),
        "--profile-file",
        &profile,
        "--output-dir",
        &out_dir,
    ];

    let json = env.run(&[&base[..], &["--json"]].concat());
    let human = env.run(&base);
    assert!(json.status.success() && human.status.success());

    let mut from_json: Vec<Value> = json_lines(&json)
        .into_iter()
        .flat_map(|l| l["commands"].as_array().unwrap().clone())
        .collect();
    let human_text = stdout(&human);
    let mut from_human: Vec<Value> = human_text
        .lines()
        .skip(1) // "Dry run: ..." header
        .filter(|l| !l.starts_with("# skipped "))
        .map(|l| serde_json::to_value(shlex::split(l.trim_end_matches(" && \\")).unwrap()).unwrap())
        .collect();
    assert!(
        human_text.contains("# skipped ") && human_text.contains("b.mp4: output_exists"),
        "{human_text}"
    );
    for v in from_json.iter_mut().chain(from_human.iter_mut()) {
        normalize(v, env.root());
    }
    assert_eq!(from_human.len(), 2, "{human_text}");
    assert_eq!(from_human, from_json);
}

#[test]
fn dry_run_json_line_keys_snapshot() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");

    let out = env.run(&["dry-run", &env.media_arg(), "--json"]);

    assert!(out.status.success(), "{}", stderr(&out));
    let lines = json_lines(&out);
    assert_eq!(lines.len(), 1);
    let keys: Vec<&String> = lines[0].as_object().unwrap().keys().collect();
    insta::assert_json_snapshot!(keys);
}
