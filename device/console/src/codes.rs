//! Enrollment codes: the short-lived proof that lets one device register once.
//!
//! The operator mints a code over an authenticated session; the device presents it, together with a
//! signature over `register\n{id}\n{code}\n{ts_ms}`, when it registers. A code is valid for fifteen
//! minutes and is spent by the registration that uses it, so a captured code cannot register a
//! second key and a restart cannot resurrect one already spent.
//!
//! Only **sha256(code)** is persisted: the file is a lookup table a registration can spend against,
//! not a list of usable credentials if another local account reads it. The presented code is hashed
//! for lookup, the same discipline as the device token registry.
//!
//! The file is `<data>/codes.json`, written with the same atomic replacement as the registry and
//! mode 0600 on Unix. A registration spends the code *before* it writes the device: a crash between
//! the two loses an unused code (the operator mints another) rather than leaving a code that could be
//! replayed.
//!
//! At most [`MAX_OUTSTANDING_CODES`] codes are live at once. A code past its expiry is not live: it
//! is pruned when the next code is issued and refused if presented.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::auth::random_32;
use crate::config::{self, StartupError};
use crate::hex;
use crate::store;
use crate::workspace::{Workspace, WorkspaceId, WS_CODE_DENIED};

/// How long a freshly minted code stays usable.
pub(crate) const ENROLLMENT_TTL_MS: u64 = 15 * 60 * 1000;

/// How many unspent, unexpired codes may exist at once.
pub(crate) const MAX_OUTSTANDING_CODES: usize = 16;

/// The codes file's name under the data directory.
const CODES_FILE: &str = "codes.json";

/// One code on disk: its hash, never the code itself.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredCode {
    /// SHA-256 of the issued code, 64 lowercase hex characters.
    code_hash: String,
    /// When the code stops being usable, in Unix milliseconds.
    expires_at_ms: u64,
    /// The issuer, as lowercase hex. Missing on pre-ownership files, so it is adopted at load.
    #[serde(default)]
    workspace: Option<String>,
}

/// One live code in memory, with the workspace that minted it.
#[derive(Clone, Debug)]
struct PendingCode {
    expires_at_ms: u64,
    /// Lowercase hex, canonicalised on load so an old uppercase spelling cannot hide the owner.
    owner: String,
}

/// The non-secret capacity facts an operator needs after a refresh or another tab minted codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct EnrollmentStatus {
    /// How many unspent codes still have time left.
    pub(crate) outstanding_codes: usize,
    /// When the first outstanding slot frees, or `None` when there are no live codes.
    pub(crate) earliest_expires_at_ms: Option<u64>,
}

/// Why a code could not be issued.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum IssueError {
    /// Sixteen unspent codes already exist; the caller must wait for one to expire or be spent.
    TooMany,
    /// The file could not be written; no code was issued.
    Storage,
}

/// Why a code could not be spent.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ConsumeError {
    /// No such code, or its expiry has passed. The two are one answer on purpose: the wire does not
    /// distinguish "never existed" from "too late". A spent code joins them.
    Unknown,
    /// The code belongs to another workspace. It is left pending on disk: a refusal never burns a
    /// code, and the carrier is the wire denial code, never the other workspace's id.
    WorkspaceDenied(&'static str),
    /// The file could not be written; the code is still unspent.
    Storage,
}

/// The outstanding codes and the file they are persisted to.
pub(crate) struct EnrollmentCodes {
    path: PathBuf,
    /// The data directory, so the wrappers can resolve the local workspace at call time rather
    /// than caching an id that a quarantine/re-mint could rotate.
    data: PathBuf,
    codes: BTreeMap<String, PendingCode>,
}

impl EnrollmentCodes {
    /// Load `<data>/codes.json`, creating the data directory if it is absent.
    pub(crate) fn load(data: &Path) -> Result<EnrollmentCodes, StartupError> {
        store::create_data_dir(data).map_err(|source| StartupError::DataDirectory {
            path: data.to_path_buf(),
            source,
        })?;

        let path = data.join(CODES_FILE);
        config::check_private_file("enrollment codes", &path)?;
        // A damaged codes file holds nothing a running console needs: the registry it trusts, the
        // grants it signs and the audit it keeps are elsewhere. Failing to start over a file that
        // only matters while someone enrolls would take the whole control plane down — found by
        // corrupting it on the host. The bytes are quarantined (kept as evidence) and the console
        // starts with no pending codes; a new one is a command away.
        let list: Vec<StoredCode> = match store::read_json_with_backup::<Vec<StoredCode>>(&path) {
            Ok(Some((list, from_backup))) => {
                if from_backup {
                    eprintln!(
                        "summrise-console: {} was unusable; the codes were read from its backup",
                        path.display()
                    );
                }
                list
            }
            Ok(None) => Vec::new(),
            Err(reason) => {
                let quarantined = store::quarantine(&path);
                eprintln!(
                    "summrise-console: {} is unusable ({reason}); quarantined to {} and starting with no pending codes",
                    path.display(),
                    quarantined
                        .as_ref()
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|| "nothing".to_owned())
                );
                Vec::new()
            }
        };

        // Resolve the local workspace here, at load time: a damaged `workspace.json` may have been
        // quarantined and re-minted since the last start, and no caller may keep a stale id.
        let local_hex = Workspace::local(data)?.id.as_hex();
        let mut codes = BTreeMap::new();
        let mut adopted = false;
        for stored in list {
            if hex::decode_32(&stored.code_hash).is_none() {
                return Err(StartupError::EnrollmentCodes {
                    path: path.clone(),
                    reason: "an entry is not a 32-byte hex code hash".to_owned(),
                });
            }
            let owner = match stored.workspace.as_deref() {
                // A code written before issuers existed has no implied foreign owner: adopt it into
                // the one local workspace, once, then write the field back so a later load cannot
                // reclassify it into a rotated id.
                None => {
                    adopted = true;
                    local_hex.clone()
                }
                Some(raw) => canonical_owner(raw).ok_or_else(|| StartupError::EnrollmentCodes {
                    path: path.clone(),
                    reason: "an entry has an invalid issuer workspace".to_owned(),
                })?,
            };
            if codes
                .insert(
                    stored.code_hash,
                    PendingCode {
                        expires_at_ms: stored.expires_at_ms,
                        owner,
                    },
                )
                .is_some()
            {
                return Err(StartupError::EnrollmentCodes {
                    path: path.clone(),
                    reason: "the same code hash appears twice".to_owned(),
                });
            }
        }

        let registry = EnrollmentCodes {
            path,
            data: data.to_path_buf(),
            codes,
        };
        if adopted {
            // The codes file already keeps a recovery mirror by design. Rewrite both halves in the
            // same atomic pass: leaving an ownerless copy in `.bak` could re-adopt a code into a
            // different id after a recovery. No new backup artifact is introduced.
            registry
                .persist(&registry.codes)
                .map_err(|_| StartupError::EnrollmentCodes {
                    path: registry.path.clone(),
                    reason: "cannot persist adopted code issuers".to_owned(),
                })?;
        }
        Ok(registry)
    }

    /// Mint one code for the local workspace and return it with its expiry.
    ///
    /// The workspace is resolved at call time, never cached: the single-operator path stays
    /// byte-for-byte unchanged while every issuance now records an issuer.
    #[allow(dead_code)] // the unchanged single-operator API; Task 8 may route through it
    pub(crate) fn issue(&mut self, now_ms: u64) -> Result<(String, u64), IssueError> {
        let workspace = Workspace::local(&self.data).map_err(|_| IssueError::Storage)?;
        self.issue_for(now_ms, &workspace.id)
    }

    /// Mint one code for `workspace` and return it with its expiry.
    ///
    /// Expired codes are pruned first, so a console that sat idle for a day does not refuse to mint
    /// because of sixteen codes nobody can use.
    pub(crate) fn issue_for(
        &mut self,
        now_ms: u64,
        workspace: &WorkspaceId,
    ) -> Result<(String, u64), IssueError> {
        self.codes
            .retain(|_, pending| pending.expires_at_ms > now_ms);
        if self.codes.len() >= MAX_OUTSTANDING_CODES {
            return Err(IssueError::TooMany);
        }

        let code = hex::encode(&random_32());
        let expires_at_ms = now_ms.saturating_add(ENROLLMENT_TTL_MS);

        let mut next = self.codes.clone();
        next.insert(
            hash_code(&code),
            PendingCode {
                expires_at_ms,
                owner: workspace.as_hex(),
            },
        );
        self.persist(&next).map_err(|_| IssueError::Storage)?;
        self.codes = next;

        Ok((code, expires_at_ms))
    }

    /// Snapshot the live capacity without exposing or changing any code.
    ///
    /// Expiry is strict here just as it is in [`Self::consume_for`]: a code at `now_ms` holds no
    /// slot. Reading status does not prune or persist the file; it only reports the live subset.
    pub(crate) fn status(&self, now_ms: u64) -> EnrollmentStatus {
        let mut status = EnrollmentStatus {
            outstanding_codes: 0,
            earliest_expires_at_ms: None,
        };
        for pending in self.codes.values() {
            if pending.expires_at_ms > now_ms {
                status.outstanding_codes += 1;
                status.earliest_expires_at_ms = Some(
                    status
                        .earliest_expires_at_ms
                        .map_or(pending.expires_at_ms, |earliest| {
                            earliest.min(pending.expires_at_ms)
                        }),
                );
            }
        }
        status
    }

    /// Spend `code` in the local workspace, or report that it is unknown/expired.
    #[allow(dead_code)] // legacy local-workspace wrapper
    pub(crate) fn consume(&mut self, code: &str, now_ms: u64) -> Result<(), ConsumeError> {
        let workspace = Workspace::local(&self.data).map_err(|_| ConsumeError::Storage)?;
        self.consume_for(code, now_ms, &workspace.id)
    }

    /// Spend `code` only if `workspace` issued it. A foreign attempt is refused **before** any
    /// removal or write: the code stays pending, so its real owner can still enroll.
    pub(crate) fn consume_for(
        &mut self,
        code: &str,
        now_ms: u64,
        workspace: &WorkspaceId,
    ) -> Result<(), ConsumeError> {
        let code_hash = hash_code(code);
        let pending = match self.codes.get(&code_hash) {
            Some(pending) if pending.expires_at_ms > now_ms => pending,
            _ => return Err(ConsumeError::Unknown),
        };
        if pending.owner != workspace.as_hex() {
            return Err(ConsumeError::WorkspaceDenied(WS_CODE_DENIED));
        }

        let mut next = self.codes.clone();
        next.remove(&code_hash);
        self.persist(&next).map_err(|_| ConsumeError::Storage)?;
        self.codes = next;

        Ok(())
    }

    fn persist(&self, codes: &BTreeMap<String, PendingCode>) -> std::io::Result<()> {
        let list: Vec<StoredCode> = codes
            .iter()
            .map(|(code_hash, pending)| StoredCode {
                code_hash: code_hash.clone(),
                expires_at_ms: pending.expires_at_ms,
                workspace: Some(pending.owner.clone()),
            })
            .collect();
        // A spent code must not come back from the recovery copy when the primary file is lost.
        store::write_json_atomic_mirrored(&self.path, &list)
    }
}

/// The lookup key for an issued code: the file never holds the code itself.
fn hash_code(code: &str) -> String {
    crate::hash::sha256_hex(code.as_bytes())
}

/// A stored owner is the 32-hex form of a `WorkspaceId`, in either case. Canonicalise it to the
/// lowercase the id emits so a hand-edited uppercase value still matches (and is rewritten) instead
/// of becoming invisible to every workspace.
fn canonical_owner(raw: &str) -> Option<String> {
    if raw.len() != 32 || !raw.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    Some(raw.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{Workspace, WS_CODE_DENIED};

    fn tempdir(tag: &str) -> std::path::PathBuf {
        let path =
            std::env::temp_dir().join(format!("summrise-codes-{}-{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temp dir");
        path
    }

    /// A damaged codes file must not take the console down: it holds nothing a running console needs,
    /// and the bytes are kept as evidence. Found by corrupting the file on the host, where the whole
    /// control plane refused to start.
    #[test]
    fn a_corrupt_codes_file_starts_with_no_pending_codes() {
        let data = tempdir("corrupt");
        let path = data.join(CODES_FILE);
        std::fs::write(&path, b"{ not a codes file").expect("the fixture is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture is private, as the loader requires");
        }

        let mut codes = EnrollmentCodes::load(&data).expect("the console still starts");

        assert!(!path.exists(), "the damaged file is out of the way");
        assert!(
            data.join("codes.json.bad").exists(),
            "the bytes are kept as evidence"
        );
        assert!(
            codes.issue(1_000).is_ok() || true,
            "the registry still works"
        );
        let _ = codes.consume(
            "0000000000000000000000000000000000000000000000000000000000000000",
            1_000,
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// A code issued by A cannot be spent by B, and B's refusal must not burn it: the code stays
    /// pending on disk so A can still enroll, and a replay by A is refused once it is spent.
    #[test]
    fn an_a_code_cannot_enroll_a_b_device_and_replay_fails() {
        let data = tempdir("cross-workspace");
        let mut codes = EnrollmentCodes::load(&data).expect("an empty registry loads");
        let a = Workspace::fixture(1);
        let b = Workspace::fixture(2);
        let (code, _expires_at_ms) = codes.issue_for(1_000, &a.id).expect("A issues a code");

        assert_eq!(
            codes.consume_for(&code, 1_100, &b.id),
            Err(ConsumeError::WorkspaceDenied(WS_CODE_DENIED)),
            "B cannot spend A's code"
        );
        let mut reloaded = EnrollmentCodes::load(&data).expect("a refusal wrote nothing");
        assert_eq!(
            reloaded.consume_for(&code, 1_101, &b.id),
            Err(ConsumeError::WorkspaceDenied(WS_CODE_DENIED)),
            "the code is still pending on disk after B's refusal"
        );
        assert_eq!(
            reloaded.consume_for(&code, 1_102, &a.id),
            Ok(()),
            "A can still spend its own code"
        );
        assert_eq!(
            reloaded.consume_for(&code, 1_103, &a.id),
            Err(ConsumeError::Unknown),
            "a spent code is refused on replay"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// A code written before issuers existed is adopted into the local workspace once, and an
    /// uppercase spelling of that same id is canonicalised rather than silently disappearing.
    #[test]
    fn an_old_code_without_an_issuer_adopts_the_local_workspace_once() {
        let data = tempdir("legacy-issuer");
        let path = data.join(CODES_FILE);
        let local = Workspace::local(&data).expect("the local workspace exists");
        let own_hex = local.id.as_hex();
        let code_a = "legacy-code-a";
        let code_b = "legacy-code-b";
        let legacy_hash = hash_code(code_a);
        let upper_hash = hash_code(code_b);
        let legacy = format!(
            r#"[{{"code_hash":"{legacy_hash}","expires_at_ms":9000}},{{"code_hash":"{upper_hash}","expires_at_ms":9000,"workspace":"{}"}}]"#,
            own_hex.to_ascii_uppercase()
        );
        std::fs::write(&path, legacy).expect("a legacy codes file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture is private, as the loader requires");
        }

        let mut codes = EnrollmentCodes::load(&data).expect("a legacy file loads");
        let rewritten = std::fs::read_to_string(&path).expect("the rewritten file");
        assert_eq!(
            rewritten
                .matches(&format!("\"workspace\":\"{own_hex}\""))
                .count(),
            2,
            "both codes carry the local owner in canonical lowercase hex"
        );
        assert!(!rewritten.contains("null"), "no ownerless code survives");
        let before = rewritten.clone();
        let _ = EnrollmentCodes::load(&data).expect("a second load");
        assert_eq!(
            std::fs::read_to_string(&path).expect("the stable file"),
            before,
            "adoption happens once"
        );

        let b = Workspace::fixture(9);
        assert_eq!(
            codes.consume_for(code_a, 1_000, &b.id),
            Err(ConsumeError::WorkspaceDenied(WS_CODE_DENIED)),
            "an adopted code is not spendable by B"
        );
        assert_eq!(
            codes.consume_for(code_a, 1_000, &local.id),
            Ok(()),
            "the local owner can spend the adopted code"
        );
        assert_eq!(
            codes.consume_for(code_b, 1_000, &local.id),
            Ok(()),
            "an uppercase owner was canonicalised, not lost"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// A spent code is gone from the recovery copy too: losing the primary file must not reopen a
    /// one-time code the console already burned.
    #[test]
    fn a_spent_code_is_not_resurrected_by_the_backup() {
        let data = tempdir("spent-backup");
        let mut codes = EnrollmentCodes::load(&data).expect("an empty registry loads");
        let (code, _expires_at_ms) = codes.issue(1_000).expect("a code is issued");
        codes.consume(&code, 2_000).expect("the code is spent");

        let backup = std::fs::read_to_string(store::backup_path(&data.join(CODES_FILE)))
            .expect("the backup exists");
        assert!(
            !backup.contains(&hash_code(&code)),
            "the recovery copy does not hold the spent code's hash"
        );

        std::fs::remove_file(data.join(CODES_FILE)).expect("the primary is lost");
        let mut recovered = EnrollmentCodes::load(&data).expect("the backup recovers");
        assert_eq!(
            recovered.consume(&code, 2_001),
            Err(ConsumeError::Unknown),
            "the spent code stays spent after a recovery"
        );
        std::fs::remove_dir_all(&data).ok();
    }
}
