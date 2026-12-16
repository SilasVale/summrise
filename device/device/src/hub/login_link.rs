//! The hub's login-link one-shot: mint one two-minute one-time code and print the entry URL.
//!
//! `summrise-device --login-link <entry-origin> --data <hub-data>` is an operator command run on
//! the hub host while the hub is serving. It must not take the control store's lock (the serving
//! hub holds it for the life of the process) and must not open a second control role: it resolves
//! the same `role.json`, reads `<control>/workspace.json`, and writes `<control>/login.code`
//! through the control crate's lock-free custody mint — the one file the hub's exchange spend
//! reads. No second store, no token, no assertion, no listener.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use summrise_control::config::LOGIN_CODE_TTL_MS;
use summrise_control::identity::{mint_login_code, LOGIN_CODE_FILE};
use summrise_control::workspace::Workspace;

use crate::config::role_file::RoleOverrides;
use crate::config::{Role, RoleConfig};

/// What a successful mint prints: the ready-to-open entry link and the file it wrote.
struct Link {
    /// The one-time entry URL, on stdout.
    link: String,
    /// `<control>/login.code`, named on stderr.
    path: PathBuf,
}

/// The `--login-link` one-shot entry: returns the process exit code (`0` minted, `2` refused).
pub(crate) fn main(args: &[OsString]) -> ExitCode {
    ExitCode::from(run(args))
}

fn run(args: &[OsString]) -> u8 {
    match execute(args) {
        Ok(link) => {
            eprintln!(
                "summrise-device: wrote {} (valid two minutes)",
                link.path.display()
            );
            println!("{}", link.link);
            0
        }
        Err(message) => {
            eprintln!("summrise-device: {message}");
            2
        }
    }
}

/// Parse exactly `--login-link <entry-origin> --data <data>`: both required, no `--role`, no
/// environment or auto-detection, no extra positional.
fn parse(args: &[OsString]) -> Result<(String, PathBuf), String> {
    let mut origin: Option<String> = None;
    let mut data: Option<PathBuf> = None;
    let mut iter = args.iter();
    while let Some(argument) = iter.next() {
        let Some(text) = argument.to_str() else {
            return Err(usage());
        };
        match text {
            "--data" => {
                let Some(value) = iter.next() else {
                    return Err(usage());
                };
                if value.is_empty() || data.is_some() {
                    return Err(usage());
                }
                data = Some(PathBuf::from(value.to_os_string()));
            }
            "--login-link" => return Err(usage()),
            flag if flag.starts_with("--") => return Err(usage()),
            value => {
                if origin.is_some() {
                    return Err(usage());
                }
                origin = Some(value.to_owned());
            }
        }
    }
    let Some(origin) = origin else {
        return Err(usage());
    };
    let Some(data) = data else {
        return Err(usage());
    };
    let scheme_ok = ["http://", "https://"].iter().any(|scheme| {
        origin
            .strip_prefix(scheme)
            .is_some_and(|rest| !rest.is_empty())
    });
    if !scheme_ok || origin.chars().any(char::is_whitespace) {
        return Err(usage());
    }
    Ok((origin, data))
}

fn usage() -> String {
    "--login-link needs <entry-origin> --data <data> \
     (usage: summrise-device --login-link <entry-origin> --data <data>; \
     <entry-origin> starts with http:// or https://)"
        .to_owned()
}

/// Resolve the hub role, read its control workspace and mint the code lock-free. Every refusal
/// writes nothing: the role and workspace are read before the one write (`<control>/login.code`).
fn execute(args: &[OsString]) -> Result<Link, String> {
    let (origin, data) = parse(args)?;
    let role = RoleConfig::resolve(&data, RoleOverrides::default())
        .map_err(|error| format!("the role facts are unusable: {error}"))?;
    if role.role != Role::Hub {
        return Err(format!(
            "requires the hub role: write {}/role.json with \"role\": \"hub\"",
            data.display()
        ));
    }
    let control_dir = role.control.store_path(&data);
    let workspace = match Workspace::load_strict(&control_dir) {
        Ok(Some(workspace)) => workspace,
        Ok(None) => {
            return Err(format!(
                "no control workspace at {}; run --designate-hub first",
                control_dir.display()
            ))
        }
        Err(error) => {
            return Err(format!(
                "the control workspace at {} is unusable: {error}",
                control_dir.display()
            ))
        }
    };
    let now_ms = u64::try_from(crate::http::now_ms())
        .map_err(|_| "the system clock is before the Unix epoch".to_owned())?;
    let minted =
        mint_login_code(&control_dir, &workspace.id, now_ms, LOGIN_CODE_TTL_MS).map_err(|_| {
            format!(
                "the login code could not be written under {}",
                control_dir.display()
            )
        })?;
    Ok(Link {
        link: entry_link(&origin, &minted.code),
        path: control_dir.join(LOGIN_CODE_FILE),
    })
}

/// Append the one-time code to the entry origin: `?code=` normally, `&code=` when the origin
/// already carries a query.
fn entry_link(origin: &str, code: &str) -> String {
    let separator = if origin.contains('?') { '&' } else { '?' };
    format!("{origin}{separator}code={code}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_link_separator_follows_an_existing_query() {
        assert_eq!(
            entry_link("https://console.example", "ab"),
            "https://console.example?code=ab"
        );
        assert_eq!(
            entry_link("https://console.example/?tenant=1", "ab"),
            "https://console.example/?tenant=1&code=ab"
        );
        assert_eq!(
            entry_link("http://localhost:7736", "ab"),
            "http://localhost:7736?code=ab"
        );
    }

    #[test]
    fn a_non_absolute_origin_is_refused_with_usage() {
        for origin in [
            "console.example",
            "/relative/path",
            "ftp://console.example",
            "https://",
            "https://console example",
        ] {
            let error = parse(&args(&[origin, "--data", "/tmp/hub"]))
                .expect_err("a non-absolute origin is refused");
            assert!(error.contains("--login-link"), "{origin}: {error}");
            assert!(error.contains("http://"), "{origin}: {error}");
            assert!(error.contains("https://"), "{origin}: {error}");
        }
        let (origin, data) =
            parse(&args(&["https://console.example", "--data", "/tmp/hub"])).expect("valid");
        assert_eq!(origin, "https://console.example");
        assert_eq!(data, PathBuf::from("/tmp/hub"));
    }

    #[test]
    fn usage_and_unknown_flags_exit_two() {
        let cases: Vec<Vec<&str>> = vec![
            vec![],
            vec!["https://console.example"],
            vec!["--data", "/tmp/hub"],
            vec!["https://console.example", "--data"],
            vec!["https://console.example", "--data", "/tmp/hub", "--bogus"],
            vec!["https://console.example", "--data", "/tmp/hub", "extra"],
            vec!["--role", "hub", "--data", "/tmp/hub"],
        ];
        for case in cases {
            assert_eq!(run(&args(&case)), 2, "{case:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_node_role_or_absent_role_file_is_refused_without_writing() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = crate::test_support::TempDir::new("login-link-node");
        let data = dir.join("data");
        let data_text = data.to_str().expect("utf8 data path");
        // No role.json: a node, refused before any file is touched.
        assert_eq!(
            run(&args(&["https://console.example", "--data", data_text])),
            2
        );
        assert!(!data.join("control/login.code").exists());
        assert!(!data.join("control").exists());

        // An explicit node role is refused the same way.
        std::fs::create_dir_all(&data).expect("the data directory");
        let role = data.join("role.json");
        std::fs::write(&role, r#"{"role":"node"}"#).expect("role.json");
        std::fs::set_permissions(&role, std::fs::Permissions::from_mode(0o600))
            .expect("role.json is private");
        assert_eq!(
            run(&args(&["https://console.example", "--data", data_text])),
            2
        );
        assert!(!data.join("control/login.code").exists());
    }
}
