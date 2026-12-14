//! The console page bundle: page bytes, the manifest JSON, the ustar tar and its gzip.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::sign::sha256_hex;

use super::types::{read_file, refusal};
use super::{py_path_display, StageConsoleError};

/// The page files to stage (Python `page_bytes`).
pub(crate) fn page_bytes(
    page_dir: &Path,
    icon: Option<&Path>,
) -> Result<BTreeMap<String, Vec<u8>>, StageConsoleError> {
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let index = page_dir.join("index.html");
    if !index.is_file() {
        return Err(refusal(format!(
            "the page directory has no index.html: {}",
            py_path_display(page_dir)
        )));
    }
    files.insert("index.html".to_string(), read_file(&index)?);
    let page_icon = page_dir.join("icon.png");
    if page_icon.is_file() {
        files.insert("icon.png".to_string(), read_file(&page_icon)?);
    } else if let Some(icon) = icon.filter(|p| p.is_file()) {
        files.insert("icon.png".to_string(), read_file(icon)?);
    } else {
        return Err(refusal(format!(
            "no icon.png in {} and no --icon file",
            py_path_display(page_dir)
        )));
    }
    Ok(files)
}

/// Python `json.dumps(value, indent=2)` string escaping (`ensure_ascii=True`).
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            _ if (ch as u32) < 0x20 || ch == '\u{7f}' => {
                out.push_str(&format!("\\u{:04x}", ch as u32))
            }
            _ if (ch as u32) < 0x80 => out.push(ch),
            _ if (ch as u32) < 0x10000 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            _ => {
                let v = ch as u32 - 0x10000;
                out.push_str(&format!(
                    "\\u{:04x}\\u{:04x}",
                    0xd800 + (v >> 10),
                    0xdc00 + (v & 0x3ff)
                ));
            }
        }
    }
    out.push('"');
    out
}

/// The manifest exactly as `json.dumps(manifest, indent=2, sort_keys=True)`
/// plus the trailing newline `write_text` adds via the `+ '\n'` in Python.
pub fn manifest_json(
    exe_name: &str,
    exe: &[u8],
    version: &str,
    files: &BTreeMap<String, Vec<u8>>,
) -> String {
    let mut out = String::new();
    out.push_str("{\n");
    out.push_str("  \"exe\": {\n");
    out.push_str(&format!("    \"bytes\": {},\n", exe.len()));
    out.push_str(&format!("    \"name\": {},\n", json_string(exe_name)));
    out.push_str(&format!(
        "    \"sha256\": {}\n",
        json_string(&sha256_hex(exe))
    ));
    out.push_str("  },\n");
    out.push_str("  \"page\": {\n");
    let mut page_lines: Vec<String> = Vec::new();
    for (name, data) in files {
        page_lines.push(format!(
            "    {}: {{\n      \"bytes\": {},\n      \"sha256\": {}\n    }}",
            json_string(name),
            data.len(),
            json_string(&sha256_hex(data))
        ));
    }
    out.push_str(&page_lines.join(",\n"));
    out.push_str("\n  },\n");
    out.push_str("  \"platform\": \"linux\",\n");
    out.push_str("  \"schema\": 1,\n");
    out.push_str(&format!("  \"version\": {}\n", json_string(version)));
    out.push_str("}\n");
    out
}

/// One ustar header as Python `tarfile` (PAX_FORMAT, plain values) writes it.
fn tar_header(name: &str, size: usize) -> [u8; 512] {
    let mut header = [0u8; 512];
    let put = |dst: &mut [u8], offset: usize, bytes: &[u8]| {
        dst[offset..offset + bytes.len()].copy_from_slice(bytes);
    };
    put(&mut header, 0, name.as_bytes());
    put(&mut header, 100, b"0000644\0");
    put(&mut header, 108, b"0000000\0");
    put(&mut header, 116, b"0000000\0");
    put(&mut header, 124, format!("{size:011o}\0").as_bytes());
    put(&mut header, 136, b"00000000000\0");
    // Checksum field counts as spaces while summing (offsets 148..156).
    for b in &mut header[148..156] {
        *b = b' ';
    }
    header[156] = b'0';
    put(&mut header, 257, b"ustar\0");
    put(&mut header, 263, b"00");
    // uname/gname stay empty; devmajor/devminor stay all-NUL, as tarfile
    // writes them for a regular file with empty user/group names.
    let sum: u32 = header.iter().map(|&b| u32::from(b)).sum();
    put(&mut header, 148, format!("{sum:06o}\0 ").as_bytes());
    header
}

/// The deterministic tar: entries sorted by name, two zero blocks at the
/// end, padded to a whole 10240-byte record.
pub fn tar_bytes(files: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    let mut tar: Vec<u8> = Vec::new();
    for (name, data) in files {
        tar.extend_from_slice(&tar_header(name, data.len()));
        tar.extend_from_slice(data);
        let pad = (512 - data.len() % 512) % 512;
        tar.resize(tar.len() + pad, 0);
    }
    tar.resize(tar.len() + 1024, 0);
    let pad = (10240 - tar.len() % 10240) % 10240;
    tar.resize(tar.len() + pad, 0);
    tar
}

fn crc32(data: &[u8]) -> u32 {
    // IEEE CRC-32, reflected, table built on the fly per call site is wasteful
    // for large inputs; page bundles are small, but keep the const table.
    const TABLE: [u32; 256] = {
        let mut table = [0u32; 256];
        let mut i = 0;
        while i < 256 {
            let mut crc = i as u32;
            let mut bit = 0;
            while bit < 8 {
                crc = if crc & 1 != 0 {
                    0xedb8_8320 ^ (crc >> 1)
                } else {
                    crc >> 1
                };
                bit += 1;
            }
            table[i] = crc;
            i += 1;
        }
        table
    };
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc = TABLE[((crc ^ u32::from(b)) & 0xff) as usize] ^ (crc >> 8);
    }
    crc ^ 0xffff_ffff
}

/// gzip framing exactly as Python `GzipFile(filename='', mtime=0)` at level
/// 9 writes it, around a `zlib-rs` raw deflate stream (see module docs).
pub fn gzip_bytes(tar: &[u8]) -> Result<Vec<u8>, StageConsoleError> {
    let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::new(9));
    encoder
        .write_all(tar)
        .map_err(|source| StageConsoleError::WriteFailed {
            path: PathBuf::new(),
            source,
        })?;
    let deflate = encoder
        .finish()
        .map_err(|source| StageConsoleError::WriteFailed {
            path: PathBuf::new(),
            source,
        })?;
    let mut out: Vec<u8> = Vec::with_capacity(deflate.len() + 18);
    out.extend_from_slice(&[0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 2, 0xff]);
    out.extend_from_slice(&deflate);
    out.extend_from_slice(&crc32(tar).to_le_bytes());
    out.extend_from_slice(&((tar.len() as u32).to_le_bytes()));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_known_vector() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn manifest_escapes_non_ascii_like_ensure_ascii() {
        let files = BTreeMap::from([("index.html".to_string(), b"x".to_vec())]);
        let json = manifest_json("consolé.exe", b"exe", "1.2", &files);
        assert!(json.contains("consol\\u00e9.exe"), "{json}");
        assert!(json.ends_with("}\n"), "{json}");
    }

    #[test]
    fn tar_is_10240_padded_with_ustar_headers() {
        let files = BTreeMap::from([
            ("icon.png".to_string(), b"ICONBYTES".to_vec()),
            ("index.html".to_string(), b"<html>hi</html>\n".to_vec()),
        ]);
        let tar = tar_bytes(&files);
        assert_eq!(tar.len() % 10240, 0);
        assert_eq!(&tar[0..8], b"icon.png");
        assert_eq!(&tar[100..108], b"0000644\0");
        assert_eq!(&tar[257..265], b"ustar\x0000");
        // Checksum verifies: field as spaces sums to the stored octal.
        let stored =
            u32::from_str_radix(std::str::from_utf8(&tar[148..154]).unwrap().trim(), 8).unwrap();
        let recomputed: u32 = tar[0..512]
            .iter()
            .enumerate()
            .map(|(i, &b)| u32::from(if (148..156).contains(&i) { b' ' } else { b }))
            .sum();
        assert_eq!(stored, recomputed);
    }

    #[test]
    fn json_string_escapes_like_python() {
        assert_eq!(json_string("kéy\"\\"), "\"k\\u00e9y\\\"\\\\\"");
        assert_eq!(json_string("a\nb\t"), "\"a\\nb\\t\"");
        assert_eq!(json_string("\u{1f600}"), "\"\\ud83d\\ude00\"");
    }

    #[test]
    fn json_string_escapes_del_and_other_controls() {
        // DEL has no short escape in json.dumps(ensure_ascii=True), but it is a
        // control character: it must leave as \u007f, never as a raw 0x7f byte.
        assert_eq!(json_string("\u{7f}"), "\"\\u007f\"");
        assert_eq!(json_string("a\u{0}b\u{1f}c"), "\"a\\u0000b\\u001fc\"");
        assert_eq!(json_string("\u{80}"), "\"\\u0080\"");
        // The reachable manifest surface: a DEL in the exe name.
        let files = BTreeMap::from([("index.html".to_string(), b"x".to_vec())]);
        let json = manifest_json("con\u{7f}sole.exe", b"exe", "1.2", &files);
        assert!(json.contains("con\\u007fsole.exe"), "{json}");
        assert!(!json.contains('\u{7f}'), "raw DEL left in manifest: {json}");
    }
}
