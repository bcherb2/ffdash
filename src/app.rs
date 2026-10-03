use crate::cli::{Cli, Commands, JobArgs};
use crate::output;
use ffdash::{config, engine, ui};
use std::path::{Path, PathBuf};
use std::process;

mod exit_code {
    pub const FAILURE: i32 = 1;
    pub const PROFILE_ERROR: i32 = 2;
    pub const NOTHING_TO_DO: i32 = 3;
}

/// Point the debug log at `--log-dir`, else the default state dir. Without
/// either the log stays in the cwd (`Ok`); `Err` names the unusable dir.
fn init_logging(flag: Option<&Path>) -> Result<(), String> {
    let Some(dir) = flag
        .map(Path::to_path_buf)
        .or_else(engine::core::log::default_log_dir)
    else {
        return Ok(());
    };
    engine::core::log::init(&dir)
        .map_err(|e| format!("cannot use log dir {}: {}", dir.display(), e))
}

/// Profile precedence for job commands: `--profile` > `FFDASH_PROFILE` > config.
/// An empty value counts as unset.
fn select_profile_name(flag: Option<&str>, env: Option<&str>, config: &str) -> String {
    [flag, env]
        .into_iter()
        .flatten()
        .find(|s| !s.is_empty())
        .unwrap_or(config)
        .to_string()
}

/// Everything a job command needs besides the root: the resolved profile and
/// the output policy, with flags already merged over config and profile.
struct JobPlan {
    profile_name: String,
    profile: engine::core::Profile,
    overwrite: bool,
    output_dir: Option<String>,
    pattern: Option<String>,
    container: Option<String>,
    skip_vp9_av1: bool,
}

/// Merge `args` over `cfg`; `Err` is a usage error (exit 2).
fn resolve_plan(args: &JobArgs, cfg: &config::Config) -> Result<JobPlan, String> {
    let (profile_name, mut profile) = match &args.profile_file {
        Some(path) => {
            let json = std::fs::read_to_string(path)
                .map_err(|e| format!("cannot read --profile-file {}: {}", path.display(), e))?;
            let mut profile: engine::core::Profile = serde_json::from_str(&json)
                .map_err(|e| format!("invalid --profile-file {}: {}", path.display(), e))?;
            profile.sync_legacy_fields();
            (profile.name.clone(), profile)
        }
        None => {
            let env = std::env::var("FFDASH_PROFILE").ok();
            let name = select_profile_name(
                args.profile.as_deref(),
                env.as_deref(),
                &cfg.defaults.profile,
            );
            let profile = engine::core::Profile::resolve(&name).map_err(|e| e.to_string())?;
            (name, profile)
        }
    };
    if args.hw {
        profile.use_hardware_encoding = true;
    } else if args.no_hw {
        profile.use_hardware_encoding = false;
    }

    let output_dir = match &args.output_dir {
        Some(dir) => Some(
            dir.to_str()
                .ok_or_else(|| format!("--output-dir is not valid UTF-8: {}", dir.display()))?
                .to_string(),
        ),
        None => None,
    };
    let skip_vp9_av1 = if args.skip_vp9_av1 {
        true
    } else if args.no_skip_vp9_av1 {
        false
    } else {
        cfg.defaults.skip_vp9_av1
    };

    Ok(JobPlan {
        profile_name,
        profile,
        overwrite: args.overwrite,
        output_dir,
        pattern: Some(
            args.filename_pattern
                .clone()
                .unwrap_or_else(|| cfg.defaults.filename_pattern.clone()),
        ),
        container: args.container.clone(),
        skip_vp9_av1,
    })
}

/// Resolve the plan for a job command, or report and exit 2.
fn require_plan(args: &JobArgs) -> JobPlan {
    let cfg = config::Config::load().unwrap_or_default();
    match resolve_plan(args, &cfg) {
        Ok(plan) => plan,
        Err(e) => {
            eprintln!("Error: {}", e);
            process::exit(exit_code::PROFILE_ERROR);
        }
    }
}

fn job_root(args: &JobArgs) -> PathBuf {
    args.directory
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

/// Scan `root` and build the job queue under `plan`.
fn plan_jobs(root: &Path, plan: &JobPlan) -> anyhow::Result<Vec<engine::VideoJob>> {
    let files = engine::scan(root)?;
    Ok(engine::build_job_queue(
        files,
        &plan.profile_name,
        &plan.profile,
        plan.overwrite,
        plan.output_dir.as_deref(),
        plan.pattern.as_deref(),
        plan.container.as_deref(),
        plan.skip_vp9_av1,
    ))
}

pub fn run(cli: Cli) {
    // Handle subcommands first
    if let Some(command) = cli.command {
        if let Err(e) = init_logging(cli.log_dir.as_deref()) {
            if matches!(command, Commands::EncodeOne { .. }) {
                eprintln!("Error: {}", e);
                process::exit(exit_code::FAILURE);
            }
            eprintln!("Warning: {}; logging to ./ffdash.log", e);
        }
        match command {
            Commands::CheckFfmpeg => handle_check_ffmpeg(),
            Commands::CheckVaapi { test_encode } => handle_check_vaapi(test_encode),
            Commands::Probe { file } => handle_probe(file),
            Commands::Scan { job } => handle_scan(&job),
            Commands::DryRun { job } => handle_dry_run(&job),
            Commands::EncodeOne { job } => handle_encode_one(&job),
            Commands::InitConfig => handle_init_config(),
            #[cfg(feature = "dev-tools")]
            Commands::SmokeTest {
                profiles,
                format,
                validate_only,
                max_frames,
                input,
                output_dir,
            } => handle_smoke_test(
                profiles,
                format,
                validate_only,
                max_frames,
                input,
                output_dir,
            ),
            #[cfg(feature = "dev-tools")]
            Commands::ValidateProfile { profiles, format } => {
                handle_validate_profile(profiles, format)
            }
        }
        return;
    }

    // Determine startup behavior from CLI flags and config
    let config = config::Config::load().unwrap_or_default();

    let autostart = if cli.autostart {
        Some(true)
    } else if cli.no_autostart {
        Some(false)
    } else {
        None // Use config default
    };

    let scan_on_launch = if cli.scan {
        Some(true)
    } else if cli.no_scan {
        Some(false)
    } else {
        None // Use config default
    };

    // Launch TUI (default behavior)
    let result = ui::run_ui_with_options(cli.directory, autostart, scan_on_launch, &config);
    // A shutdown signal already ran its cleanup inside the UI loop.
    if let Some(sig) = engine::signals::received() {
        process::exit(engine::signals::exit_code(sig));
    }
    if let Err(e) = result {
        eprintln!("Error running UI: {}", e);
        process::exit(1);
    }
}

fn handle_check_ffmpeg() {
    match engine::ffmpeg_version() {
        Ok(version) => {
            println!("ffmpeg found: {}", version);
            match engine::ffprobe_version() {
                Ok(probe_version) => {
                    println!("ffprobe found: {}", probe_version);
                    process::exit(0);
                }
                Err(e) => {
                    eprintln!("Error: {:#}", e);
                    process::exit(1);
                }
            }
        }
        Err(e) => {
            eprintln!("Error: {:#}", e);
            process::exit(1);
        }
    }
}

fn handle_check_vaapi(test_encode: bool) {
    use engine::hardware;
    use std::process::Command;

    println!("=== VAAPI Hardware Encoding Diagnostics ===\n");

    // 1. Check environment variable
    println!("1. Environment Check:");
    match std::env::var("LIBVA_DRIVERS_PATH") {
        Ok(path) => println!("   LIBVA_DRIVERS_PATH={} (set externally)", path),
        Err(_) => println!("   LIBVA_DRIVERS_PATH not set (will auto-detect)"),
    }
    println!();

    // 2. Run preflight checks
    println!("2. Preflight Checks:");
    let preflight = hardware::run_preflight();
    println!(
        "   Platform (Linux): {}",
        if preflight.platform_ok { "OK" } else { "FAIL" }
    );
    println!(
        "   GPU detected: {}",
        if preflight.gpu_detected { "OK" } else { "FAIL" }
    );
    if let Some(ref model) = preflight.gpu_model {
        println!("   GPU model: {}", model);
    }
    println!(
        "   VAAPI VP9: {}",
        if preflight.vaapi_ok { "OK" } else { "FAIL" }
    );
    println!(
        "   FFmpeg vp9_vaapi: {}",
        if preflight.encoder_ok { "OK" } else { "FAIL" }
    );
    println!();

    // 3. Show hints about HuC firmware
    println!("3. HuC Firmware:");
    let huc_loaded = hardware::check_huc_loaded();
    println!(
        "   HuC loaded: {}",
        if huc_loaded {
            "YES (OK)"
        } else {
            "NO (see docs)"
        }
    );
    println!();

    // 4. Optional test encode
    if test_encode {
        println!("4. Test Encode:");
        let sample_input = std::env::var("FFDASH_SAMPLE_INPUT").ok();
        let render_node =
            hardware::detect_render_device().unwrap_or_else(|| "/dev/dri/renderD128".to_string());
        let output_path =
            std::env::temp_dir().join(format!("ffdash_vaapi_test_{}.webm", process::id()));

        match &sample_input {
            Some(input) => println!("   Running test encode on {}", input),
            None => println!(
                "   Running test encode on a synthetic 1s source via {}",
                render_node
            ),
        }
        let status = Command::new("ffmpeg")
            .args(vaapi_test_encode_args(
                sample_input.as_deref(),
                &render_node,
                &output_path,
            ))
            .status();

        match status {
            Ok(s) if s.success() => println!("   Test encode succeeded"),
            Ok(s) => println!("   Test encode failed with status: {}", s),
            Err(e) => println!("   Failed to run ffmpeg: {}", e),
        }
        let _ = std::fs::remove_file(&output_path);
    }

    // HuC is informational; any failed preflight check fails the command.
    if !(preflight.platform_ok
        && preflight.gpu_detected
        && preflight.vaapi_ok
        && preflight.encoder_ok)
    {
        process::exit(exit_code::FAILURE);
    }
}

/// ffmpeg arguments for `check-vaapi --test-encode`. Without a sample input,
/// a synthetic lavfi source is uploaded to `render_node`; with one
/// (`FFDASH_SAMPLE_INPUT`), the sample is hardware-decoded as before.
fn vaapi_test_encode_args(
    sample_input: Option<&str>,
    render_node: &str,
    output: &std::path::Path,
) -> Vec<String> {
    let mut args: Vec<String> = vec!["-y".into()];
    match sample_input {
        Some(input) => args.extend(
            [
                "-hwaccel",
                "vaapi",
                "-hwaccel_output_format",
                "vaapi",
                "-i",
                input,
            ]
            .map(String::from),
        ),
        None => args.extend([
            "-init_hw_device".to_string(),
            format!("vaapi=va:{}", render_node),
            "-filter_hw_device".to_string(),
            "va".to_string(),
            "-f".to_string(),
            "lavfi".to_string(),
            "-i".to_string(),
            "testsrc=duration=1:size=320x240:rate=30".to_string(),
            "-vf".to_string(),
            "format=nv12,hwupload".to_string(),
        ]),
    }
    args.extend(
        [
            "-c:v",
            "vp9_vaapi",
            "-b:v",
            "0",
            "-rc_mode",
            "CQP",
            "-qp",
            "30",
        ]
        .map(String::from),
    );
    args.push(output.to_string_lossy().into_owned());
    args
}

fn handle_probe(file: std::path::PathBuf) {
    match engine::probe_duration(&file) {
        Ok(duration) => {
            println!("Duration: {:.2} seconds", duration);
        }
        Err(e) => {
            eprintln!("Error: {:#}", e);
            process::exit(1);
        }
    }
}

fn handle_scan(args: &JobArgs) {
    let plan = require_plan(args);
    let dir = job_root(args);
    if !args.json {
        println!("Scanning directory: {}", dir.display());
    }

    match plan_jobs(&dir, &plan) {
        Ok(jobs) => {
            for job in &jobs {
                if args.json {
                    output::emit(&output::JobView::new(job));
                } else {
                    println!(
                        "- {} -> {}",
                        job.input_path.display(),
                        job.output_path.display()
                    );
                }
            }
            if !args.json {
                println!("Total jobs: {}", jobs.len());
            }
        }
        Err(e) => {
            eprintln!("Error scanning directory: {:#}", e);
            process::exit(1);
        }
    }
}

#[cfg(feature = "dev-tools")]
fn handle_smoke_test(
    profiles: Vec<String>,
    format: crate::cli::SmokeFormat,
    validate_only: bool,
    max_frames: u32,
    input: Option<std::path::PathBuf>,
    output_dir: Option<std::path::PathBuf>,
) {
    let opts = engine::smoke::SmokeTestOptions {
        profiles,
        validate_only,
        max_frames: max_frames.max(1),
        input_override: input,
        output_dir,
    };

    match engine::smoke::run_smoke_tests(opts) {
        Ok(summary) => {
            match format {
                crate::cli::SmokeFormat::Pretty => engine::smoke::print_pretty(&summary),
                crate::cli::SmokeFormat::Json => match serde_json::to_string_pretty(&summary) {
                    Ok(json) => println!("{}", json),
                    Err(e) => {
                        eprintln!("Failed to serialize JSON: {}", e);
                        process::exit(1);
                    }
                },
            }

            if summary.has_failures() {
                process::exit(1);
            }
        }
        Err(e) => {
            eprintln!("Smoke test failed: {:#}", e);
            process::exit(1);
        }
    }
}

#[cfg(feature = "dev-tools")]
fn handle_validate_profile(profiles: Vec<String>, format: crate::cli::ValidationFormat) {
    use engine::validate::{HardwareAvailability, validate_profile};
    use serde::Serialize;

    #[derive(Serialize)]
    struct ValidationResult {
        profile: String,
        valid: bool,
        errors: Vec<engine::validate::ValidationError>,
    }

    #[derive(Serialize)]
    struct ValidationSummary {
        total: usize,
        valid: usize,
        invalid: usize,
        results: Vec<ValidationResult>,
    }

    let hw = HardwareAvailability::default();
    let mut results = Vec::new();

    for profile_name in &profiles {
        // Load profile using the same logic as smoke tests
        let profile = match load_profile_for_validation(profile_name) {
            Ok(p) => p,
            Err(e) => {
                results.push(ValidationResult {
                    profile: profile_name.clone(),
                    valid: false,
                    errors: vec![engine::validate::ValidationError {
                        field: "profile".to_string(),
                        message: format!("Failed to load profile: {}", e),
                        encoder: "unknown".to_string(),
                    }],
                });
                continue;
            }
        };

        match validate_profile(&profile, hw) {
            Ok(()) => results.push(ValidationResult {
                profile: profile.name.clone(),
                valid: true,
                errors: vec![],
            }),
            Err(errors) => results.push(ValidationResult {
                profile: profile.name.clone(),
                valid: false,
                errors,
            }),
        }
    }

    let valid_count = results.iter().filter(|r| r.valid).count();
    let summary = ValidationSummary {
        total: results.len(),
        valid: valid_count,
        invalid: results.len() - valid_count,
        results,
    };

    match format {
        crate::cli::ValidationFormat::Pretty => {
            println!("=== Profile Validation ===");
            println!(
                "Total: {} | Valid: {} | Invalid: {}",
                summary.total, summary.valid, summary.invalid
            );
            println!();
            for result in &summary.results {
                if result.valid {
                    println!("✓ {} - VALID", result.profile);
                } else {
                    println!("✗ {} - INVALID", result.profile);
                    for err in &result.errors {
                        println!("  - [{}] {}: {}", err.encoder, err.field, err.message);
                    }
                }
            }
        }
        crate::cli::ValidationFormat::Json => match serde_json::to_string_pretty(&summary) {
            Ok(json) => println!("{}", json),
            Err(e) => {
                eprintln!("Failed to serialize JSON: {}", e);
                process::exit(1);
            }
        },
    }

    if summary.invalid > 0 {
        process::exit(1);
    }
}

#[cfg(feature = "dev-tools")]
fn load_profile_for_validation(name: &str) -> anyhow::Result<engine::core::Profile> {
    Ok(engine::core::Profile::resolve(name)?)
}

fn handle_dry_run(args: &JobArgs) {
    let plan = require_plan(args);
    let dir = job_root(args);
    if !args.json {
        println!("Dry run: building ffmpeg commands for {}", dir.display());
    }

    match plan_jobs(&dir, &plan) {
        Ok(jobs) => {
            for job in &jobs {
                // Skipped jobs would never run, so they get no commands.
                let commands: Vec<Vec<String>> = if job.status == engine::JobStatus::Pending {
                    engine::build_ffmpeg_cmds_with_profile(job, None, &plan.profile)
                        .iter()
                        .map(output::argv)
                        .collect()
                } else {
                    Vec::new()
                };
                if args.json {
                    output::emit(&output::DryRunView::new(
                        job,
                        commands,
                        plan.profile.vmaf_enabled,
                    ));
                } else if commands.is_empty() {
                    println!(
                        "# skipped {}: {}",
                        job.input_path.display(),
                        engine::skip_reason(job).unwrap_or("not pending")
                    );
                } else {
                    let lines: Vec<String> =
                        commands.iter().map(|a| output::shell_line(a)).collect();
                    println!("{}", lines.join(" && \\\n"));
                }
            }
        }
        Err(e) => {
            eprintln!("Error scanning directory: {:#}", e);
            process::exit(1);
        }
    }
}

fn handle_encode_one(args: &JobArgs) {
    // Children are killed by the handler; we exit 128+sig once the encode unwinds.
    if let Err(e) = engine::signals::install(|_| {}) {
        eprintln!("Warning: could not install signal handler: {}", e);
    }

    let plan = require_plan(args);
    let dir = job_root(args);

    match plan_jobs(&dir, &plan) {
        Ok(mut jobs) => {
            if jobs.is_empty() {
                eprintln!("No video files found in {}", dir.display());
                process::exit(exit_code::NOTHING_TO_DO);
            }

            let Some(idx) = first_pending(&jobs) else {
                eprintln!(
                    "No pending jobs in {} ({} file(s) found, all skipped)",
                    dir.display(),
                    jobs.len()
                );
                process::exit(exit_code::NOTHING_TO_DO);
            };
            let job = &mut jobs[idx];
            let result = engine::encode_job_with_callback_and_profile(
                job,
                false,
                None,
                Some(&plan.profile),
                Some(engine::signals::registry().clone()),
                |_, _| {},
            );
            if let Some(sig) = engine::signals::received() {
                eprintln!("Interrupted by signal {}", sig);
                process::exit(engine::signals::exit_code(sig));
            }
            match result {
                Ok(_) => println!("Encoded: {}", job.output_path.display()),
                Err(e) => {
                    eprintln!("Encoding failed for {}: {:#}", job.input_path.display(), e);
                    process::exit(exit_code::FAILURE);
                }
            }
        }
        Err(e) => {
            eprintln!("Error scanning directory: {:#}", e);
            process::exit(exit_code::FAILURE);
        }
    }
}

/// Index of the job `encode-one` should run: the first one still Pending.
fn first_pending(jobs: &[engine::VideoJob]) -> Option<usize> {
    jobs.iter()
        .position(|j| j.status == engine::JobStatus::Pending)
}

fn handle_init_config() {
    match config::Config::load() {
        Ok(cfg) => {
            match config::Config::config_path() {
                Ok(path) => println!("Config loaded successfully from {}", path.display()),
                Err(e) => println!("Config loaded, but config path unknown: {:#}", e),
            }
            println!("{:#?}", cfg);
        }
        Err(e) => {
            println!("Config missing or invalid: {:#}", e);
            println!("Creating default config...");

            let cfg = config::Config::default();
            if let Err(err) = cfg.save() {
                eprintln!("Failed to save default config: {:#}", err);
                process::exit(1);
            } else {
                match config::Config::config_path() {
                    Ok(path) => println!("Default config saved to {}", path.display()),
                    Err(e) => println!("Default config saved (path unknown): {:#}", e),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::{JobStatus, VideoJob};
    use std::path::PathBuf;

    fn job(name: &str, status: JobStatus) -> VideoJob {
        let mut job = VideoJob::new(
            PathBuf::from(format!("/in/{name}.mp4")),
            PathBuf::from(format!("/out/{name}.webm")),
            "vp9-good".to_string(),
        );
        job.status = status;
        job
    }

    #[test]
    fn select_profile_name_precedence() {
        let cases = [
            (Some("flag"), Some("env"), "flag"),
            (None, Some("env"), "env"),
            (None, None, "config"),
            (Some("flag"), None, "flag"),
            (None, Some(""), "config"),
            (Some(""), Some("env"), "env"),
        ];
        for (flag, env, want) in cases {
            assert_eq!(
                select_profile_name(flag, env, "config"),
                want,
                "{flag:?} {env:?}"
            );
        }
    }

    #[test]
    fn first_pending_skips_leading_and_trailing_skipped_jobs() {
        let jobs = vec![
            job("a", JobStatus::Skipped),
            job("b", JobStatus::Pending),
            job("c", JobStatus::Skipped),
        ];
        assert_eq!(first_pending(&jobs), Some(1));
    }

    #[test]
    fn vaapi_test_encode_defaults_to_synthetic_source_on_render_node() {
        let out = std::path::Path::new("/tmp/ffdash_vaapi_test_1.webm");
        let args = vaapi_test_encode_args(None, "/dev/dri/renderD129", out);
        let joined = args.join(" ");
        assert!(joined.contains("-init_hw_device vaapi=va:/dev/dri/renderD129"));
        assert!(joined.contains("-f lavfi -i testsrc=duration=1:size=320x240:rate=30"));
        assert!(joined.contains("-vf format=nv12,hwupload -c:v vp9_vaapi"));
        assert!(!joined.contains("/workspace/samples"));
        assert_eq!(args.last().unwrap(), "/tmp/ffdash_vaapi_test_1.webm");
    }

    #[test]
    fn vaapi_test_encode_sample_input_keeps_hw_decode_path() {
        let out = std::path::Path::new("/tmp/o.webm");
        let args = vaapi_test_encode_args(Some("/samples/in.mp4"), "/dev/dri/renderD128", out);
        let joined = args.join(" ");
        assert!(joined.starts_with(
            "-y -hwaccel vaapi -hwaccel_output_format vaapi -i /samples/in.mp4 -c:v vp9_vaapi"
        ));
        assert!(!joined.contains("lavfi"));
    }

    #[test]
    fn first_pending_none_when_all_skipped() {
        let jobs = vec![job("a", JobStatus::Skipped), job("b", JobStatus::Skipped)];
        assert_eq!(first_pending(&jobs), None);
    }
}
