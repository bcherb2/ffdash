//! `ffdash profiles ...`: inspect and export encoding profiles.

use crate::cli::ProfilesCmd;
use crate::{exit_code, output};
use ffdash::engine::core::{Profile, ProfileSource, SaveError, slug_filename, write_atomic};
use serde::Serialize;
use serde_json::Value;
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
        ProfilesCmd::Diff { a, b, json } => diff(&a, &b, json),
        ProfilesCmd::Validate { names, json } => validate(&names, json),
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

#[derive(Debug, PartialEq, Serialize)]
struct Change {
    path: String,
    a: Option<Value>,
    b: Option<Value>,
}

fn join_path(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{}.{}", path, key)
    }
}

/// Leaf-level differences between `a` and `b`: objects compare by the sorted
/// union of keys (`None` = absent), equal-length arrays by index, anything
/// else as a whole.
fn diff_values(a: Option<&Value>, b: Option<&Value>, path: &str, out: &mut Vec<Change>) {
    match (a, b) {
        (Some(Value::Object(x)), Some(Value::Object(y))) => {
            let keys: std::collections::BTreeSet<&String> = x.keys().chain(y.keys()).collect();
            for key in keys {
                diff_values(x.get(key), y.get(key), &join_path(path, key), out);
            }
        }
        (Some(Value::Array(x)), Some(Value::Array(y))) if x.len() == y.len() => {
            for (i, (p, q)) in x.iter().zip(y).enumerate() {
                diff_values(Some(p), Some(q), &format!("{}[{}]", path, i), out);
            }
        }
        _ if a != b => out.push(Change {
            path: path.to_string(),
            a: a.cloned(),
            b: b.cloned(),
        }),
        _ => {}
    }
}

fn diff(a_name: &str, b_name: &str, json: bool) -> i32 {
    let (a, a_src, _) = match resolve(a_name) {
        Ok(found) => found,
        Err(code) => return code,
    };
    let (b, b_src, _) = match resolve(b_name) {
        Ok(found) => found,
        Err(code) => return code,
    };
    let (Ok(a_value), Ok(b_value)) = (serde_json::to_value(&a), serde_json::to_value(&b)) else {
        eprintln!("Error: cannot serialize profiles");
        return exit_code::FAILURE;
    };
    let mut changes = Vec::new();
    diff_values(Some(&a_value), Some(&b_value), "", &mut changes);

    if json {
        #[derive(Serialize)]
        struct Side<'a> {
            name: &'a str,
            source: &'static str,
        }
        #[derive(Serialize)]
        struct DiffView<'a> {
            a: Side<'a>,
            b: Side<'a>,
            changes: &'a [Change],
        }
        output::emit(&DiffView {
            a: Side {
                name: &a.name,
                source: a_src.as_str(),
            },
            b: Side {
                name: &b.name,
                source: b_src.as_str(),
            },
            changes: &changes,
        });
    } else {
        let show = |v: &Option<Value>| v.as_ref().map_or("(absent)".to_string(), Value::to_string);
        for c in &changes {
            println!("{}: {} → {}", c.path, show(&c.a), show(&c.b));
        }
    }
    exit_code::SUCCESS
}

fn validate(names: &[String], json: bool) -> i32 {
    use ffdash::engine::validate::{HardwareAvailability, ValidationError, validate_profile};

    #[derive(Serialize)]
    struct ValidationResult {
        profile: String,
        valid: bool,
        errors: Vec<ValidationError>,
    }

    #[derive(Serialize)]
    struct ValidationSummary {
        total: usize,
        valid: usize,
        invalid: usize,
        results: Vec<ValidationResult>,
    }

    let hw = HardwareAvailability::default();
    let mut unresolved = false;
    let mut results = Vec::new();
    for name in names {
        let profile = match Profile::resolve(name) {
            Ok(p) => p,
            Err(e) => {
                unresolved = true;
                results.push(ValidationResult {
                    profile: name.clone(),
                    valid: false,
                    errors: vec![ValidationError {
                        field: "profile".to_string(),
                        message: format!("Failed to load profile: {}", e),
                        encoder: "unknown".to_string(),
                    }],
                });
                continue;
            }
        };
        let errors = validate_profile(&profile, hw).err().unwrap_or_default();
        results.push(ValidationResult {
            profile: profile.name.clone(),
            valid: errors.is_empty(),
            errors,
        });
    }

    let valid = results.iter().filter(|r| r.valid).count();
    let summary = ValidationSummary {
        total: results.len(),
        valid,
        invalid: results.len() - valid,
        results,
    };

    if json {
        output::emit(&summary);
    } else {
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

    if unresolved {
        exit_code::USAGE
    } else if summary.invalid > 0 {
        exit_code::FAILURE
    } else {
        exit_code::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn changes(a: Value, b: Value) -> Vec<Change> {
        let mut out = Vec::new();
        diff_values(Some(&a), Some(&b), "", &mut out);
        out
    }

    #[test]
    fn diff_values_cases() {
        let same = json!({"a": 1, "n": {"x": [1, 2]}});
        assert!(changes(same.clone(), same).is_empty());

        assert_eq!(
            changes(json!({"crf": 30}), json!({"crf": 32})),
            [Change {
                path: "crf".into(),
                a: Some(json!(30)),
                b: Some(json!(32))
            }]
        );
        assert_eq!(
            changes(
                json!({"codec": {"cpu_used": 2}}),
                json!({"codec": {"cpu_used": 8}})
            )[0]
            .path,
            "codec.cpu_used"
        );
        assert_eq!(
            changes(json!({"l": [1, 2]}), json!({"l": [1, 3]}))[0].path,
            "l[1]"
        );
        assert_eq!(
            changes(json!({"l": [1, 2]}), json!({"l": [1]})),
            [Change {
                path: "l".into(),
                a: Some(json!([1, 2])),
                b: Some(json!([1]))
            }]
        );
        assert_eq!(
            changes(json!({"only_a": true}), json!({})),
            [Change {
                path: "only_a".into(),
                a: Some(json!(true)),
                b: None
            }]
        );
    }

    #[test]
    fn diff_json_snapshot_of_small_fixtures() {
        let a = json!({"name": "a", "crf": 30, "codec": {"codec_type": "Vp9", "cpu_used": 2},
                       "tiles": [0, 1], "extra": "x"});
        let b = json!({"name": "b", "crf": 30, "codec": {"codec_type": "Vp9", "cpu_used": 8},
                       "tiles": [0, 2]});
        insta::assert_snapshot!(serde_json::to_string_pretty(&changes(a, b)).unwrap());
    }
}
