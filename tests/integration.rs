// Integration tests for ffdash
// This file serves as the main entry point for integration tests

mod common;

// Include all integration test modules
#[path = "integration/ffmpeg_commands.rs"]
mod ffmpeg_commands;

#[path = "integration/profile_workflows.rs"]
mod profile_workflows;

#[path = "integration/config_state.rs"]
mod config_state;

#[path = "integration/ffmpeg_e2e.rs"]
mod ffmpeg_e2e;

#[path = "integration/ffmpeg_e2e_proptest.rs"]
mod ffmpeg_e2e_proptest;

#[path = "integration/worker_pool.rs"]
mod worker_pool;

#[path = "integration/fps_duration_preservation.rs"]
mod fps_duration_preservation;

#[path = "integration/parameter_coverage.rs"]
mod parameter_coverage;

#[path = "integration/vaapi_vs_software_parity.rs"]
mod vaapi_vs_software_parity;

#[path = "integration/dropdown_roundtrip.rs"]
mod dropdown_roundtrip;

#[path = "integration/av1_commands.rs"]
mod av1_commands;

#[cfg(unix)]
#[path = "integration/cli_blackbox.rs"]
mod cli_blackbox;

#[cfg(unix)]
#[path = "integration/cli_job_args.rs"]
mod cli_job_args;

#[cfg(unix)]
#[path = "integration/cli_json.rs"]
mod cli_json;

#[cfg(unix)]
#[path = "integration/cli_logs.rs"]
mod cli_logs;

#[cfg(unix)]
#[path = "integration/cli_encode.rs"]
mod cli_encode;

#[cfg(unix)]
#[path = "integration/cli_lock.rs"]
mod cli_lock;

#[cfg(unix)]
#[path = "integration/cli_hooks.rs"]
mod cli_hooks;

#[cfg(unix)]
#[path = "integration/cli_probe.rs"]
mod cli_probe;

#[cfg(unix)]
#[path = "integration/cli_profiles.rs"]
mod cli_profiles;

#[cfg(unix)]
#[path = "integration/cli_doctor.rs"]
mod cli_doctor;
