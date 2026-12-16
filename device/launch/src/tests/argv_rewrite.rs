use super::*;

#[test]
fn the_service_argv_names_the_install_data_and_port_the_app_is_given() {
    use std::ffi::OsString;

    let install = Path::new("/srv/Summrise");
    let data = Path::new("/var/lib/summrise");
    let argv = service_launch_arguments(install, data, 19_001);
    assert_eq!(
        argv,
        vec![
            OsString::from("service"),
            OsString::from("--install"),
            install.as_os_str().to_os_string(),
            OsString::from("--data"),
            data.as_os_str().to_os_string(),
            OsString::from("--port"),
            OsString::from("19001"),
        ]
    );
    assert_eq!(
        console_link(data),
        Path::new("/var/lib/summrise/console.json"),
        "the deployment link travels with the data directory the argv names"
    );
}

#[test]
fn the_app_child_argv_carries_the_release_facts_from_the_booted_sidecar() {
    use std::ffi::OsString;

    let config = Config {
        install: PathBuf::from("/srv/Summrise"),
        data: PathBuf::from("/var/lib/summrise"),
        port: 19_001,
    };
    let sidecar = Sidecar {
        version: "2.0.3".to_owned(),
        channel: "canary".to_owned(),
        sha256: "b1946ac92492d2347c6235b4d2611184".to_owned(),
        signature: "00".repeat(64),
    };

    let argv = app_arguments(&config, &sidecar);

    assert_eq!(
        argv,
        vec![
            OsString::from("--install"),
            config.install.as_os_str().to_os_string(),
            OsString::from("--data"),
            config.data.as_os_str().to_os_string(),
            OsString::from("--port"),
            OsString::from("19001"),
            OsString::from("--release-version"),
            OsString::from("2.0.3"),
            OsString::from("--release-sha"),
            OsString::from("b1946ac92492d2347c6235b4d2611184"),
            OsString::from("--release-channel"),
            OsString::from("canary"),
            OsString::from("--token-file"),
            install_token(&config.data).as_os_str().to_os_string(),
        ],
        "the app records one release identity: version, digest and channel from the sidecar \
             the launcher actually booted"
    );
}
