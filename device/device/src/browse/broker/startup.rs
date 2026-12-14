//! Broker startup: the shared state, the `--browse-broker` command line, and serving.
//!
//! Extracted from `broker.rs`; the public paths are unchanged (`broker::from_args` and
//! `broker::run` are re-exported by the parent, which keeps the router and handlers).

use super::*;

#[derive(Clone)]
pub(super) struct AppState {
    pub(super) inner: Arc<Mutex<Inner>>,
    pub(super) token: String,
    pub(super) stopping: watch::Sender<bool>,
}

/// The parsed `--browse-broker` command line.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct BrokerArgs {
    port: u16,
    data: PathBuf,
    /// The device's install root. The broker cannot derive it from its own executable: on a
    /// versioned install the device runs from `<install>/versions/<name>/`.
    install: Option<PathBuf>,
}

/// Parse `--browse-broker --port <p> --data <dir> [--install <root>]`. The token is never a
/// command-line argument.
fn parse_args(args: &[OsString]) -> Result<BrokerArgs, String> {
    let mut port = 0u16;
    let mut data: Option<PathBuf> = None;
    let mut install: Option<PathBuf> = None;
    let mut index = 0;
    while index < args.len() {
        let flag = args[index].to_str();
        match flag {
            Some("--port") => {
                index += 1;
                port = args
                    .get(index)
                    .and_then(|value| value.to_str())
                    .and_then(|value| value.parse::<u16>().ok())
                    .ok_or("--port needs a TCP port number (0 picks a free loopback port)")?;
            }
            Some("--data") => {
                index += 1;
                let value = args
                    .get(index)
                    .map(PathBuf::from)
                    .filter(|path| !path.as_os_str().is_empty())
                    .ok_or("--data needs a directory")?;
                data = Some(value);
            }
            Some("--install") => {
                index += 1;
                let value = args
                    .get(index)
                    .map(PathBuf::from)
                    .filter(|path| !path.as_os_str().is_empty())
                    .ok_or("--install needs a directory")?;
                install = Some(value);
            }
            other => return Err(format!("unexpected browse argument: {other:?}")),
        }
        index += 1;
    }
    Ok(BrokerArgs {
        port,
        data: data.ok_or("--data is required")?,
        install,
    })
}

pub async fn from_args(args: &[OsString]) -> Result<(), String> {
    let parsed = parse_args(args)?;
    run(parsed.port, parsed.data, parsed.install).await
}

/// The install root the broker resolves the managed pack under.
///
/// The device passes the root it was started with. Without it, the broker's own executable
/// directory is only correct on a flat install: on a versioned install the executable is
/// `<install>/versions/<name>/summrise-device.exe`, so the version directory is climbed first.
fn install_root(explicit: Option<PathBuf>, exe: Option<&Path>) -> PathBuf {
    explicit
        .or_else(|| {
            exe.and_then(Path::parent)
                .map(crate::updater::install_root_of)
        })
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Bind loopback, announce the bound port, and serve until drained or shut down.
pub async fn run(port: u16, data: PathBuf, install: Option<PathBuf>) -> Result<(), String> {
    let token = std::env::var(TOKEN_ENV)
        .map_err(|_| format!("{TOKEN_ENV} must be set for --browse-broker"))?;
    if token.is_empty() {
        return Err(format!("{TOKEN_ENV} must not be empty"));
    }
    register_secret(&token);
    fs::create_dir_all(&data)
        .map_err(|error| format!("cannot create browse data directory: {error}"))?;
    let install = install_root(install, std::env::current_exe().ok().as_deref());

    let (stopping, stop_rx) = watch::channel(false);
    let state = AppState {
        inner: Arc::new(Mutex::new(Inner::new(data, install))),
        token,
        stopping,
    };
    let app = router(state.clone());

    let listener = TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|error| format!("cannot bind the browse broker: {error}"))?;
    let bound = listener
        .local_addr()
        .map_err(|error| format!("cannot read the bound address: {error}"))?;
    println!("{READY_LINE} {}", bound.port());
    use std::io::Write as _;
    let _ = std::io::stdout().flush();

    let supervisor = tokio::spawn(supervise(
        state.inner.clone(),
        state.stopping.clone(),
        stop_rx,
    ));
    let mut stop_signal = state.stopping.subscribe();
    let graceful = async move {
        while !*stop_signal.borrow_and_update() {
            if stop_signal.changed().await.is_err() {
                break;
            }
        }
    };
    axum::serve(listener, app)
        .with_graceful_shutdown(graceful)
        .await
        .map_err(|error| format!("the browse broker stopped: {error}"))?;
    supervisor.abort();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The broker is a child of the device, and on a versioned install the device runs from
    /// `<install>/versions/<name>/`. The broker's own executable directory is therefore NOT the
    /// install root: the device must pass the root it was started with, or
    /// `<install>/browser/current` is looked for under the versions directory forever.
    #[test]
    fn browse_install_argument_is_the_device_install_root() {
        let args = [
            OsString::from("--port"),
            OsString::from("0"),
            OsString::from("--data"),
            OsString::from("/data/dir"),
            OsString::from("--install"),
            OsString::from(r"E:\Program Files\Summrise"),
        ];
        let parsed = parse_args(&args).expect("the broker accepts --install");
        assert_eq!(parsed.port, 0);
        assert_eq!(parsed.data, PathBuf::from("/data/dir"));
        assert_eq!(
            parsed.install,
            Some(PathBuf::from(r"E:\Program Files\Summrise"))
        );
    }

    /// A flat install keeps working without the new argument: the broker falls back to its own
    /// executable directory, which on a flat layout is the install root.
    #[test]
    fn browse_install_argument_is_optional_for_a_flat_install() {
        let args = [
            OsString::from("--port"),
            OsString::from("0"),
            OsString::from("--data"),
            OsString::from("/data/dir"),
        ];
        let parsed = parse_args(&args).expect("--install is optional");
        assert_eq!(parsed.install, None);
    }

    /// Without the argument, the fallback must still find a versioned install's root: the broker
    /// runs from `<install>/versions/<name>/` exactly like the device that spawned it.
    #[test]
    fn browse_fallback_install_root_skips_the_version_directory() {
        use crate::test_support::TempDir;

        let dir = TempDir::new("versioned-install");
        let install = dir.join("Summrise");
        let version = install.join("versions").join("2.0.46");
        fs::create_dir_all(&version).expect("the version directory is creatable");
        fs::write(install.join("current.txt"), "2.0.46").expect("the pointer is writable");

        let exe = version.join("summrise-device.exe");
        assert_eq!(install_root(None, Some(&exe)), install);
        assert_eq!(
            install_root(Some(PathBuf::from("/given")), Some(&exe)),
            PathBuf::from("/given"),
            "an explicit install root wins"
        );
    }
}
