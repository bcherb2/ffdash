//! `ffdash doctor`: one call answering "can this host run profile P into DIR".
//!
//! Each check is ok, warn (degraded but works) or fail. Exit 0 iff nothing
//! failed. Nothing here creates the config file.

use crate::app::select_profile_name;
use crate::{exit_code, output};
use ffdash::config::Config;
use ffdash::engine::core::{Codec, Profile, log};
use ffdash::engine::{self, hardware};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Encoders reported in `facts.encoders`; the first three are software.
const ENCODERS: &[&str] = &[
    "libvpx-vp9",
    "libsvtav1",
    "libaom-av1",
    "vp9_qsv",
    "vp9_vaapi",
    "av1_qsv",
    "av1_nvenc",
    "av1_vaapi",
];
const SOFTWARE_ENCODERS: &[&str] = &["libvpx-vp9", "libsvtav1", "libaom-av1"];

#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
enum Status {
    Ok,
    Warn,
    Fail,
}

#[derive(Serialize)]
struct Check {
    name: &'static str,
    status: Status,
    message: String,
}

fn check(name: &'static str, status: Status, message: impl Into<String>) -> Check {
    Check {
        name,
        status,
        message: message.into(),
    }
}

#[derive(Serialize, Default)]
struct Facts {
    ffmpeg_version: Option<String>,
    ffprobe_version: Option<String>,
    encoders: BTreeMap<&'static str, bool>,
    vmaf_filter: bool,
    render_device: Option<String>,
    gpu_vendor: Option<String>,
    gpu_model: Option<String>,
    huc_loaded: bool,
    config_path: Option<String>,
    profiles_dir: Option<String>,
    log_dir: Option<String>,
    profile: Option<String>,
}

#[derive(Serialize)]
struct Report {
    ready: bool,
    checks: Vec<Check>,
    facts: Facts,
}

fn ready(checks: &[Check]) -> bool {
    checks.iter().all(|c| c.status != Status::Fail)
}

fn lossy(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Read the config file without creating it: missing → warn (defaults
/// apply), unreadable or invalid → fail.
fn config_state(path: &Path) -> (Status, String, Option<Config>) {
    match std::fs::read_to_string(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (
            Status::Warn,
            format!("{} not found; using defaults", path.display()),
            None,
        ),
        Err(e) => (Status::Fail, format!("{}: {}", path.display(), e), None),
        Ok(text) => match toml::from_str::<Config>(&text) {
            Ok(cfg) => (Status::Ok, lossy(path), Some(cfg)),
            Err(e) => (
                Status::Fail,
                format!("{} is invalid: {}", path.display(), e),
                None,
            ),
        },
    }
}

/// Create and remove a probe file in `dir`.
fn writable(dir: &Path, probe: &str) -> std::io::Result<()> {
    let path = dir.join(probe);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    std::fs::remove_file(&path)
}

fn tools(checks: &mut Vec<Check>, facts: &mut Facts) {
    facts.ffmpeg_version = engine::ffmpeg_version().ok();
    facts.ffprobe_version = engine::ffprobe_version().ok();
    for (name, version) in [
        ("ffmpeg", &facts.ffmpeg_version),
        ("ffprobe", &facts.ffprobe_version),
    ] {
        checks.push(match version {
            Some(v) => check(name, Status::Ok, v.clone()),
            None => check(name, Status::Fail, format!("{} not found on PATH", name)),
        });
    }

    facts.encoders = ENCODERS
        .iter()
        .map(|&e| (e, hardware::ffmpeg_encoder_listed(e)))
        .collect();
    let available: Vec<&str> = ENCODERS
        .iter()
        .copied()
        .filter(|e| facts.encoders[e])
        .collect();
    let software = SOFTWARE_ENCODERS.iter().any(|e| facts.encoders[e]);
    checks.push(check(
        "encoders",
        if software { Status::Ok } else { Status::Fail },
        if available.is_empty() {
            "no VP9/AV1 encoders found".to_string()
        } else {
            available.join(", ")
        },
    ));
}

/// Checks that depend on the selected profile (`None` if it did not resolve).
fn profile_dependent(checks: &mut Vec<Check>, facts: &mut Facts, profile: Option<&Profile>) {
    facts.vmaf_filter = engine::vmaf_filter_available();
    let wants_vmaf = profile.is_some_and(|p| p.vmaf_enabled);
    checks.push(match (facts.vmaf_filter, wants_vmaf) {
        (true, _) => check("vmaf", Status::Ok, "libvmaf filter available"),
        (false, true) => check(
            "vmaf",
            Status::Warn,
            "profile uses VMAF calibration but libvmaf is missing; baseline quality will be used",
        ),
        (false, false) => check("vmaf", Status::Ok, "libvmaf missing (not used by profile)"),
    });

    let preflight = hardware::run_preflight();
    facts.render_device = hardware::detect_render_device();
    facts.gpu_vendor = Some(format!("{:?}", preflight.gpu_vendor).to_lowercase());
    facts.gpu_model = preflight.gpu_model.clone();
    facts.huc_loaded = hardware::check_huc_loaded();
    let hw_ok = |p: &Profile| match p.codec {
        Codec::Vp9(_) => preflight.available || hardware::check_vp9_qsv_available(),
        Codec::Av1(_) => {
            hardware::check_av1_qsv_available()
                || hardware::check_av1_nvenc_available()
                || hardware::check_av1_vaapi_available()
        }
    };
    checks.push(match profile {
        Some(p) if p.use_hardware_encoding && !hw_ok(p) => check(
            "hardware",
            Status::Warn,
            "profile wants hardware encoding but none is usable; it will fall back to software",
        ),
        Some(p) if p.use_hardware_encoding => {
            check("hardware", Status::Ok, "hardware encoder available")
        }
        _ => check("hardware", Status::Ok, "software encoding"),
    });
}

pub fn run(
    dir: Option<&Path>,
    profile_flag: Option<&str>,
    json: bool,
    log_dir: Option<&Path>,
) -> i32 {
    let mut checks = Vec::new();
    let mut facts = Facts::default();
    tools(&mut checks, &mut facts);

    let (config_check, config) = match Config::config_path() {
        Ok(path) => {
            facts.config_path = Some(lossy(&path));
            let (status, message, cfg) = config_state(&path);
            (check("config", status, message), cfg)
        }
        Err(e) => (check("config", Status::Fail, format!("{:#}", e)), None),
    };
    let config = config.unwrap_or_default();

    let profiles_check =
        match Profile::profiles_dir().and_then(|d| Ok((Profile::scan_saved(&d)?, d))) {
            Ok((saved, dir)) => {
                facts.profiles_dir = Some(lossy(&dir));
                let corrupt: Vec<String> = saved
                    .iter()
                    .filter(|e| e.profile.is_err())
                    .map(|e| lossy(&e.file))
                    .collect();
                if corrupt.is_empty() {
                    check(
                        "profiles_dir",
                        Status::Ok,
                        format!("{} saved profile(s)", saved.len()),
                    )
                } else {
                    check(
                        "profiles_dir",
                        Status::Warn,
                        format!("corrupt: {}", corrupt.join(", ")),
                    )
                }
            }
            Err(e) => check("profiles_dir", Status::Fail, e.to_string()),
        };

    let env = std::env::var("FFDASH_PROFILE").ok();
    let name = select_profile_name(profile_flag, env.as_deref(), &config.defaults.profile);
    facts.profile = Some(name.clone());
    let (profile_check, profile) = match Profile::resolve(&name) {
        Ok(p) => {
            let hw = engine::validate::HardwareAvailability::default();
            let c = match engine::validate::validate_profile(&p, hw) {
                Ok(()) => check(
                    "profile",
                    Status::Ok,
                    format!("'{}' resolves and validates", name),
                ),
                Err(errors) => check(
                    "profile",
                    Status::Fail,
                    errors
                        .iter()
                        .map(|e| format!("[{}] {}: {}", e.encoder, e.field, e.message))
                        .collect::<Vec<_>>()
                        .join("; "),
                ),
            };
            (c, Some(p))
        }
        Err(e) => (check("profile", Status::Fail, e.to_string()), None),
    };
    profile_dependent(&mut checks, &mut facts, profile.as_ref());
    checks.extend([config_check, profiles_check, profile_check]);

    let out_dir = dir
        .map(Path::to_path_buf)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let probe = format!(".ffdash_doctor_{}", std::process::id());
    checks.push(match writable(&out_dir, &probe) {
        Ok(()) => check("output_dir", Status::Ok, lossy(&out_dir)),
        Err(e) => check(
            "output_dir",
            Status::Fail,
            format!("{}: {}", out_dir.display(), e),
        ),
    });

    let logs = log::log_dir()
        .map(Path::to_path_buf)
        .or_else(|| log_dir.map(Path::to_path_buf))
        .or_else(log::default_log_dir);
    facts.log_dir = logs.as_deref().map(lossy);
    checks.push(match &logs {
        Some(d) => match std::fs::create_dir_all(d).and_then(|_| writable(d, &probe)) {
            Ok(()) => check("log_dir", Status::Ok, lossy(d)),
            Err(e) => check("log_dir", Status::Fail, format!("{}: {}", d.display(), e)),
        },
        None => check(
            "log_dir",
            Status::Warn,
            "no log dir; logging to ./ffdash.log",
        ),
    });

    let report = Report {
        ready: ready(&checks),
        checks,
        facts,
    };
    if json {
        output::emit(&report);
    } else {
        for c in &report.checks {
            let tag = match c.status {
                Status::Ok => "[ OK ]",
                Status::Warn => "[WARN]",
                Status::Fail => "[FAIL]",
            };
            println!("{} {:<13}{}", tag, c.name, c.message);
        }
        println!("{}", if report.ready { "Ready." } else { "Not ready." });
    }
    if report.ready {
        exit_code::SUCCESS
    } else {
        exit_code::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_iff_no_fail() {
        let warn = || check("a", Status::Warn, "");
        let ok = || check("b", Status::Ok, "");
        assert!(ready(&[]));
        assert!(ready(&[ok(), warn()]));
        assert!(!ready(&[ok(), check("c", Status::Fail, ""), warn()]));
    }

    #[test]
    fn config_state_missing_valid_invalid() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("config.toml");

        let (status, _, cfg) = config_state(&path);
        assert_eq!(status, Status::Warn);
        assert!(cfg.is_none());
        assert!(!path.exists(), "doctor must not create the config");

        std::fs::write(&path, "[defaults]\nprofile = \"vp9-good\"\n").unwrap();
        let (status, _, cfg) = config_state(&path);
        assert_eq!(status, Status::Ok);
        assert_eq!(cfg.unwrap().defaults.profile, "vp9-good");

        std::fs::write(&path, "[defaults\nnot toml").unwrap();
        let (status, message, cfg) = config_state(&path);
        assert_eq!(status, Status::Fail);
        assert!(message.contains("invalid"), "{message}");
        assert!(cfg.is_none());
    }
}
