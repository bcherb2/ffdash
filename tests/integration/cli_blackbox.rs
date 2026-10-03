//! Black-box tests that run the real `ffdash` binary via `common::cli::CliEnv`.

use crate::common::cli::{CliEnv, files_with_prefix, stderr, stdout};
use crate::common::ffmpeg_runner::{generate_test_video, is_ffmpeg_available};
use ffdash::engine::core::{Profile, VideoJob, build_ffmpeg_cmds_with_profile, derive_output_path};

/// The argv of every command a human `dry-run` printed (shell-quoted lines,
/// passes joined by ` && \`), skipping the header and `# skipped` lines.
fn dry_run_argvs(printed: &str) -> Vec<Vec<String>> {
    printed
        .lines()
        .filter(|l| !l.starts_with("Dry run: ") && !l.starts_with('#'))
        .map(|l| shlex::split(l.trim_end_matches(" && \\")).expect("shell-quoted line"))
        .collect()
}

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
        let printed_argvs = dry_run_argvs(&printed);
        for cmd in build_ffmpeg_cmds_with_profile(&job, None, &profile) {
            let expected: Vec<String> = std::iter::once(cmd.get_program())
                .chain(cmd.get_args())
                .map(|s| s.to_string_lossy().into_owned())
                .collect();
            assert!(
                printed_argvs.contains(&expected),
                "{name}:\n{printed}\nexpected:\n{expected:?}"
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
    let argvs = dry_run_argvs(&printed);
    assert_eq!(argvs.len(), 1, "{printed}");
    let argv = &argvs[0];
    assert!(
        argv.windows(2).any(|w| w == ["-c:v", "libsvtav1"]),
        "{printed}"
    );
    assert!(argv.last().unwrap().ends_with("clip.mp4"), "{printed}");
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
    // Nothing besides the inputs and the run lock (which is never unlinked).
    let mut names: Vec<String> = std::fs::read_dir(env.media())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, [".ffdash.lock", "clip.avi", "clip.webm"]);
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

/// Start `encode-one` on a 60s clip, wait until ffmpeg is writing the temp
/// output, deliver `sig` to ffdash only, and check the shutdown contract.
#[cfg(target_os = "linux")]
fn encode_one_interrupted_by(sig: i32) {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    if !is_ffmpeg_available() {
        eprintln!("Skipping test: FFmpeg not available");
        return;
    }
    let env = CliEnv::new().with_profile("vp9-good");
    generate_test_video(&env.media().join("clip.mp4"), 60.0, 320, 240).unwrap();
    let media = env.media();

    let mut child = env
        .command()
        .arg("encode-one")
        .arg(&media)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(30);
    while files_with_prefix(&media, ".ffdash_tmp_").is_empty() {
        assert!(Instant::now() < deadline, "encode never started");
        assert!(
            child.try_wait().unwrap().is_none(),
            "encode-one exited early"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    let sent = Instant::now();
    unsafe {
        libc::kill(child.id() as i32, sig);
    }
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        assert!(
            sent.elapsed() < Duration::from_secs(10),
            "no exit within 10s"
        );
        std::thread::sleep(Duration::from_millis(50));
    };

    assert_eq!(status.code(), Some(128 + sig));
    assert!(
        files_with_prefix(&media, ".ffdash_tmp_").is_empty(),
        "temp left"
    );
    assert!(
        !media.join("clip.webm").exists(),
        "cancelled encode was published"
    );
    let ps = std::process::Command::new("ps")
        .args(["-eo", "pid=,args="])
        .output()
        .unwrap();
    let media_str = media.to_string_lossy().into_owned();
    let orphans: Vec<String> = String::from_utf8_lossy(&ps.stdout)
        .lines()
        .filter(|l| l.contains(&media_str))
        .map(str::to_string)
        .collect();
    assert!(orphans.is_empty(), "orphaned children: {orphans:?}");
}

#[cfg(target_os = "linux")]
#[test]
fn encode_one_sigterm_exits_143_and_cleans_up() {
    encode_one_interrupted_by(libc::SIGTERM);
}

#[cfg(target_os = "linux")]
#[test]
fn encode_one_sighup_exits_129_and_cleans_up() {
    encode_one_interrupted_by(libc::SIGHUP);
}

#[test]
fn check_ffmpeg_without_ffmpeg_on_path_exits_1() {
    let env = CliEnv::new();

    let out = env
        .command()
        .arg("check-ffmpeg")
        .env("PATH", "")
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
}

#[test]
fn check_vaapi_with_failed_preflight_exits_1() {
    let env = CliEnv::new();

    // No ffmpeg/vainfo reachable: the VAAPI and encoder checks must FAIL.
    let out = env
        .command()
        .arg("check-vaapi")
        .env("PATH", "")
        .output()
        .unwrap();

    assert!(
        stdout(&out).contains("FFmpeg vp9_vaapi: FAIL"),
        "{}",
        stdout(&out)
    );
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
}
