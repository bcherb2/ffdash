//! Black-box tests for `probe --json` and `init-config --json`.

use crate::common::cli::{CliEnv, json_lines, stderr};
use crate::common::ffmpeg_runner::{generate_test_video, is_ffmpeg_available};

#[test]
fn probe_json_reports_geometry_and_streams() {
    if !is_ffmpeg_available() {
        eprintln!("Skipping test: FFmpeg not available");
        return;
    }
    let env = CliEnv::new();
    let clip = env.media().join("clip.mp4");
    generate_test_video(&clip, 0.5, 160, 120).unwrap();

    let out = env.run(&["probe", &clip.to_string_lossy(), "--json"]);

    assert!(out.status.success(), "{}", stderr(&out));
    let lines = json_lines(&out);
    assert_eq!(lines.len(), 1);
    let info = &lines[0];
    assert_eq!(info["schema"], 1);
    assert_eq!(info["file"], clip.to_string_lossy().as_ref());
    assert_eq!(info["width"], 160);
    assert_eq!(info["height"], 120);
    assert_eq!(info["video_codec"], "h264");
    assert_eq!(info["hdr"], false);
    assert!(!info["streams"].as_array().unwrap().is_empty());
}

#[test]
fn probe_json_missing_file_exits_1_with_empty_stdout() {
    let env = CliEnv::new();
    let missing = env.media().join("nope.mp4");

    let out = env.run(&["probe", &missing.to_string_lossy(), "--json"]);

    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(out.stdout.is_empty());
}

#[test]
fn init_config_json_reports_created_then_existing() {
    let env = CliEnv::new();

    let first = env.run(&["init-config", "--json"]);
    let second = env.run(&["init-config", "--json"]);

    assert!(first.status.success() && second.status.success());
    let first = &json_lines(&first)[0];
    let second = &json_lines(&second)[0];
    assert_eq!(first["created"], true);
    assert_eq!(second["created"], false);
    assert_eq!(first["path"], env.config_path().to_string_lossy().as_ref());
    assert_eq!(second["config"]["defaults"]["profile"], "1080p Shrinker");
}
