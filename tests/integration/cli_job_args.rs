//! Black-box tests for the shared job flags: profile selection and output policy.

use crate::common::cli::{CliEnv, stderr, stdout};
use ffdash::engine::core::Profile;

/// Planned output paths printed by `scan` (the `-> <output>` side).
fn planned_outputs(out: &std::process::Output) -> Vec<String> {
    stdout(out)
        .lines()
        .filter_map(|l| l.split_once(" -> ").map(|(_, o)| o.to_string()))
        .collect()
}

fn scan(env: &CliEnv, extra: &[&str]) -> std::process::Output {
    let media = env.media_arg();
    let mut args = vec!["scan", media.as_str()];
    args.extend_from_slice(extra);
    env.run(&args)
}

/// Write a profile JSON fixture (vp9-good with `edit` applied) into the cwd.
fn profile_fixture(env: &CliEnv, file: &str, edit: impl FnOnce(&mut serde_json::Value)) -> String {
    let mut value = serde_json::to_value(Profile::get("vp9-good")).unwrap();
    edit(&mut value);
    let path = env.cwd().join(file);
    std::fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();
    path.to_string_lossy().into_owned()
}

#[test]
fn profile_flag_selects_builtin_display_name() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.avi", b"");

    let out = scan(&env, &["--profile", "1080p Shrinker"]);

    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        planned_outputs(&out),
        [env.media().join("a.mp4").display().to_string()]
    );
}

#[test]
fn ffdash_profile_env_selects_profile() {
    let env = CliEnv::new().with_profile("1080p Shrinker");
    env.touch_media("a.mp4", b"");
    let media = env.media_arg();

    let out = env.run_with_env(&["scan", &media], &[("FFDASH_PROFILE", "vp9-good")]);

    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        planned_outputs(&out),
        [env.media().join("a.webm").display().to_string()]
    );
}

#[test]
fn profile_flag_beats_env() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.avi", b"");
    let media = env.media_arg();

    let out = env.run_with_env(
        &["scan", &media, "--profile", "1080p Shrinker"],
        &[("FFDASH_PROFILE", "vp9-good")],
    );

    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        planned_outputs(&out),
        [env.media().join("a.mp4").display().to_string()]
    );
}

#[test]
fn empty_env_falls_back_to_config() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");
    let media = env.media_arg();

    let out = env.run_with_env(&["scan", &media], &[("FFDASH_PROFILE", "")]);

    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        planned_outputs(&out),
        [env.media().join("a.webm").display().to_string()]
    );
}

#[test]
fn unknown_profile_flag_exits_2_with_empty_stdout() {
    for sub in ["scan", "dry-run", "encode-one"] {
        let env = CliEnv::new().with_profile("vp9-good");
        env.touch_media("a.mp4", b"");
        let media = env.media_arg();

        let out = env.run(&[sub, &media, "--profile", "nope"]);

        assert_eq!(out.status.code(), Some(2), "{sub}: {}", stderr(&out));
        assert_eq!(stdout(&out), "", "{sub}");
        let err = stderr(&out);
        assert!(err.contains("unknown profile 'nope'"), "{sub}: {err}");
        assert!(err.contains("vp9-good"), "{sub}: {err}");
    }
}

#[test]
fn profile_file_sets_container() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");
    let file = profile_fixture(&env, "mkv.json", |v| v["container"] = "mkv".into());

    let out = scan(&env, &["--profile-file", &file]);

    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        planned_outputs(&out),
        [env.media().join("a.mkv").display().to_string()]
    );
}

#[test]
fn missing_or_invalid_profile_file_exits_2() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");
    let bad = env.cwd().join("bad.json");
    std::fs::write(&bad, b"{ not json").unwrap();
    let missing = env.cwd().join("missing.json");

    for path in [bad, missing] {
        let path = path.to_string_lossy().into_owned();
        let out = scan(&env, &["--profile-file", &path]);
        assert_eq!(out.status.code(), Some(2), "{path}: {}", stderr(&out));
        assert_eq!(stdout(&out), "", "{path}");
        assert!(stderr(&out).contains("--profile-file"), "{}", stderr(&out));
    }
}

#[test]
fn container_flag_overrides_profile() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");

    let out = scan(&env, &["--container", "mkv"]);

    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        planned_outputs(&out),
        [env.media().join("a.mkv").display().to_string()]
    );
}

#[test]
fn output_dir_flag_places_outputs() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");
    let out_dir = env.cwd().join("out");
    let out_arg = out_dir.to_string_lossy().into_owned();

    let out = scan(&env, &["--output-dir", &out_arg]);

    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        planned_outputs(&out),
        [out_dir.join("a.webm").display().to_string()]
    );
}

#[test]
fn filename_pattern_flag_applies() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");
    let suffix = Profile::get("vp9-good").suffix;

    let out = scan(&env, &["--filename-pattern", "{basename}_{profile}"]);

    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        planned_outputs(&out),
        [env.media()
            .join(format!("a_{suffix}.webm"))
            .display()
            .to_string()]
    );
}

#[test]
fn invalid_flag_combinations_exit_2() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");
    let cases: [&[&str]; 4] = [
        &["--container", "flv"],
        &["--hw", "--no-hw"],
        &["--skip-vp9-av1", "--no-skip-vp9-av1"],
        &["--profile", "vp9-good", "--profile-file", "x.json"],
    ];

    for extra in cases {
        let out = scan(&env, extra);
        assert_eq!(out.status.code(), Some(2), "{extra:?}: {}", stderr(&out));
        assert_eq!(stdout(&out), "", "{extra:?}");
    }
}

#[test]
fn scan_help_lists_every_job_flag() {
    let env = CliEnv::new();

    let out = env.run(&["scan", "--help"]);

    let help = stdout(&out);
    for flag in [
        "--overwrite",
        "--profile ",
        "--profile-file",
        "--output-dir",
        "--filename-pattern",
        "--container",
        "--hw",
        "--no-hw",
        "--skip-vp9-av1",
        "--no-skip-vp9-av1",
    ] {
        assert!(help.contains(flag), "{flag} missing:\n{help}");
    }
}
