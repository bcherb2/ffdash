use super::ffmpeg_cmd::TEMP_OUTPUT_PREFIX;
use super::ffmpeg_info::{paths_are_same_file, probe_input_info};
use super::log::write_debug_log;
use super::profile::{Profile, derive_output_path};
use super::types::{JobStatus, VideoJob};
use anyhow::Result;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

/// Default video file extensions to scan for
const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mkv", "webm", "mov", "avi", "flv", "m4v", "wmv"];

/// `last_error` of a job skipped because its output path is its input path.
pub const SKIP_SAME_AS_INPUT_MSG: &str = "Output path same as input — enable overwrite to re-encode in place (temp file safety protects the original)";

/// `last_error` prefix of a job skipped because the input is already VP9/AV1.
pub const ALREADY_ENCODED_PREFIX: &str = "Already ";

/// Machine-readable reason a job is Skipped (`None` if it is not):
/// `same_as_input`, `already_target_codec` or `output_exists`.
pub fn skip_reason(job: &VideoJob) -> Option<&'static str> {
    if job.status != JobStatus::Skipped {
        return None;
    }
    Some(match job.last_error.as_deref() {
        Some(SKIP_SAME_AS_INPUT_MSG) => "same_as_input",
        Some(msg) if msg.starts_with(ALREADY_ENCODED_PREFIX) => "already_target_codec",
        _ => "output_exists",
    })
}

/// Check if a path has a video file extension
pub fn is_video_file(path: &Path) -> bool {
    if let Some(ext) = path.extension() {
        if let Some(ext_str) = ext.to_str() {
            return VIDEO_EXTENSIONS.contains(&ext_str.to_lowercase().as_str());
        }
    }
    false
}

/// Scan a directory recursively for video files and invoke a callback for each file found
pub fn scan_streaming<F>(root: &Path, mut on_file: F) -> Result<()>
where
    F: FnMut(PathBuf),
{
    // Memo from ops: when we followed links, someone archived /proc into git
    for entry in WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        let path = entry.path();

        // Skip temporary VMAF calibration directories
        if path.components().any(|c| c.as_os_str() == ".ffdash_tmp") {
            continue;
        }

        // Skip in-progress (or crash-leftover) encode outputs
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with(TEMP_OUTPUT_PREFIX))
        {
            continue;
        }

        if path.is_file() && is_video_file(path) {
            on_file(path.to_path_buf());
        }
    }

    Ok(())
}

/// Scan a directory recursively for video files
pub fn scan(root: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    scan_streaming(root, |path| files.push(path))?;
    Ok(files)
}

/// Build job queue from scanned files
/// Jobs are marked as Skipped if:
/// - The file is already encoded in VP9/AV1 (when skip_vp9_av1 is true)
/// - The output file already exists (unless overwrite is true)
#[allow(clippy::too_many_arguments)]
pub fn build_job_from_path(
    input_path: PathBuf,
    profile_name: &str,
    profile: &Profile,
    overwrite: bool,
    custom_output_dir: Option<&str>,
    custom_pattern: Option<&str>,
    custom_container: Option<&str>,
    skip_vp9_av1: bool,
) -> VideoJob {
    let output_path = derive_output_path(
        &input_path,
        profile,
        custom_output_dir,
        custom_pattern,
        custom_container,
    );
    let mut job = VideoJob::new(
        input_path.clone(),
        output_path.clone(),
        profile_name.to_string(),
    );

    // Set overwrite flag
    job.overwrite = overwrite;

    // Safety: block in-place encoding unless overwrite is enabled (temp file safety protects the original)
    if !overwrite && paths_are_same_file(&input_path, &output_path) {
        job.status = JobStatus::Skipped;
        job.last_error = Some(SKIP_SAME_AS_INPUT_MSG.to_string());
        let _ = write_debug_log(&format!(
            "Skipping {}: output path is the same as input",
            input_path.display(),
        ));
        return job;
    }

    // Probe input info (duration and codec) in one ffprobe call
    let input_info = match probe_input_info(&input_path) {
        Ok(info) => Some(info),
        Err(e) => {
            let _ = write_debug_log(&format!(
                "ffprobe failed for {}: {}",
                input_path.display(),
                e
            ));
            None
        }
    };
    job.duration_s = input_info.as_ref().and_then(|i| i.duration_s);

    // Skip detection: check codec before output-exists check so skip reason is accurate
    if skip_vp9_av1 {
        if let Some(ref info) = input_info {
            if let Some(ref codec) = info.video_codec {
                let codec_lower = codec.to_lowercase();
                if codec_lower == "vp9" || codec_lower == "av1" {
                    job.status = JobStatus::Skipped;
                    job.last_error = Some(format!(
                        "{}{} encoded",
                        ALREADY_ENCODED_PREFIX,
                        codec.to_uppercase()
                    ));
                    let _ = write_debug_log(&format!(
                        "Skipping {}: already encoded as {}",
                        input_path.display(),
                        codec
                    ));
                    return job;
                }
            }
        }
    }

    // Skip detection: if output exists and overwrite is disabled, mark as Skipped
    if !overwrite && output_path.exists() {
        job.status = JobStatus::Skipped;
    }

    job
}

#[allow(clippy::too_many_arguments)]
pub fn build_job_queue(
    files: Vec<PathBuf>,
    profile_name: &str,
    profile: &Profile,
    overwrite: bool,
    custom_output_dir: Option<&str>,
    custom_pattern: Option<&str>,
    custom_container: Option<&str>,
    skip_vp9_av1: bool,
) -> Vec<VideoJob> {
    files
        .into_iter()
        .map(|input_path| {
            build_job_from_path(
                input_path,
                profile_name,
                profile,
                overwrite,
                custom_output_dir,
                custom_pattern,
                custom_container,
                skip_vp9_av1,
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skipped(last_error: Option<&str>) -> VideoJob {
        let mut job = VideoJob::new("in.mp4".into(), "in.webm".into(), "vp9-good".into());
        job.status = JobStatus::Skipped;
        job.last_error = last_error.map(str::to_string);
        job
    }

    #[test]
    fn skip_reason_classifies_each_skip() {
        let pending = VideoJob::new("in.mp4".into(), "in.webm".into(), "vp9-good".into());
        assert_eq!(skip_reason(&pending), None);
        assert_eq!(
            skip_reason(&skipped(Some(SKIP_SAME_AS_INPUT_MSG))),
            Some("same_as_input")
        );
        assert_eq!(
            skip_reason(&skipped(Some("Already AV1 encoded"))),
            Some("already_target_codec")
        );
        assert_eq!(skip_reason(&skipped(None)), Some("output_exists"));
        assert_eq!(
            skip_reason(&skipped(Some(
                "Output already exists (detected at dispatch)"
            ))),
            Some("output_exists")
        );
    }

    #[test]
    fn scan_skips_exactly_the_temp_output_prefix() {
        let dir = tempfile::TempDir::new().unwrap();
        for name in [
            "movie.mp4",
            ".ffdash_tmp_movie.webm",
            ".ffdash_tmpfoo.mp4",
            ".hidden.mp4",
        ] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/.ffdash_tmp_nested.mkv"), b"x").unwrap();

        let mut found: Vec<String> = scan(dir.path())
            .unwrap()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        found.sort();

        assert_eq!(found, [".ffdash_tmpfoo.mp4", ".hidden.mp4", "movie.mp4"]);
    }
}
