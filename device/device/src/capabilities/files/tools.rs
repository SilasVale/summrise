//! The declaration's implementation: the device side of `summrise_core::capabilities::files`.
//!
//! Extracted from `files.rs`. The parent re-exports `call`, `owns` and (in tests) `names`, so
//! the capability registry keeps calling the same paths; the write-baseline tests came along
//! with the arm they prove.

use super::*;

use base64::Engine as _;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use summrise_core::capabilities::files::CAPABILITY;

use crate::files_baseline::BASELINE_MAX_BYTES;
use crate::mcp::{parse, ToolError, BASE64, MAX_FILE_BYTES};

/// Whether `tool` is one this capability declares.
pub fn owns(tool: &str) -> bool {
    CAPABILITY
        .tools
        .iter()
        .any(|declared| declared.name == tool)
}

/// Every tool this capability declares, for the registry-alignment test.
#[cfg(test)]
pub fn names() -> impl Iterator<Item = &'static str> {
    CAPABILITY.tools.iter().map(|tool| tool.name)
}

/// Run one of this capability's tools.
///
/// The roots are passed in, not read from the device: a capability that reached for the app's config
/// would be a second place that knows where the sandbox is. The device resolves them once per call.
pub fn call(
    tool: &str,
    arguments: Map<String, Value>,
    ctx: &crate::capabilities::Ctx<'_>,
) -> Result<String, ToolError> {
    let workspace = ctx.files_root;
    let shared = ctx.files_shared_root;
    match tool {
        "files.read" => {
            let arguments: ReadArgs = parse(arguments, tool)?;
            let root = root_for(arguments.root.as_deref(), workspace, shared)?;
            let bytes = read(root, Path::new(&arguments.path), MAX_FILE_BYTES)
                .map_err(|error| refused(tool, error))?;
            match arguments.encoding {
                Encoding::Utf8 => String::from_utf8(bytes).map_err(|_| {
                    ToolError::Refused(format!(
                        "{tool}: the file is not UTF-8 text; ask for encoding \"base64\""
                    ))
                }),
                Encoding::Base64 => Ok(BASE64.encode(&bytes)),
            }
        }
        "files.write" => {
            let arguments: WriteArgs = parse(arguments, tool)?;
            let bytes = match arguments.encoding {
                Encoding::Utf8 => arguments.content.clone().into_bytes(),
                Encoding::Base64 => BASE64.decode(&arguments.content).map_err(|_| {
                    ToolError::Refused(format!("{tool}: the content is not valid base64"))
                })?,
            };
            let root = root_for(arguments.root.as_deref(), workspace, shared)?;

            // Capture the bounded pre-write bytes BEFORE the replace. `read_baseline_prefix` keeps a
            // flagged raw window for a file over the cap instead of refusing it: without that a
            // pre-existing (64 KiB, 1 MiB] file would get no baseline and a diff would present it
            // as newly created (T4-G1). Any failure other than NotFound is ignored: a baseline is
            // an aid, never a new reason to refuse a write. The capture is committed only after the
            // write succeeds, so a refused write leaves no baseline claiming a change that never
            // happened.
            let before =
                match read_baseline_prefix(root, Path::new(&arguments.path), BASELINE_MAX_BYTES) {
                    Ok((bytes, truncated)) => Some((bytes, true, truncated)),
                    Err(FilesError::NotFound) => Some((Vec::new(), false, false)),
                    Err(_) => None,
                };

            write(root, Path::new(&arguments.path), &bytes, MAX_FILE_BYTES)
                .map_err(|error| refused(tool, error))?;

            if let Some((before, existed, truncated)) = before {
                ctx.baselines.capture(
                    ctx.work_session.as_deref().unwrap_or("machine"),
                    &arguments.path,
                    &before,
                    existed,
                    truncated,
                );
            }

            Ok(json!({
                "path": arguments.path,
                "bytes": bytes.len(),
            })
            .to_string())
        }
        "files.mkdir" => {
            let arguments: PathArgs = parse(arguments, tool)?;
            let root = root_for(arguments.root.as_deref(), workspace, shared)?;
            mkdir(root, Path::new(&arguments.path)).map_err(|error| refused(tool, error))?;
            Ok(json!({ "path": arguments.path, "created": true }).to_string())
        }
        "files.list" => {
            let arguments: ListArgs = parse(arguments, tool)?;
            let root = root_for(arguments.root.as_deref(), workspace, shared)?;
            let path = Path::new(&arguments.path);
            let Some(offset) = arguments.offset else {
                let entries = list(root, path).map_err(|error| refused(tool, error))?;
                return Ok(Value::Array(entries_json(&entries)).to_string());
            };
            let page = list_page(root, path, offset).map_err(|error| refused(tool, error))?;
            let entries = entries_json(&page.entries);
            let next_offset = offset
                .checked_add(entries.len())
                .filter(|next| *next < page.total);
            Ok(json!({
                "entries": entries,
                "offset": offset,
                "total": page.total,
                "next_offset": next_offset,
            })
            .to_string())
        }
        other => Err(ToolError::Internal(format!(
            "{other}: the files capability does not declare this tool"
        ))),
    }
}

/// The root a path argument names, with the capability's own refusals.
fn root_for<'a>(
    requested: Option<&str>,
    workspace: &'a Path,
    shared: Option<&'a Path>,
) -> Result<&'a Path, ToolError> {
    match requested.unwrap_or("workspace") {
        "workspace" => Ok(workspace),
        "shared" => shared.ok_or_else(|| {
            ToolError::Refused(
                "files: no shared root is configured on this device; use root \"workspace\""
                    .to_owned(),
            )
        }),
        other => Err(ToolError::Refused(format!(
            "files: root {other:?} is not configured; use \"workspace\" or \"shared\""
        ))),
    }
}

fn refused(tool: &str, error: impl std::fmt::Display) -> ToolError {
    ToolError::Refused(format!("{tool}: {error}"))
}

fn entries_json(entries: &[Entry]) -> Vec<Value> {
    entries
        .iter()
        .map(|entry| {
            json!({
                "name": entry.name,
                "kind": match entry.kind {
                    Kind::File => "file",
                    Kind::Directory => "directory",
                    Kind::Other => "other",
                },
                "len": entry.len,
            })
        })
        .collect()
}

/// The arguments `files.read` and `files.mkdir` take.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PathArgs {
    path: String,
    /// `workspace` (the default) or the operator-configured `shared` root.
    root: Option<String>,
}

/// The arguments `files.list` takes.
///
/// Without `offset` the answer is the entry array (a directory over the cap is refused). With
/// `offset` the answer is one page plus the directory's total, so a caller can page a larger
/// directory.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    path: String,
    root: Option<String>,
    offset: Option<usize>,
}

/// The arguments `files.write` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteArgs {
    path: String,
    root: Option<String>,
    content: String,
    /// How `content` encodes the bytes: text (the default) or base64.
    #[serde(default)]
    encoding: Encoding,
}

/// The two encodings the file tools accept and return.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Encoding {
    /// UTF-8 text: the default, and what a human-readable file is.
    #[default]
    Utf8,
    /// Base64, for bytes that are not text.
    Base64,
}

/// The arguments `files.read` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    path: String,
    root: Option<String>,
    /// How to return the bytes: text (the default) or base64.
    #[serde(default)]
    encoding: Encoding,
}

#[cfg(test)]
mod write_baseline_tests {
    //! The `files.write` seam captures the pre-write bytes under the carried transaction's *work*
    //! session, never the terminal session, and a refused write captures nothing.

    use std::fs;
    use std::sync::Arc;

    use serde_json::{json, Map, Value};

    use super::*;
    use crate::capabilities::Ctx;
    use crate::files_baseline::Baselines;
    use crate::test_support::TempDir;

    /// Owns every dependency a [`Ctx`] borrows, so a test can call the real `files.write` arm while
    /// keeping the one store it later asserts against.
    struct CtxFixture {
        _dir: TempDir,
        root: PathBuf,
        data: PathBuf,
        release: crate::config::Release,
        store: crate::store::Store,
        memory: crate::capabilities::memory::Memory,
        records: crate::capabilities::records::Records,
        loops: Arc<crate::capabilities::loops::Loops>,
        terminal: crate::capabilities::terminal::PtyRegistry,
        txns: crate::txns::TxnRegistry,
        browser: crate::capabilities::browser::BrowserRegistry,
        monitor: Arc<crate::capabilities::monitor::MonitorRegistry>,
        runs: Arc<crate::capabilities::runs::Runs>,
        forwards: Arc<crate::capabilities::forward::ForwardRegistry>,
        plugins: Arc<crate::plugins::host::PluginHost>,
        audit: crate::mcp::Audit,
        restart: crate::restart::Hook,
        baselines: Baselines,
    }

    impl CtxFixture {
        fn new(label: &str) -> Self {
            let dir = TempDir::new(label);
            let root = dir.join("root");
            let data = dir.join("data");
            let install = dir.join("install");
            fs::create_dir_all(&root).expect("the workspace is creatable");
            fs::create_dir_all(&data).expect("the data dir is creatable");
            fs::create_dir_all(&install).expect("the install dir is creatable");
            let release = crate::config::Release::standalone();
            let store = crate::store::Store::new(&install, &data, release.clone());
            let memory = crate::capabilities::memory::Memory::new(&data);
            let terminal = crate::capabilities::terminal::PtyRegistry::new(
                store.clone(),
                Arc::new(tokio::sync::Mutex::new(())),
                crate::capabilities::terminal::Limits::default(),
            );
            let browser = crate::capabilities::browser::BrowserRegistry::new(&data, &install);
            let monitor = Arc::new(crate::capabilities::monitor::MonitorRegistry::new(&data));
            let runs = Arc::new(crate::capabilities::runs::Runs::new(&data, &root));
            let forwards = Arc::new(crate::capabilities::forward::ForwardRegistry::new(&data));
            let plugins = Arc::new(crate::plugins::host::PluginHost::load(&data));
            let audit = crate::mcp::Audit::new(&data);
            let records = crate::capabilities::records::Records::new(&data, "test", "");
            let loops = Arc::new(crate::capabilities::loops::Loops::new(&data, "test", ""));
            Self {
                _dir: dir,
                root,
                data,
                release,
                store,
                memory,
                records,
                loops,
                terminal,
                txns: crate::txns::TxnRegistry::new("test"),
                browser,
                monitor,
                runs,
                forwards,
                plugins,
                audit,
                restart: crate::restart::none(),
                baselines: Baselines::new(),
            }
        }

        /// `session` is the terminal session; `work_session` is the carried transaction's work
        /// session. They are deliberately different so a test can prove which one keys a baseline.
        fn ctx(&self, session: Option<&str>, work_session: Option<&str>) -> Ctx<'_> {
            Ctx {
                holder: summrise_core::Holder::install(),
                files_root: &self.root,
                files_shared_root: None,
                memory: &self.memory,
                records: &self.records,
                loops: &self.loops,
                loop_driver: None,
                terminal: &self.terminal,
                txns: &self.txns,
                browser: &self.browser,
                session: session.map(str::to_owned),
                work_session: work_session.map(str::to_owned),
                task: None,
                client: None,
                trace: "test-trace",
                subject: None,
                audit: &self.audit,
                monitor: &self.monitor,
                runs: &self.runs,
                forwards: &self.forwards,
                data_dir: &self.data,
                supervised: false,
                restart: &self.restart,
                bus: None,
                plugins: &self.plugins,
                store: &self.store,
                release_version: &self.release.version,
                baselines: &self.baselines,
                control: None,
            }
        }
    }

    fn write_args(path: &str, content: &str) -> Map<String, Value> {
        json!({ "path": path, "content": content })
            .as_object()
            .expect("a JSON object")
            .clone()
    }

    fn read_args(path: &str) -> Map<String, Value> {
        json!({ "path": path })
            .as_object()
            .expect("a JSON object")
            .clone()
    }

    /// `ToolError` deliberately has no `Debug` (its variants can carry an argument value), so a
    /// test asserts success with a fixed sentence instead of `Result::expect`.
    fn ok(result: Result<String, crate::mcp::ToolError>, label: &str) -> String {
        result.unwrap_or_else(|_| panic!("{label}"))
    }

    #[test]
    fn a_successful_write_records_the_pre_write_bytes_under_its_work_session() {
        let fixture = CtxFixture::new("files-baseline-work-session");
        let path = "notes/todo.txt";
        fs::create_dir(fixture.root.join("notes")).expect("the parent is creatable");
        ok(
            super::call(
                "files.write",
                write_args(path, "old"),
                &fixture.ctx(None, None),
            ),
            "the seed write succeeds",
        );

        let answer = ok(
            super::call(
                "files.write",
                write_args(path, "new"),
                &fixture.ctx(Some("terminal-1"), Some("work-boot-1")),
            ),
            "the write succeeds",
        );
        assert_eq!(answer, json!({ "path": path, "bytes": 3 }).to_string());

        let baseline = fixture
            .baselines
            .get("work-boot-1", path)
            .expect("a baseline under the work session");
        assert_eq!(baseline.bytes, b"old");
        assert!(baseline.existed);
        assert!(!baseline.truncated);
        assert!(
            fixture.baselines.get("terminal-1", path).is_none(),
            "the terminal session is never the attribution key"
        );

        let read = ok(
            super::call("files.read", read_args(path), &fixture.ctx(None, None)),
            "the file still reads",
        );
        assert_eq!(
            read, "new",
            "capturing a baseline never changes the write's bytes"
        );
    }

    #[test]
    fn an_unattributed_write_is_keyed_to_machine() {
        let fixture = CtxFixture::new("files-baseline-machine");
        let path = "notes/todo.txt";
        fs::create_dir(fixture.root.join("notes")).expect("the parent is creatable");
        ok(
            super::call(
                "files.write",
                write_args(path, "old"),
                &fixture.ctx(None, None),
            ),
            "the seed write succeeds",
        );

        ok(
            super::call(
                "files.write",
                write_args(path, "new"),
                &fixture.ctx(Some("terminal-1"), None),
            ),
            "the write succeeds",
        );

        let baseline = fixture
            .baselines
            .get("machine", path)
            .expect("an unattributed write is keyed to the machine");
        assert_eq!(baseline.bytes, b"old");
        assert!(baseline.existed);
        assert!(
            fixture.baselines.get("terminal-1", path).is_none(),
            "a terminal session is not an attribution key"
        );
        assert!(fixture.baselines.get("work-boot-1", path).is_none());
    }

    #[test]
    fn a_refused_write_records_no_baseline() {
        let fixture = CtxFixture::new("files-baseline-refused");
        let path = "missing/todo.txt";
        let error = super::call(
            "files.write",
            write_args(path, "new"),
            &fixture.ctx(Some("terminal-1"), Some("work-boot-1")),
        )
        .expect_err("a write whose parent is absent is refused");
        assert!(matches!(error, crate::mcp::ToolError::Refused(_)));

        assert!(fixture.baselines.get("work-boot-1", path).is_none());
        assert!(fixture.baselines.get("machine", path).is_none());
        assert!(fixture.baselines.get("terminal-1", path).is_none());
    }

    #[test]
    fn an_over_cap_pre_existing_file_gets_a_truncated_baseline() {
        let fixture = CtxFixture::new("files-baseline-over-cap");
        let path = "notes/large.txt";
        fs::create_dir(fixture.root.join("notes")).expect("the parent is creatable");
        // A write in (64 KiB, 1 MiB] is accepted, so this pre-existing file is a reachable case.
        // The baseline must keep a bounded raw prefix of it, never vanish and let a later diff
        // present the file as newly created (T4-G1, review-panel-s4-t2.md:82-94).
        let seed = "A".repeat(BASELINE_MAX_BYTES + 64);
        fs::write(fixture.root.join(path), seed.as_bytes()).expect("the large pre-existing file");

        ok(
            super::call(
                "files.write",
                write_args(path, "new"),
                &fixture.ctx(Some("terminal-1"), Some("work-boot-1")),
            ),
            "the write succeeds",
        );

        let baseline = fixture
            .baselines
            .get("work-boot-1", path)
            .expect("an over-cap pre-existing file still has a baseline");
        assert!(baseline.existed, "the file pre-existed the write");
        assert_eq!(baseline.bytes.len(), BASELINE_MAX_BYTES);
        assert!(
            baseline.truncated,
            "the pre-write prefix is honestly flagged"
        );
        assert_eq!(
            baseline.bytes.as_slice(),
            &seed.as_bytes()[..BASELINE_MAX_BYTES]
        );
    }
}
