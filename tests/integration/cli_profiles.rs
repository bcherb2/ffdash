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

fn export_fixture(env: &CliEnv, file: &str, name: &str, container: &str) -> String {
    let mut value = serde_json::to_value(Profile::get("vp9-good")).unwrap();
    value["name"] = name.into();
    value["container"] = container.into();
    let path = env.cwd().join(file);
    std::fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();
    path.to_string_lossy().into_owned()
}

#[test]
fn import_use_and_delete_round_trip() {
    let env = CliEnv::new().with_profile("vp9-good");
    env.touch_media("a.mp4", b"");
    let file = export_fixture(&env, "nightly.json", "Nightly AV1", "mkv");

    let imported = env.run(&["profiles", "import", &file, "--json"]);
    assert!(imported.status.success(), "{}", stderr(&imported));
    let change = &json_lines(&imported)[0];
    assert_eq!(change["action"], "imported");
    assert_eq!(change["name"], "Nightly AV1");
    let saved = env.profiles_dir().join("nightly_av1.json");
    assert_eq!(change["file"], saved.to_string_lossy().as_ref());

    let listed = env.run(&["profiles", "list", "--json"]);
    let names: Vec<String> = json_lines(&listed)[0]["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["name"].as_str().map(str::to_string))
        .collect();
    assert!(names.contains(&"Nightly AV1".to_string()), "{names:?}");

    let scan = env.run(&[
        "scan",
        &env.media_arg(),
        "--profile",
        "Nightly AV1",
        "--json",
    ]);
    assert!(scan.status.success(), "{}", stderr(&scan));
    assert!(
        json_lines(&scan)[0]["output"]
            .as_str()
            .unwrap()
            .ends_with("a.mkv")
    );

    let deleted = env.run(&["profiles", "delete", "Nightly AV1", "--json"]);
    assert!(deleted.status.success(), "{}", stderr(&deleted));
    assert_eq!(json_lines(&deleted)[0]["action"], "deleted");
    assert!(!saved.exists());
    let gone = env.run(&["profiles", "show", "Nightly AV1"]);
    assert_eq!(gone.status.code(), Some(2));
}

#[test]
fn import_refuses_existing_unless_replace_and_collisions_always() {
    let env = CliEnv::new();
    let first = export_fixture(&env, "a.json", "Foo Bar", "webm");
    let again = export_fixture(&env, "b.json", "foo bar", "mkv");
    let collide = export_fixture(&env, "c.json", "foo_bar", "mp4");

    assert!(env.run(&["profiles", "import", &first]).status.success());
    let exists = env.run(&["profiles", "import", &again]);
    assert_eq!(exists.status.code(), Some(1), "{}", stderr(&exists));
    assert!(
        env.run(&["profiles", "import", &again, "--replace"])
            .status
            .success()
    );
    let before = std::fs::read(env.profiles_dir().join("foo_bar.json")).unwrap();
    for extra in [&[][..], &["--replace"][..]] {
        let out = env.run(&[&["profiles", "import", collide.as_str()][..], extra].concat());
        assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
        assert!(stderr(&out).contains("foo bar"), "{}", stderr(&out));
    }
    assert_eq!(
        std::fs::read(env.profiles_dir().join("foo_bar.json")).unwrap(),
        before
    );
}

#[test]
fn import_invalid_file_or_name_exits_2() {
    let env = CliEnv::new();
    let bad = env.cwd().join("bad.json");
    std::fs::write(&bad, b"{ nope").unwrap();
    let good = export_fixture(&env, "g.json", "Fine", "webm");

    let cases: [&[&str]; 4] = [
        &["profiles", "import", &bad.to_string_lossy()],
        &["profiles", "import", &good, "--name", "../escape"],
        &["profiles", "import", &good, "--name", "1080p Shrinker"],
        &["profiles", "import", &good, "--name", ""],
    ];
    for args in cases {
        let out = env.run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", stderr(&out));
    }
    assert!(!env.cwd().join("escape.json").exists());
}

#[test]
fn delete_refuses_builtins_unknowns_and_other_profiles() {
    let env = CliEnv::new();
    saved_fixture(&env, "foo_bar");

    for name in ["1080p Shrinker", "vp9-good", "nope", "../x"] {
        let out = env.run(&["profiles", "delete", name]);
        assert_eq!(out.status.code(), Some(2), "{name}: {}", stderr(&out));
    }
    let other = env.run(&["profiles", "delete", "Foo Bar"]);
    assert_eq!(other.status.code(), Some(1), "{}", stderr(&other));
    assert!(env.profiles_dir().join("foo_bar.json").exists());
}

#[test]
fn delete_removes_a_corrupt_file() {
    let env = CliEnv::new();
    std::fs::create_dir_all(env.profiles_dir()).unwrap();
    let broken = env.profiles_dir().join("broken.json");
    std::fs::write(&broken, b"{ nope").unwrap();

    let out = env.run(&["profiles", "delete", "broken"]);

    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stderr(&out).contains("corrupt"), "{}", stderr(&out));
    assert!(!broken.exists());
}

#[test]
fn validate_software_profile_exits_0_and_unknown_exits_2() {
    let env = CliEnv::new();

    let ok = env.run(&["profiles", "validate", "vp9-good"]);
    assert_eq!(ok.status.code(), Some(0), "{}{}", stdout(&ok), stderr(&ok));
    assert!(stdout(&ok).contains("vp9-good - VALID"), "{}", stdout(&ok));

    let json = env.run(&["profiles", "validate", "vp9-good", "--json"]);
    let summary = &json_lines(&json)[0];
    assert_eq!(summary["schema"], 1);
    assert_eq!(summary["total"], 1);
    assert_eq!(summary["valid"], 1);

    let unknown = env.run(&["profiles", "validate", "vp9-good", "nope"]);
    assert_eq!(unknown.status.code(), Some(2), "{}", stdout(&unknown));
    assert!(
        stdout(&unknown).contains("nope - INVALID"),
        "{}",
        stdout(&unknown)
    );
}

#[test]
fn diff_identical_is_empty_and_different_lists_paths() {
    let env = CliEnv::new();

    let same = env.run(&["profiles", "diff", "vp9-good", "vp9-good", "--json"]);
    assert!(same.status.success(), "{}", stderr(&same));
    let line = &json_lines(&same)[0];
    assert_eq!(line["changes"], serde_json::json!([]));
    assert_eq!(line["a"]["source"], "internal");

    let differ = env.run(&["profiles", "diff", "vp9-good", "vp9-best"]);
    assert!(differ.status.success(), "{}", stderr(&differ));
    assert!(stdout(&differ).contains("name: "), "{}", stdout(&differ));
    assert!(stdout(&differ).contains(" → "), "{}", stdout(&differ));

    let unknown = env.run(&["profiles", "diff", "vp9-good", "nope"]);
    assert_eq!(unknown.status.code(), Some(2));
    assert!(unknown.stdout.is_empty());
}
