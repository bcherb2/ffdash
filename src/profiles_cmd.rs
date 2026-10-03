//! `ffdash profiles ...`: inspect and export encoding profiles.

use crate::cli::ProfilesCmd;
use crate::{exit_code, output};
use ffdash::engine::core::{Profile, ProfileSource, slug_filename, write_atomic};
use serde::Serialize;
use std::path::{Path, PathBuf};

pub fn run(cmd: ProfilesCmd) -> i32 {
    match cmd {
        ProfilesCmd::List { json } => list(json),
        ProfilesCmd::Show { name, json } => show(&name, json),
        ProfilesCmd::Export {
            name,
            output,
            force,
        } => export(&name, output.as_deref(), force),
    }
}

fn lossy(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Resolve `name` or report it (exit 2).
fn resolve(name: &str) -> Result<(Profile, ProfileSource, Option<PathBuf>), i32> {
    Profile::resolve_with_source(name).map_err(|e| {
        eprintln!("Error: {}", e);
        exit_code::USAGE
    })
}

#[derive(Serialize)]
struct ListEntry {
    name: Option<String>,
    source: &'static str,
    file: Option<String>,
    shadows: Option<&'static str>,
    error: Option<String>,
}

#[derive(Serialize)]
struct ListView {
    profiles: Vec<ListEntry>,
}

/// Which builtin/internal name a saved file named `file_name` hides: the
/// resolver tries the saved slug file first, so equal slugs shadow.
fn shadows(file_name: &str) -> Option<&'static str> {
    let hides = |names: Vec<String>| names.iter().any(|n| slug_filename(n) == file_name);
    if hides(Profile::builtin_names()) {
        Some("builtin")
    } else if hides(Profile::internal_names()) {
        Some("internal")
    } else {
        None
    }
}

fn list_entries(saved_dir: &Path) -> std::io::Result<Vec<ListEntry>> {
    let fixed = |names: Vec<String>, source: &'static str| {
        names.into_iter().map(move |name| ListEntry {
            name: Some(name),
            source,
            file: None,
            shadows: None,
            error: None,
        })
    };
    let mut entries: Vec<ListEntry> = fixed(Profile::builtin_names(), "builtin")
        .chain(fixed(Profile::internal_names(), "internal"))
        .collect();
    for saved in Profile::scan_saved(saved_dir)? {
        let file_name = saved
            .file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (name, error) = match saved.profile {
            Ok(p) => (Some(p.name), None),
            Err(e) => (None, Some(e)),
        };
        entries.push(ListEntry {
            name,
            source: "saved",
            file: Some(lossy(&saved.file)),
            shadows: shadows(&file_name),
            error,
        });
    }
    Ok(entries)
}

fn list(json: bool) -> i32 {
    let entries = match Profile::profiles_dir().and_then(|dir| list_entries(&dir)) {
        Ok(entries) => entries,
        Err(e) => {
            eprintln!("Error: cannot read profiles directory: {}", e);
            return exit_code::FAILURE;
        }
    };
    if json {
        output::emit(&ListView { profiles: entries });
        return exit_code::SUCCESS;
    }
    for e in &entries {
        match (&e.name, &e.error) {
            (Some(name), _) => {
                let mut line = format!("{} ({})", name, e.source);
                if let Some(file) = &e.file {
                    line.push_str(&format!(" {}", file));
                }
                if let Some(hidden) = e.shadows {
                    line.push_str(&format!(" [shadows a {} profile]", hidden));
                }
                println!("{}", line);
            }
            (None, error) => eprintln!(
                "Warning: corrupt profile file {}: {}",
                e.file.as_deref().unwrap_or("?"),
                error.as_deref().unwrap_or("unreadable")
            ),
        }
    }
    exit_code::SUCCESS
}

fn show(name: &str, json: bool) -> i32 {
    let (profile, source, file) = match resolve(name) {
        Ok(found) => found,
        Err(code) => return code,
    };
    if json {
        #[derive(Serialize)]
        struct ShowView<'a> {
            name: &'a str,
            source: &'static str,
            file: Option<String>,
            profile: &'a Profile,
        }
        output::emit(&ShowView {
            name: &profile.name,
            source: source.as_str(),
            file: file.as_deref().map(lossy),
            profile: &profile,
        });
        return exit_code::SUCCESS;
    }
    println!("{} ({})", profile.name, source.as_str());
    match serde_json::to_string_pretty(&profile) {
        Ok(text) => println!("{}", text),
        Err(e) => {
            eprintln!("Error: {}", e);
            return exit_code::FAILURE;
        }
    }
    exit_code::SUCCESS
}

fn export(name: &str, output: Option<&Path>, force: bool) -> i32 {
    let (profile, ..) = match resolve(name) {
        Ok(found) => found,
        Err(code) => return code,
    };
    // Same bytes as `Profile::save`.
    let text = match serde_json::to_string_pretty(&profile) {
        Ok(text) => text,
        Err(e) => {
            eprintln!("Error: {}", e);
            return exit_code::FAILURE;
        }
    };
    let Some(path) = output else {
        println!("{}", text);
        return exit_code::SUCCESS;
    };
    if !force && path.symlink_metadata().is_ok() {
        eprintln!(
            "Error: {} exists (use --force to replace it)",
            path.display()
        );
        return exit_code::FAILURE;
    }
    match write_atomic(path, text.as_bytes()) {
        Ok(()) => exit_code::SUCCESS,
        Err(e) => {
            eprintln!("Error: cannot write {}: {}", path.display(), e);
            exit_code::FAILURE
        }
    }
}
