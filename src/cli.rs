use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "ffdash")]
#[command(about = "A dope FFmpeg dashboard", long_about = None)]
#[command(after_help = crate::exit_code::help_text())]
pub struct Cli {
    /// Root directory to scan for video files (defaults to current directory)
    #[arg(value_name = "DIRECTORY")]
    pub directory: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Option<Commands>,

    /// Launch the TUI (default if no other flags provided)
    #[arg(long)]
    pub tui: bool,

    /// Automatically start encoding when TUI launches (overrides config)
    #[arg(long, conflicts_with = "no_autostart")]
    pub autostart: bool,

    /// Don't automatically start encoding when TUI launches (overrides config)
    #[arg(long, conflicts_with = "autostart")]
    pub no_autostart: bool,

    /// Scan for files on TUI launch (overrides config)
    #[arg(long, conflicts_with = "no_scan")]
    pub scan: bool,

    /// Don't scan for files on TUI launch (overrides config)
    #[arg(long, conflicts_with = "scan")]
    pub no_scan: bool,
    /// Debug/job log directory for subcommands (default: $XDG_STATE_HOME/ffdash/logs).
    /// The TUI always logs to ./ffdash.log.
    #[arg(long, global = true, value_name = "DIR")]
    pub log_dir: Option<PathBuf>,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Check if ffmpeg and ffprobe are installed
    CheckFfmpeg,

    /// Check VAAPI hardware encoding availability (diagnose Intel Arc issues)
    CheckVaapi {
        /// Run a quick test encode to verify VAAPI works end-to-end
        #[arg(long)]
        test_encode: bool,
    },

    /// Probe a video file to get its duration (--json: full stream info)
    Probe {
        /// Path to the video file
        file: PathBuf,

        /// One JSON object: duration, size, bitrate, codec, geometry, fps, HDR, streams
        #[arg(long)]
        json: bool,
    },

    /// Scan directory and show jobs without encoding
    Scan {
        #[command(flatten)]
        job: JobArgs,
    },

    /// Show ffmpeg commands without executing (dry run)
    DryRun {
        #[command(flatten)]
        job: JobArgs,
    },

    /// Encode only the first pending job (same as `encode --limit 1`)
    EncodeOne {
        #[command(flatten)]
        job: JobArgs,
    },

    /// Encode every pending job, one at a time (headless batch)
    Encode {
        #[command(flatten)]
        job: JobArgs,

        /// Stop after starting N jobs
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..))]
        limit: Option<u64>,

        #[command(flatten)]
        hooks: HookArgs,
    },

    /// List, inspect and export encoding profiles
    Profiles {
        #[command(subcommand)]
        cmd: ProfilesCmd,
    },

    /// Check that this host can run a profile into a directory (exit 1 if not)
    Doctor {
        /// Output directory to check for writability (defaults to current directory)
        dir: Option<PathBuf>,

        /// Profile to check (overrides FFDASH_PROFILE and the config default)
        #[arg(long, value_name = "NAME")]
        profile: Option<String>,

        /// One JSON object: {ready, checks, facts}
        #[arg(long)]
        json: bool,
    },

    /// Show config status and location, or create default config if missing
    InitConfig {
        /// One JSON object: {path, created, config}
        #[arg(long)]
        json: bool,
    },

    /// Run minimal encode/dry-run checks for selected profiles
    #[cfg(feature = "dev-tools")]
    SmokeTest {
        /// Comma-separated profile names (defaults to all built-in profiles)
        #[arg(long, value_delimiter = ',')]
        profiles: Vec<String>,

        /// Output format (pretty or json)
        #[arg(long, value_enum, default_value_t = SmokeFormat::Pretty)]
        format: SmokeFormat,

        /// Skip actual encoding; only build commands/validate config
        #[arg(long)]
        validate_only: bool,

        /// Limit frames per encode (keeps runs fast)
        #[arg(long, default_value_t = 30)]
        max_frames: u32,

        /// Optional input file for smoke-test (otherwise uses generated sample)
        #[arg(long, value_name = "FILE")]
        input: Option<PathBuf>,

        /// Optional output directory to preserve encoded files (otherwise temp files are deleted)
        #[arg(long, value_name = "DIR")]
        output_dir: Option<PathBuf>,
    },
}

/// Job selection and output policy shared by `scan`, `dry-run` and the encoders.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct JobArgs {
    /// Directory (or single file) to scan (defaults to current directory)
    pub directory: Option<PathBuf>,

    /// Include files that already have output files (re-encode)
    #[arg(long)]
    pub overwrite: bool,

    /// Profile name (overrides FFDASH_PROFILE and the config default)
    #[arg(long, value_name = "NAME", conflicts_with = "profile_file")]
    pub profile: Option<String>,

    /// Load the profile from a JSON file instead of by name
    #[arg(long, value_name = "FILE")]
    pub profile_file: Option<PathBuf>,

    /// Write outputs to DIR instead of next to each input
    #[arg(long, value_name = "DIR")]
    pub output_dir: Option<PathBuf>,

    /// Output filename pattern: {basename}, {filename}, {profile}, {ext}
    #[arg(long, value_name = "PATTERN")]
    pub filename_pattern: Option<String>,

    /// Output container (overrides the profile's)
    #[arg(long, value_parser = ["webm", "mp4", "mkv", "avi"])]
    pub container: Option<String>,

    /// Use hardware encoding (overrides the profile)
    #[arg(long, conflicts_with = "no_hw")]
    pub hw: bool,

    /// Use software encoding (overrides the profile)
    #[arg(long, conflicts_with = "hw")]
    pub no_hw: bool,

    /// Skip inputs already encoded as VP9/AV1 (overrides config)
    #[arg(long, conflicts_with = "no_skip_vp9_av1")]
    pub skip_vp9_av1: bool,

    /// Do not skip inputs already encoded as VP9/AV1 (overrides config)
    #[arg(long, conflicts_with = "skip_vp9_av1")]
    pub no_skip_vp9_av1: bool,

    /// Machine-readable output: one JSON object per line on stdout
    #[arg(long)]
    pub json: bool,
}

#[derive(Subcommand, Clone, Debug)]
pub enum ProfilesCmd {
    /// List builtin, internal and saved profiles (corrupt files included)
    List {
        /// One JSON object: {profiles: [...]}
        #[arg(long)]
        json: bool,
    },

    /// Show the profile a name resolves to
    Show {
        /// Profile name (saved, builtin display name or internal name)
        name: String,

        /// One JSON object: {name, source, file, profile}
        #[arg(long)]
        json: bool,
    },

    /// Write a profile as JSON (the saved-profile format) to stdout or a file
    Export {
        /// Profile name (saved, builtin display name or internal name)
        name: String,

        /// Write to FILE instead of stdout
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,

        /// Replace FILE if it exists
        #[arg(long)]
        force: bool,
    },

    /// Save a profile JSON file into the profiles directory
    Import {
        /// Profile JSON file (e.g. from `profiles export`)
        file: PathBuf,

        /// Save it under NAME instead of the name inside the file
        #[arg(long, value_name = "NAME")]
        name: Option<String>,

        /// Replace an existing saved profile of the same name
        #[arg(long)]
        replace: bool,

        /// One JSON object: {action, name, file}
        #[arg(long)]
        json: bool,
    },

    /// Delete a saved profile (built-in profiles cannot be deleted)
    Delete {
        /// Saved profile name
        name: String,

        /// One JSON object: {action, name, file}
        #[arg(long)]
        json: bool,
    },
    /// Show what differs between two profiles
    Diff {
        /// First profile name
        a: String,

        /// Second profile name
        b: String,

        /// One JSON object: {a, b, changes: [{path, a, b}]}
        #[arg(long)]
        json: bool,
    },

    /// Check profiles against encoder parameter rules (pre-flight)
    Validate {
        /// Profile names
        #[arg(required = true, value_name = "NAME")]
        names: Vec<String>,

        /// One JSON object: {total, valid, invalid, results}
        #[arg(long)]
        json: bool,
    },
}

/// A hook command: an argv split with shell-like quoting (never run by a shell).
#[derive(Clone, Debug)]
pub struct HookCmd(pub Vec<String>);

fn parse_hook(s: &str) -> Result<HookCmd, String> {
    match shlex::split(s) {
        Some(argv) if !argv.is_empty() => Ok(HookCmd(argv)),
        Some(_) => Err("empty command".to_string()),
        None => Err("unbalanced quotes".to_string()),
    }
}

/// Commands run after events of an `encode` run, with the event's JSON line
/// on stdin. Failures are logged and never change the exit code.
#[derive(clap::Args, Clone, Debug)]
pub struct HookArgs {
    /// Run CMD after each job finishes (stdin: the job_finished line)
    #[arg(long, value_name = "CMD", value_parser = parse_hook)]
    pub on_job_done: Option<HookCmd>,

    /// Run CMD when the run ends with exit 0, 1 or 3 (stdin: the run_finished line)
    #[arg(long, value_name = "CMD", value_parser = parse_hook)]
    pub on_queue_drained: Option<HookCmd>,

    /// Kill a hook still running after SECS seconds
    #[arg(long, value_name = "SECS", default_value_t = 60,
          value_parser = clap::value_parser!(u64).range(1..=3600))]
    pub hook_timeout: u64,
}

pub fn parse() -> Cli {
    Cli::parse()
}

#[cfg(feature = "dev-tools")]
#[derive(clap::ValueEnum, Clone, Copy)]
pub enum SmokeFormat {
    Pretty,
    Json,
}
