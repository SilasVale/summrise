use serde_json::{json, Value};
use summrise_kiln::{DeviceConfig, ProjectConfig, WorkConfig};

fn project() -> Value {
    json!({
        "root": "/work/src/alpha",
        "preflight_script": "scripts/preflight.sh",
        "build_script": "scripts/build.sh",
        "package_mode": true,
        "allowed_packages": ["core", "app"],
        "artifact_globs": ["out/**/*.bin"],
        "env_file": "env.json",
        "allow_empty_artifacts": false
    })
}

fn work() -> Value {
    json!({ "version": 1, "projects": { "alpha": project() } })
}

fn parse(value: Value) -> Result<WorkConfig, summrise_kiln::ConfigError> {
    WorkConfig::from_value(value)
}

#[test]
fn valid_device_and_work_configs_parse() {
    let device: DeviceConfig = DeviceConfig::from_value(json!({
        "profile": "work-build",
        "projects": {
            "alpha": { "packages": ["core", "app"], "allow_full_build": false }
        }
    }))
    .unwrap();
    assert_eq!(device.profile, "work-build");
    assert_eq!(device.projects["alpha"].packages, ["core", "app"]);
    assert!(!device.projects["alpha"].allow_full_build);

    let work = parse(work()).unwrap();
    assert_eq!(work.version, 1);
    assert_eq!(work.projects["alpha"].build_script, "scripts/build.sh");
}

#[test]
fn unknown_versions_and_fields_fail_closed() {
    let mut value = work();
    value["version"] = json!(2);
    assert!(parse(value).is_err());
    let mut value = work();
    value["unexpected"] = json!(true);
    assert!(parse(value).is_err());
    let mut value = work();
    value["projects"]["alpha"]["unexpected"] = json!(true);
    assert!(parse(value).is_err());
}

#[test]
fn duplicate_project_ids_are_refused() {
    let text = format!(
        r#"{{"version":1,"projects":{{"same":{0},"same":{0}}}}}"#,
        project()
    );
    assert!(WorkConfig::from_json(&text).is_err());
}

#[test]
fn project_ids_and_packages_are_bounded_and_unique() {
    for id in ["", "Alpha", "bad/id", &"x".repeat(65)] {
        let mut value = work();
        let projects = value["projects"].as_object_mut().unwrap();
        let alpha = projects.remove("alpha").unwrap();
        projects.insert(id.to_owned(), alpha);
        assert!(parse(value).is_err(), "project id {id:?}");
    }
    let mut value = work();
    value["projects"]["alpha"]["allowed_packages"] = json!(["core", "core"]);
    assert!(parse(value).is_err());
    let mut value = work();
    value["projects"]["alpha"]["allowed_packages"] = json!(["bad/package"]);
    assert!(parse(value).is_err());
}

#[test]
fn script_and_env_paths_are_relative_normalized_and_contained() {
    for field in ["preflight_script", "build_script", "env_file"] {
        for path in [
            "/absolute/script",
            "../escape",
            "scripts/../../escape",
            "C:\\script",
        ] {
            let mut value = work();
            value["projects"]["alpha"][field] = json!(path);
            assert!(parse(value).is_err(), "{field} {path}");
        }
    }
    let mut value = work();
    value["projects"]["alpha"]["preflight_script"] = json!("scripts/./preflight.sh");
    assert!(parse(value.clone()).is_ok());
}

#[test]
fn package_and_full_build_policy_is_explicit() {
    let mut value = work();
    value["projects"]["alpha"]["package_mode"] = json!(false);
    assert!(parse(value).is_err(), "package mode needs allowed packages");
    let mut value = work();
    value["projects"]["alpha"]["package_mode"] = json!(true);
    value["projects"]["alpha"]["allowed_packages"] = json!([]);
    assert!(parse(value).is_err());
    let mut value = work();
    value["projects"]["alpha"]["package_mode"] = json!(false);
    value["projects"]["alpha"]["allowed_packages"] = json!(["core"]);
    assert!(parse(value).is_err());

    let mut value = work();
    value["projects"]["alpha"]["package_mode"] = json!(false);
    value["projects"]["alpha"]["allowed_packages"] = json!([]);
    assert!(parse(value.clone()).is_ok());
}

#[test]
fn artifact_globs_cannot_escape_and_empty_artifacts_are_explicit() {
    for glob in [
        "/absolute/*.bin",
        "../*.bin",
        "out/../../*.bin",
        "C:\\*.bin",
    ] {
        let mut value = work();
        value["projects"]["alpha"]["artifact_globs"] = json!([glob]);
        assert!(parse(value).is_err(), "glob {glob}");
    }
    let mut value = work();
    value["projects"]["alpha"]["artifact_globs"] = json!([]);
    assert!(parse(value.clone()).is_err());
    value["projects"]["alpha"]["allow_empty_artifacts"] = json!(true);
    assert!(parse(value.clone()).is_ok());
}

#[test]
fn windows_relative_paths_are_valid_but_backslash_parent_is_refused() {
    let mut value = work();
    value["projects"]["alpha"]["preflight_script"] = json!(r"ci\build.sh");
    assert!(parse(value.clone()).is_ok());
    let mut value = work();
    value["projects"]["alpha"]["preflight_script"] = json!(r"scripts\..\escape");
    assert!(parse(value).is_err());
    let mut value = work();
    value["projects"]["alpha"]["artifact_globs"] = json!([r"out\..\*.bin"]);
    assert!(parse(value).is_err());
}

#[test]
fn package_project_and_glob_boundaries_are_enforced() {
    let mut value = work();
    value["projects"]["alpha"]["allowed_packages"] =
        Value::Array((0..64).map(|index| json!(format!("p{index}"))).collect());
    assert!(parse(value.clone()).is_ok());
    value["projects"]["alpha"]["allowed_packages"]
        .as_array_mut()
        .unwrap()
        .push(json!("p64"));
    assert!(parse(value).is_err());

    let mut value = work();
    value["projects"]["alpha"]["allowed_packages"] = json!(["x".repeat(64)]);
    assert!(parse(value.clone()).is_ok());
    value["projects"]["alpha"]["allowed_packages"] = json!(["x".repeat(65)]);
    assert!(parse(value).is_err());

    let mut value = work();
    value["projects"]["alpha"]["artifact_globs"] = Value::Array(
        (0..256)
            .map(|index| json!(format!("out/{index}.bin")))
            .collect(),
    );
    assert!(parse(value.clone()).is_ok());
    value["projects"]["alpha"]["artifact_globs"]
        .as_array_mut()
        .unwrap()
        .push(json!("out/256.bin"));
    assert!(parse(value).is_err());

    let projects: serde_json::Map<String, Value> = (0..256)
        .map(|index| (format!("p{index}"), project()))
        .collect();
    assert!(parse(json!({ "version": 1, "projects": projects })).is_ok());
    let mut projects: serde_json::Map<String, Value> = (0..256)
        .map(|index| (format!("p{index}"), project()))
        .collect();
    projects.insert("p256".to_owned(), project());
    assert!(parse(json!({ "version": 1, "projects": projects })).is_err());
}

#[test]
fn device_policy_boundaries_and_invalid_fields_are_refused() {
    let mut device = json!({
        "profile": "work-build",
        "projects": {
            "alpha": {
                "packages": (0..64).map(|index| format!("p{index}")).collect::<Vec<_>>(),
                "allow_full_build": false
            }
        }
    });
    assert!(DeviceConfig::from_value(device.clone()).is_ok());
    device["projects"]["alpha"]["packages"]
        .as_array_mut()
        .unwrap()
        .push(json!("p64"));
    assert!(DeviceConfig::from_value(device).is_err());

    for device in [
        json!({ "profile": "bad/profile", "projects": { "alpha": { "packages": ["core"], "allow_full_build": false } } }),
        json!({ "profile": "work-build", "projects": { "Bad": { "packages": ["core"], "allow_full_build": false } } }),
        json!({ "profile": "work-build", "projects": { "alpha": { "packages": [], "allow_full_build": false } } }),
    ] {
        assert!(DeviceConfig::from_value(device).is_err());
    }
}

#[test]
fn errors_never_echo_roots_secret_values_or_paths() {
    let mut value = work();
    value["projects"]["alpha"]["root"] = json!("/work/secret-root");
    value["projects"]["alpha"]["preflight_script"] = json!("../secret-script");
    let error = parse(value).unwrap_err();
    let text = error.to_string();
    assert!(!text.contains("secret-root"), "{text}");
    assert!(!text.contains("secret-script"), "{text}");
    assert!(!text.contains("/work"), "{text}");
}

#[test]
fn project_config_is_constructible_with_closed_fields() {
    let config = ProjectConfig {
        root: "/work/src/alpha".to_owned(),
        preflight_script: "scripts/preflight.sh".to_owned(),
        build_script: "scripts/build.sh".to_owned(),
        package_mode: false,
        allowed_packages: Vec::new(),
        artifact_globs: vec!["out/**/*.bin".to_owned()],
        env_file: None,
        allow_empty_artifacts: false,
    };
    assert_eq!(config.root, "/work/src/alpha");
}
