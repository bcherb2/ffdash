//! Black-box harness for running the `ffdash` binary in an isolated environment.
//!
//! Every `CliEnv` gets its own tempdir: the process cwd (so `./ffdash.log` lands
//! there), a media directory, and `HOME`/`XDG_CONFIG_HOME`/`APPDATA` pointing
//! at private config dirs so the user's real config and profiles are never read.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use tempfile::TempDir;

pub struct CliEnv {
    root: TempDir,
}

impl CliEnv {
    pub fn new() -> Self {
        let root = TempDir::new().expect("create CliEnv tempdir");
        for sub in ["cwd", "media", "home/.config", "appdata"] {
            fs::create_dir_all(root.path().join(sub)).expect("create CliEnv subdir");
        }
        Self { root }
    }

    /// Write a valid `config.toml` (via `init-config`) whose default profile is `name`.
    pub fn with_profile(self, name: &str) -> Self {
        let out = self.run(&["init-config"]);
        assert!(out.status.success(), "init-config failed: {}", stderr(&out));

        let path = self.config_path();
        let contents = fs::read_to_string(&path).expect("read config.toml");
        let mut replaced = false;
        let rewritten = contents
            .lines()
            .map(|line| {
                if line.starts_with("profile = ") {
                    replaced = true;
                    format!("profile = {:?}", name)
                } else {
                    line.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(replaced, "no `profile = ` line in {}", path.display());
        fs::write(&path, rewritten).expect("write config.toml");
        self
    }

    pub fn cwd(&self) -> PathBuf {
        self.root.path().join("cwd")
    }

    /// Directory the CLI commands under test are pointed at.
    pub fn media(&self) -> PathBuf {
        self.root.path().join("media")
    }

    pub fn config_dir(&self) -> PathBuf {
        if cfg!(target_os = "windows") {
            self.root.path().join("appdata").join("ffdash")
        } else {
            self.root.path().join("home/.config/ffdash")
        }
    }

    pub fn config_path(&self) -> PathBuf {
        self.config_dir().join("config.toml")
    }

    pub fn profiles_dir(&self) -> PathBuf {
        self.config_dir().join("profiles")
    }

    /// Create a file in the media dir (contents need not be real video).
    pub fn touch_media(&self, name: &str, contents: &[u8]) -> PathBuf {
        let path = self.media().join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create media parent");
        }
        fs::write(&path, contents).expect("write media file");
        path
    }

    pub fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ffdash"));
        cmd.current_dir(self.cwd())
            .env("HOME", self.root.path().join("home"))
            .env("XDG_CONFIG_HOME", self.root.path().join("home/.config"))
            .env("APPDATA", self.root.path().join("appdata"))
            .env_remove("FFDASH_PROFILE")
            .env_remove("XDG_STATE_HOME");
        cmd
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().expect("run ffdash")
    }

    /// Run with extra environment variables set on top of the isolated env.
    pub fn run_with_env(&self, args: &[&str], vars: &[(&str, &str)]) -> Output {
        let mut cmd = self.command();
        cmd.args(args);
        for (k, v) in vars {
            cmd.env(k, v);
        }
        cmd.output().expect("run ffdash")
    }

    /// Path to `name` inside the media dir, as a `String` for argv use.
    pub fn media_arg(&self) -> String {
        self.media().to_string_lossy().into_owned()
    }

    /// Run `<subcommand> <media dir>`.
    pub fn run_on_media(&self, subcommand: &str) -> Output {
        let media = self.media();
        self.command()
            .arg(subcommand)
            .arg(&media)
            .output()
            .expect("run ffdash")
    }
}

pub fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

pub fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// Files in `dir` (non-recursive) whose name starts with `prefix`.
pub fn files_with_prefix(dir: &Path, prefix: &str) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with(prefix))
                })
                .collect()
        })
        .unwrap_or_default()
}
