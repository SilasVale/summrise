//! Byte-exact port of `scripts/stage-console-linux.py`: the two steps of the
//! Linux console staging that bash is the wrong tool for.
//!
//! `lockstep` is the G1 half of the Linux staging: it proves that the page
//! files a console will serve are the very bytes embedded in the binary being
//! staged, and writes the manifest that names both plus a deterministic
//! gzipped-tar bundle of the page files. `render` fills a template and
//! refuses to publish one with a token left in it.
//!
//! Compatibility contract with the Python original:
//! - designed refusals reproduce the Python `fail()` messages verbatim and
//!   exit 2 in the bin (`stage-console-linux: <msg>` on stderr);
//! - the manifest JSON is byte-identical (`json.dumps(..., indent=2,
//!   sort_keys=True)` with `ensure_ascii` escaping, plus a trailing `\n`);
//! - the bundle's tar payload is byte-identical to Python `tarfile` output
//!   (ustar headers, mtime/uid/gid 0, mode 0644, 10240-byte record padding)
//!   and the gzip framing matches (`mtime=0`, `XFL=2`, `OS=255`, CRC32/ISIZE
//!   trailer). One pinned deviation: the *deflate stream* is produced by the
//!   pure-Rust `zlib-rs` backend instead of the host C zlib Python used, so
//!   for larger inputs the `.tar.gz` bytes (and therefore its sha256) may
//!   differ from a Python run while the decompressed tar is identical and
//!   the stream stays deterministic on every host. The corpus pins only the
//!   gzip header/trailer and the decompressed tar; that small inputs happen to
//!   agree byte-for-byte is an observation, not a golden.
//! - Python paths that crash with a traceback (unreadable inputs, unwritable
//!   outputs, non-UTF-8 template) exit 1 here as well, with the exception's
//!   last line (`[Errno N] ...`) instead of the full traceback; that text is
//!   inherently implementation-shaped and is not byte-compared.
//! - `Path.read_text()` newline translation (`\r\n`/`\r` -> `\n`) is
//!   reproduced for `render` templates, as are `pathlib` string
//!   normalization and `repr()` quoting in messages.

mod bundle;
mod lockstep;
mod py_helpers;
mod render;
mod types;

pub use bundle::{gzip_bytes, manifest_json, tar_bytes};
pub use lockstep::{lockstep, version_is_digits_and_dots};
pub use py_helpers::{py_normalize_path, py_path_display, py_path_name, python_repr};
pub use render::{leftover_tokens, normalize_newlines, render};
pub use types::{LockstepRequest, RenderRequest, StageConsoleError, PAGE_FILES, PLATFORM, SCHEMA};
