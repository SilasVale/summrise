//! The run-limits resolution layer: reads the contract and the on-disk sentinels, resolves the
//! variant selection and the seven sentences, split out of `run_limits.rs`.
//!
//! Every read is lossy-UTF-8 with libuv-shaped error codes (D-RL-2), and an explicit selection
//! must agree with what the sentinels say. The contract's shape rules live in `contract`; the
//! parity check against the Rust and TypeScript surfaces stays in the parent.

use std::path::Path;

use serde_json::Value;

use super::contract::{assert_exact_keys, validate_contract};
use super::types::{
    Resolved, Selection, AXES, CONTRACT_REL, DEDUPE_SENTINEL, EXIT_SENTINEL, PENDING_SENTINEL,
};

pub(super) fn fail(surface: &str, message: &str) -> String {
    format!("{surface}: {message}")
}

pub(super) fn describe_selection(selection: &Selection) -> String {
    format!(
        "dedupe={} exit={} worker={}",
        selection.dedupe, selection.exit, selection.worker
    )
}

/// libuv error code for a failed read, as the mjs embeds `error.code`.
fn node_error_code(error: &std::io::Error) -> String {
    match error.raw_os_error() {
        Some(2) => "ENOENT".to_owned(),
        Some(13) => "EACCES".to_owned(),
        Some(17) => "EEXIST".to_owned(),
        Some(20) => "ENOTDIR".to_owned(),
        Some(21) => "EISDIR".to_owned(),
        Some(22) => "EINVAL".to_owned(),
        Some(36) => "ENAMETOOLONG".to_owned(),
        Some(40) => "ELOOP".to_owned(),
        _ => error.to_string(),
    }
}

/// Node's `readFileSync(path, "utf8")`: bytes decoded lossy-UTF-8 (D-RL-2).
fn read_text(root: &Path, rel: &str) -> Result<String, std::io::Error> {
    let bytes = std::fs::read(root.join(rel))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub(super) fn read_surface(root: &Path, rel: &str) -> Result<String, String> {
    read_text(root, rel).map_err(|error| {
        fail(
            rel,
            &format!("cannot read surface ({})", node_error_code(&error)),
        )
    })
}

pub(super) fn load_contract(root: &Path) -> Result<Value, String> {
    let text = read_text(root, CONTRACT_REL).map_err(|error| {
        fail(
            CONTRACT_REL,
            &format!("cannot read fixture ({})", node_error_code(&error)),
        )
    })?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|error| fail(CONTRACT_REL, &format!("invalid JSON ({error})")))?;
    validate_contract(&value, CONTRACT_REL)?;
    Ok(value)
}

struct Sentinels {
    dedupe: bool,
    pending: bool,
    exit: bool,
}

fn sentinels(root: &Path) -> Sentinels {
    Sentinels {
        dedupe: root.join(DEDUPE_SENTINEL).exists(),
        pending: root.join(PENDING_SENTINEL).exists(),
        exit: root.join(EXIT_SENTINEL).exists(),
    }
}

pub(super) fn resolve_sentences(
    root: &Path,
    selection: Option<&Value>,
) -> Result<Resolved, String> {
    let contract = load_contract(root)?;
    let present = sentinels(root);
    let resolved_selection = Selection {
        dedupe: if present.dedupe {
            "durable512"
        } else {
            "bootScoped64"
        }
        .to_owned(),
        exit: if present.pending {
            "supervisor"
        } else {
            "detached"
        }
        .to_owned(),
        worker: if present.pending {
            "typedRefusal"
        } else {
            "threadFallback"
        }
        .to_owned(),
    };

    if let Some(selection) = selection {
        assert_exact_keys(selection, &AXES, "selection")?;
        let explicit = Selection {
            dedupe: selection_axis(selection, "dedupe")?,
            exit: selection_axis(selection, "exit")?,
            worker: selection_axis(selection, "worker")?,
        };
        if explicit != resolved_selection {
            return Err(format!(
                "selection: explicit {} disagrees with files on disk ({}; \
                 runs_dedupe={} runs_pending={} runs_exit={})",
                describe_selection(&explicit),
                describe_selection(&resolved_selection),
                present.dedupe,
                present.pending,
                present.exit
            ));
        }
    }

    let literal = |path: &[&str]| -> String {
        let mut value = &contract;
        for key in path {
            value = &value[*key];
        }
        value.as_str().expect("validated string literal").to_owned()
    };
    let sentences = vec![
        ("accepted".to_owned(), literal(&["stable", "accepted"])),
        ("unknown".to_owned(), literal(&["stable", "unknown"])),
        ("replayed".to_owned(), literal(&["stable", "replayed"])),
        (
            "finalRecord".to_owned(),
            literal(&["stable", "finalRecord"]),
        ),
        (
            "dedupe".to_owned(),
            literal(&["variants", "dedupe", &resolved_selection.dedupe]),
        ),
        (
            "exit".to_owned(),
            literal(&["variants", "exit", &resolved_selection.exit]),
        ),
        (
            "worker".to_owned(),
            literal(&["variants", "worker", &resolved_selection.worker]),
        ),
    ];
    Ok(Resolved {
        sentences,
        selection: resolved_selection,
    })
}

fn selection_axis(selection: &Value, axis: &str) -> Result<String, String> {
    match selection[axis].as_str() {
        Some(value) => Ok(value.to_owned()),
        None => Err(fail(
            "selection",
            &format!("{axis} must be a variant name string"),
        )),
    }
}
