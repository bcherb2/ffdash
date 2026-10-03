use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Command;

#[derive(Debug, Deserialize)]
struct FfprobeFormat {
    duration: Option<String>,
    #[serde(default)]
    size: Option<String>,
    #[serde(default)]
    bit_rate: Option<String>,
    #[serde(default)]
    format_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FfprobeStreamDisposition {
    #[serde(default)]
    attached_pic: u8,
}

#[derive(Debug, Default, Deserialize)]
struct FfprobeTags {
    #[serde(default)]
    language: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FfprobeStream {
    #[serde(default)]
    index: Option<u32>,
    codec_name: Option<String>,
    codec_type: Option<String>,
    #[serde(default)]
    disposition: Option<FfprobeStreamDisposition>,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    avg_frame_rate: Option<String>,
    #[serde(default)]
    r_frame_rate: Option<String>,
    #[serde(default)]
    pix_fmt: Option<String>,
    #[serde(default)]
    bits_per_raw_sample: Option<String>,
    #[serde(default)]
    color_transfer: Option<String>,
    #[serde(default)]
    channels: Option<u32>,
    #[serde(default)]
    tags: Option<FfprobeTags>,
}

impl FfprobeStream {
    /// Returns true if this stream is an attached picture (e.g., album art / thumbnail)
    fn is_attached_pic(&self) -> bool {
        self.disposition
            .as_ref()
            .is_some_and(|d| d.attached_pic != 0)
    }
}

#[derive(Debug, Deserialize)]
struct FfprobeOutput {
    format: FfprobeFormat,
    #[serde(default)]
    streams: Vec<FfprobeStream>,
}

/// Input file info from one ffprobe call. Video fields describe the first
/// video stream that is not an attached picture (cover art).
#[derive(Debug, Clone, Default, Serialize)]
pub struct InputInfo {
    pub duration_s: Option<f64>,
    pub size_bytes: Option<u64>,
    pub bitrate_bps: Option<u64>,
    pub format_name: Option<String>,
    pub video_codec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub pix_fmt: Option<String>,
    pub bit_depth: Option<u32>,
    pub color_transfer: Option<String>,
    /// PQ (`smpte2084`) or HLG (`arib-std-b67`) transfer.
    pub hdr: bool,
    pub streams: Vec<StreamInfo>,
}

/// One stream of a probed file.
#[derive(Debug, Clone, Default, Serialize)]
pub struct StreamInfo {
    pub index: Option<u32>,
    /// ffprobe `codec_type`: video, audio, subtitle, data, attachment.
    pub kind: Option<String>,
    pub codec: Option<String>,
    pub language: Option<String>,
    pub channels: Option<u32>,
    pub attached_pic: bool,
}

/// Check if ffmpeg is available and return its version
pub fn ffmpeg_version() -> Result<String> {
    // Lest we forget: skipping this probe once shipped "/dev/null" as a feature
    let output = Command::new("ffmpeg")
        .arg("-version")
        .output()
        .context("Failed to execute ffmpeg. Is ffmpeg installed and in PATH?")?;

    if !output.status.success() {
        anyhow::bail!("ffmpeg command failed with status: {}", output.status);
    }

    let version_output = String::from_utf8_lossy(&output.stdout);
    let first_line = version_output.lines().next().unwrap_or("Unknown version");

    Ok(first_line.to_string())
}

/// Check if ffmpeg has the libvmaf filter available
pub fn vmaf_filter_available() -> bool {
    let output = Command::new("ffmpeg")
        .arg("-hide_banner")
        .arg("-filters")
        .output();

    match output {
        Ok(out) if out.status.success() => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            stdout.contains("libvmaf")
        }
        _ => false,
    }
}

/// Check if ffprobe is available
pub fn ffprobe_version() -> Result<String> {
    let output = Command::new("ffprobe")
        .arg("-version")
        .output()
        .context("Failed to execute ffprobe. Is ffprobe installed and in PATH?")?;

    if !output.status.success() {
        anyhow::bail!("ffprobe command failed with status: {}", output.status);
    }

    let version_output = String::from_utf8_lossy(&output.stdout);
    let first_line = version_output.lines().next().unwrap_or("Unknown version");

    Ok(first_line.to_string())
}

/// Probe a video file to get its duration in seconds
pub fn probe_duration(path: &Path) -> Result<f64> {
    let output = crate::engine::signals::output_tracked(
        Command::new("ffprobe")
            .arg("-v")
            .arg("quiet")
            .arg("-print_format")
            .arg("json")
            .arg("-show_format")
            .arg(path),
    )
    .context("Failed to execute ffprobe")?;

    if !output.status.success() {
        anyhow::bail!(
            "ffprobe failed for {}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let json_str = String::from_utf8_lossy(&output.stdout);
    let probe: FfprobeOutput =
        serde_json::from_str(&json_str).context("Failed to parse ffprobe JSON output")?;

    let duration_str = probe
        .format
        .duration
        .context("No duration found in ffprobe output")?;

    let duration = duration_str
        .parse::<f64>()
        .context("Failed to parse duration as float")?;

    Ok(duration)
}

/// Probe a video file (duration, codec, geometry, streams) in one ffprobe call
pub fn probe_input_info(path: &Path) -> Result<InputInfo> {
    let output = crate::engine::signals::output_tracked(
        Command::new("ffprobe")
            .arg("-v")
            .arg("quiet")
            .arg("-print_format")
            .arg("json")
            .arg("-show_format")
            .arg("-show_streams")
            .arg(path),
    )
    .context("Failed to execute ffprobe")?;

    if !output.status.success() {
        anyhow::bail!(
            "ffprobe failed for {}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    parse_ffprobe_input_info(&String::from_utf8_lossy(&output.stdout))
}

/// Check whether two paths refer to the same file.
///
/// Handles the case where the output doesn't exist yet by canonicalizing the
/// parent directory and comparing with the canonical input path.
/// Falls back to raw path comparison if canonicalization fails entirely.
pub fn paths_are_same_file(a: &Path, b: &Path) -> bool {
    // Fast path: both exist and canonicalize succeeds
    if let (Ok(ca), Ok(cb)) = (a.canonicalize(), b.canonicalize()) {
        return ca == cb;
    }
    // Output may not exist yet — canonicalize parent + filename
    if let (Ok(ca), Some(b_parent), Some(b_name)) = (a.canonicalize(), b.parent(), b.file_name()) {
        if let Ok(cb_parent) = b_parent.canonicalize() {
            return ca == cb_parent.join(b_name);
        }
    }
    // Symmetric: also try the other direction
    if let (Ok(cb), Some(a_parent), Some(a_name)) = (b.canonicalize(), a.parent(), a.file_name()) {
        if let Ok(ca_parent) = a_parent.canonicalize() {
            return cb == ca_parent.join(a_name);
        }
    }
    // Last resort: raw comparison
    a == b
}

/// Parse `ffprobe -show_format -show_streams` JSON into [`InputInfo`]
pub fn parse_ffprobe_input_info(json: &str) -> Result<InputInfo> {
    let probe: FfprobeOutput =
        serde_json::from_str(json).context("Failed to parse ffprobe JSON")?;

    let num = |s: &Option<String>| s.as_deref().and_then(|s| s.parse::<u64>().ok());
    let fraction = |s: &Option<String>| {
        s.as_deref()
            .and_then(crate::engine::probe::parse_fraction)
            .filter(|f| f.is_finite() && *f > 0.0)
    };

    // Files with embedded cover art (e.g., MJPEG or PNG thumbnails) may have the
    // thumbnail as stream 0, which would report the wrong codec and bypass skip logic.
    let video = probe
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("video") && !s.is_attached_pic());
    let color_transfer = video.and_then(|v| v.color_transfer.clone());
    let hdr = matches!(
        color_transfer.as_deref(),
        Some("smpte2084") | Some("arib-std-b67")
    );

    Ok(InputInfo {
        duration_s: probe
            .format
            .duration
            .as_deref()
            .and_then(|s| s.parse::<f64>().ok()),
        size_bytes: num(&probe.format.size),
        bitrate_bps: num(&probe.format.bit_rate),
        format_name: probe.format.format_name.clone(),
        video_codec: video.and_then(|v| v.codec_name.clone()),
        width: video.and_then(|v| v.width),
        height: video.and_then(|v| v.height),
        fps: video.and_then(|v| fraction(&v.avg_frame_rate).or_else(|| fraction(&v.r_frame_rate))),
        pix_fmt: video.and_then(|v| v.pix_fmt.clone()),
        bit_depth: video
            .and_then(|v| num(&v.bits_per_raw_sample))
            .and_then(|d| u32::try_from(d).ok()),
        color_transfer,
        hdr,
        streams: probe
            .streams
            .iter()
            .map(|s| StreamInfo {
                index: s.index,
                kind: s.codec_type.clone(),
                codec: s.codec_name.clone(),
                language: s.tags.as_ref().and_then(|t| t.language.clone()),
                channels: s.channels,
                attached_pic: s.is_attached_pic(),
            })
            .collect(),
    })
}

/// Parse duration from ffprobe JSON string (for testing)
pub fn parse_ffprobe_duration(json: &str) -> Result<f64> {
    let probe: FfprobeOutput =
        serde_json::from_str(json).context("Failed to parse ffprobe JSON")?;

    let duration_str = probe.format.duration.context("No duration found in JSON")?;

    duration_str
        .parse::<f64>()
        .context("Failed to parse duration as float")
}

#[cfg(test)]
mod tests {
    use super::*;

    const H264_WITH_EXTRAS: &str = r#"{
        "streams": [
            {"index": 0, "codec_name": "mjpeg", "codec_type": "video", "width": 600, "height": 600,
             "disposition": {"attached_pic": 1}},
            {"index": 1, "codec_name": "h264", "codec_type": "video", "width": 1920, "height": 1080,
             "avg_frame_rate": "30000/1001", "r_frame_rate": "30000/1001", "pix_fmt": "yuv420p",
             "bits_per_raw_sample": "8", "color_transfer": "bt709", "disposition": {"attached_pic": 0}},
            {"index": 2, "codec_name": "aac", "codec_type": "audio", "channels": 2,
             "tags": {"language": "eng"}},
            {"index": 3, "codec_name": "subrip", "codec_type": "subtitle", "tags": {"language": "fre"}}
        ],
        "format": {"duration": "60.060000", "size": "15000000", "bit_rate": "1998001",
                   "format_name": "matroska,webm"}
    }"#;

    const HEVC_HDR10: &str = r#"{
        "streams": [
            {"index": 0, "codec_name": "hevc", "codec_type": "video", "width": 3840, "height": 2160,
             "avg_frame_rate": "0/0", "r_frame_rate": "24000/1001", "pix_fmt": "yuv420p10le",
             "bits_per_raw_sample": "10", "color_transfer": "smpte2084"}
        ],
        "format": {"duration": "10.0"}
    }"#;

    #[test]
    fn parses_video_geometry_from_the_first_non_cover_stream() {
        let info = parse_ffprobe_input_info(H264_WITH_EXTRAS).unwrap();
        assert_eq!(info.video_codec.as_deref(), Some("h264"));
        assert_eq!((info.width, info.height), (Some(1920), Some(1080)));
        assert!((info.fps.unwrap() - 29.97).abs() < 0.01);
        assert_eq!(info.bit_depth, Some(8));
        assert!(!info.hdr);
        assert_eq!(info.size_bytes, Some(15_000_000));
        assert_eq!(info.bitrate_bps, Some(1_998_001));
        assert_eq!(info.streams.len(), 4);
        assert!(info.streams[0].attached_pic);
        assert_eq!(info.streams[2].channels, Some(2));
        assert_eq!(info.streams[2].language.as_deref(), Some("eng"));
        insta::assert_json_snapshot!(info);
    }

    #[test]
    fn hdr10_hevc_reports_hdr_and_falls_back_to_r_frame_rate() {
        let info = parse_ffprobe_input_info(HEVC_HDR10).unwrap();
        assert!(info.hdr);
        assert_eq!(info.bit_depth, Some(10));
        assert_eq!(info.color_transfer.as_deref(), Some("smpte2084"));
        assert!((info.fps.unwrap() - 23.976).abs() < 0.01);
        assert_eq!(info.size_bytes, None);
        assert_eq!(info.streams.len(), 1);
    }
}
