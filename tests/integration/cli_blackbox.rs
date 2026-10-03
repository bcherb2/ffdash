//! Black-box tests that run the real `ffdash` binary via `common::cli::CliEnv`.

use crate::common::cli::{CliEnv, files_with_prefix, stderr, stdout};
use crate::common::ffmpeg_runner::{generate_test_video, is_ffmpeg_available};
use ffdash::engine::core::{Profile, VideoJob, build_ffmpeg_cmds_with_profile, derive_output_path};

#[test]
fn unknown_profile_exits_2_listing_valid_names() {
    for sub in ["scan", "dry-run", "encode-one"] {
        let env = CliEnv::new().with_profile("YouTube 4K");
        let input = env.touch_media("clip.avi", b"not a video");

        let out = env.run_on_media(sub);

        assert_eq!(out.status.code(), Some(2), "{sub}: {}", stderr(&out));
        let err = stderr(&out);
        assert!(err.contains("unknown profile 'YouTube 4K'"), "{sub}: {err}");
        assert!(
            err.contains("1080p Shrinker") && err.contains("vp9-good"),
            "{sub}: {err}"
        );
        assert_eq!(std::fs::read(&input).unwrap(), b"not a video");
        assert_eq!(std::fs::read_dir(env.media()).unwrap().count(), 1, "{sub}");
    }
}

/// dry-run must print exactly what the encode path would build for each
/// builtin: same builder, same resolved profile, correct output extension.
#[test]
fn dry_run_matches_library_command_for_every_builtin() {
    for name in Profile::builtin_names() {
        let env = CliEnv::new().with_profile(&name);
        let input = env.touch_media("clip.avi", b"not a video");

        let out = env.run_on_media("dry-run");
        assert!(out.status.success(), "{name}: {}", stderr(&out));
        let printed = stdout(&out);

        let profile = Profile::get_builtin(&name).unwrap();
        let output = derive_output_path(&input, &profile, None, None, None);
        assert_eq!(
            output.extension().and_then(|e| e.to_str()),
            Some(profile.container.as_str())
        );
        let job = VideoJob::new(input.clone(), output, name.clone());
        for cmd in build_ffmpeg_cmds_with_profile(&job, None, &profile) {
            let expected = format!("{:?}", cmd);
            assert!(
                printed.contains(&expected),
                "{name}:\n{printed}\nexpected:\n{expected}"
            );
        }
    }
}

#[test]
fn dry_run_1080p_shrinker_uses_svtav1_and_mp4() {
    let env = CliEnv::new().with_profile("1080p Shrinker");
    env.touch_media("clip.avi", b"not a video");

    let out = env.run_on_media("dry-run");

    assert!(out.status.success(), "{}", stderr(&out));
    let printed = stdout(&out);
    assert!(printed.contains("\"-c:v\" \"libsvtav1\""), "{printed}");
    assert!(printed.contains("clip.mp4\""), "{printed}");
    assert!(!printed.contains("libvpx-vp9"), "{printed}");
}

#[test]
fn scan_1080p_shrinker_plans_mp4() {
    let env = CliEnv::new().with_profile("1080p Shrinker");
    let input = env.touch_media("clip.avi", b"not a video");

    let out = env.run_on_media("scan");

    assert!(out.status.success(), "{}", stderr(&out));
    let expected = format!(
        "{} -> {}",
        input.display(),
        env.media().join("clip.mp4").display()
    );
    assert!(stdout(&out).contains(&expected), "{}", stdout(&out));
}

#[test]
fn encode_one_empty_dir_exits_3() {
    let env = CliEnv::new().with_profile("vp9-good");

    let out = env.run_on_media("encode-one");

    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
}

#[test]
fn encode_one_all_skipped_exits_3_and_leaves_inputs() {
    let env = CliEnv::new().with_profile("vp9-good");
    // clip.avi -> clip.webm already exists; clip.webm -> itself (same-file guard).
    let avi = env.touch_media("clip.avi", b"avi bytes");
    let webm = env.touch_media("clip.webm", b"webm bytes");

    let out = env.run_on_media("encode-one");

    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    assert_eq!(std::fs::read(&avi).unwrap(), b"avi bytes");
    assert_eq!(std::fs::read(&webm).unwrap(), b"webm bytes");
    assert_eq!(std::fs::read_dir(env.media()).unwrap().count(), 2);
}

#[test]
fn encode_one_picks_the_pending_job_and_exits_1_on_failure() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.avi", b"skipped: output exists");
    env.touch_media("a.webm", b"existing output");
    env.touch_media("b.avi", b"pending but not a real video");

    let out = env.run_on_media("encode-one");

    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    let all = format!("{}{}", stdout(&out), stderr(&out));
    assert!(all.contains("b.avi"), "{all}");
    assert!(!all.contains("a.avi"), "{all}");
    assert!(!env.media().join("b.webm").exists());
    assert!(files_with_prefix(&env.media(), ".ffdash_tmp_").is_empty());
}

#[test]
fn encode_one_real_clip_exits_0() {
    if !is_ffmpeg_available() {
        eprintln!("Skipping test: FFmpeg not available");
        return;
    }
    let env = CliEnv::new().with_profile("vp9-good");
    generate_test_video(&env.media().join("clip.mp4"), 0.5, 160, 120).unwrap();

    let out = env.run_on_media("encode-one");

    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(env.media().join("clip.webm").is_file());
    assert!(files_with_prefix(&env.media(), ".ffdash_tmp_").is_empty());
}
