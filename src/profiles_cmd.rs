//! `ffdash profiles ...`: inspect and export encoding profiles.

use crate::cli::ProfilesCmd;
use crate::{exit_code, output};
use ffdash::engine::core::{Profile, ProfileSource, SaveError, slug_filename, write_atomic};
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
        ProfilesCmd::Import {
            file,
            name,
            replace,
            json,
        } => import(&file, name, replace, json),
        ProfilesCmd::Delete { name, json } => delete(&name, json),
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

#[derive(Serialize)]
struct ChangeView<'a> {
    action: &'static str,
    name: &'a str,
    file: String,
}

fn report_change(json: bool, action: &'static str, name: &str, file: &Path) {
    if json {
        output::emit(&ChangeView {
            action,
            name,
            file: lossy(file),
        });
    } else {
        println!("{} '{}' ({})", action, name, file.display());
    }
}

fn import(file: &Path, rename: Option<String>, replace: bool, json: bool) -> i32 {
    let mut profile: Profile = match std::fs::read_to_string(file)
        .map_err(|e| e.to_string())
        .and_then(|text| serde_json::from_str(&text).map_err(|e| e.to_string()))
    {
        Ok(profile) => profile,
        Err(e) => {
            eprintln!("Error: cannot import {}: {}", file.display(), e);
            return exit_code::USAGE;
        }
    };
    profile.sync_legacy_fields();
    if let Some(name) = rename {
        profile.name = name;
    }
    let dir = match Profile::profiles_dir() {
        Ok(dir) => dir,
        Err(e) => {
            eprintln!("Error: cannot access profiles directory: {}", e);
            return exit_code::FAILURE;
        }
    };
    match profile.save_checked(&dir, replace) {
        Ok(path) => {
            report_change(json, "imported", &profile.name, &path);
            exit_code::SUCCESS
        }
        Err(e) => {
            eprintln!("Error: {}", e);
            match e {
                SaveError::InvalidName(_) => exit_code::USAGE,
                SaveError::Exists(_) | SaveError::Collision { .. } | SaveError::Io(_) => {
                    exit_code::FAILURE
                }
            }
        }
    }
}

/// Delete the saved file for `name`. A corrupt file is deleted (that is the
/// recovery path); a file holding a differently-named profile is refused.
fn delete(name: &str, json: bool) -> i32 {
    let dir = match Profile::profiles_dir() {
        Ok(dir) => dir,
        Err(e) => {
            eprintln!("Error: cannot access profiles directory: {}", e);
            return exit_code::FAILURE;
        }
    };
    if name.contains(['/', '\\']) || name.starts_with('.') || name.is_empty() {
        eprintln!("Error: invalid profile name '{}'", name);
        return exit_code::USAGE;
    }
    let path = dir.join(slug_filename(name));
    if path.symlink_metadata().is_err() {
        let builtin = Profile::builtin_names()
            .into_iter()
            .chain(Profile::internal_names())
            .any(|n| n.to_lowercase() == name.to_lowercase());
        if builtin {
            eprintln!(
                "Error: '{}' is a built-in profile and cannot be deleted",
                name
            );
        } else {
            eprintln!("Error: no saved profile named '{}'", name);
        }
        return exit_code::USAGE;
    }
    let parsed = std::fs::read_to_string(&path)
        .map_err(|e| e.to_string())
        .and_then(|text| serde_json::from_str::<Profile>(&text).map_err(|e| e.to_string()));
    match parsed {
        Ok(other) if other.name.to_lowercase() != name.to_lowercase() => {
            eprintln!(
                "Error: {} holds profile '{}', not '{}'; not deleted",
                path.display(),
                other.name,
                name
            );
            return exit_code::FAILURE;
        }
        Ok(_) => {}
        Err(e) => eprintln!(
            "Note: deleting corrupt profile file {}: {}",
            path.display(),
            e
        ),
    }
    match std::fs::remove_file(&path) {
        Ok(()) => {
            report_change(json, "deleted", name, &path);
            exit_code::SUCCESS
        }
        Err(e) => {
            eprintln!("Error: cannot delete {}: {}", path.display(), e);
            exit_code::FAILURE
        }
    }
}
