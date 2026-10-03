//! Black-box tests for `ffdash profiles ...`.

use crate::common::cli::{CliEnv, json_lines, normalize, stderr, stdout};
use ffdash::engine::core::Profile;

fn saved_fixture(env: &CliEnv, name: &str) {
    let profile = Profile {
        name: name.to_string(),
        ..Profile::get("vp9-good")
    };
    profile.save(&env.profiles_dir()).unwrap();
}

#[test]
fn list_json_snapshot_with_saved_shadowing_and_corrupt_files() {
    let env = CliEnv::new();
    saved_fixture(&env, "Nightly");
    saved_fixture(&env, "1080p shrinker"); // same slug as the builtin
    std::fs::write(env.profiles_dir().join("broken.json"), b"{ nope").unwrap();

    let out = env.run(&["profiles", "list", "--json"]);

    assert!(out.status.success(), "{}", stderr(&out));
    let mut lines = json_lines(&out);
    assert_eq!(lines.len(), 1);
    let error = lines[0]["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"].is_null())
        .unwrap()["error"]
        .clone();
    assert!(error.is_string(), "{error}");
    lines[0]["profiles"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .filter(|p| p["error"].is_string())
        .for_each(|p| p["error"] = "<parse error>".into());
    normalize(&mut lines[0], env.root());
    insta::assert_json_snapshot!(lines[0]);
}

#[test]
fn list_human_warns_about_corrupt_files_on_stderr() {
    let env = CliEnv::new();
    std::fs::create_dir_all(env.profiles_dir()).unwrap();
    std::fs::write(env.profiles_dir().join("broken.json"), b"{ nope").unwrap();

    let out = env.run(&["profiles", "list"]);

    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stdout(&out).contains("1080p Shrinker (builtin)"),
        "{}",
        stdout(&out)
    );
    assert!(stderr(&out).contains("broken.json"), "{}", stderr(&out));
}

#[test]
fn show_builtin_json() {
    let env = CliEnv::new();

    let out = env.run(&["profiles", "show", "1080p Shrinker", "--json"]);

    assert!(out.status.success(), "{}", stderr(&out));
    let line = &json_lines(&out)[0];
    assert_eq!(line["source"], "builtin");
    assert_eq!(line["file"], serde_json::Value::Null);
    assert_eq!(line["profile"]["container"], "mp4");
}

#[test]
fn show_saved_reports_its_file() {
    let env = CliEnv::new();
    saved_fixture(&env, "Nightly");

    let out = env.run(&["profiles", "show", "Nightly", "--json"]);

    assert!(out.status.success(), "{}", stderr(&out));
    let line = &json_lines(&out)[0];
    assert_eq!(line["source"], "saved");
    assert_eq!(
        line["file"],
        env.profiles_dir()
            .join("nightly.json")
            .to_string_lossy()
            .as_ref()
    );
}

#[test]
fn show_unknown_exits_2() {
    let env = CliEnv::new();

    let out = env.run(&["profiles", "show", "nope"]);

    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(out.stdout.is_empty());
}

#[test]
fn export_of_every_builtin_round_trips() {
    let env = CliEnv::new();
    for name in Profile::builtin_names() {
        let out = env.run(&["profiles", "export", &name]);
        assert!(out.status.success(), "{name}: {}", stderr(&out));
        let exported: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
        let reparsed: Profile = serde_json::from_value(exported.clone()).unwrap();
        assert_eq!(reparsed.name, name);
        assert_eq!(
            exported,
            serde_json::to_value(Profile::get_builtin(&name).unwrap()).unwrap(),
            "{name}"
        );
    }
}

#[test]
fn export_to_file_refuses_to_clobber_without_force() {
    let env = CliEnv::new();
    let target = env.cwd().join("p.json");
    std::fs::write(&target, b"keep me").unwrap();
    let path = target.to_string_lossy().into_owned();

    let refused = env.run(&["profiles", "export", "vp9-good", "-o", &path]);
    assert_eq!(refused.status.code(), Some(1), "{}", stderr(&refused));
    assert_eq!(std::fs::read(&target).unwrap(), b"keep me");

    let forced = env.run(&["profiles", "export", "vp9-good", "-o", &path, "--force"]);
    assert!(forced.status.success(), "{}", stderr(&forced));
    let written: Profile = serde_json::from_slice(&std::fs::read(&target).unwrap()).unwrap();
    assert_eq!(
        serde_json::to_value(written).unwrap(),
        serde_json::to_value(Profile::get("vp9-good")).unwrap()
    );
}
