// Shared, std-only VERSIONINFO emitter for the Windows executables.
//
// `include!`d from each package's build.rs (a Windows build script) and from
// device/launch/tests/versioninfo.rs (the Linux-runnable pure-logic contract).
// There is deliberately no top-level `use` and no crate dependency: a build script must
// compile with std alone, and `include!` drops these names into the including crate.
//
// Version policy: the release version comes from SUMMRISE_BUILD_VERSION when it is a valid
// X.Y.Z[-(prerelease)|+(build)] semver, otherwise CARGO_PKG_VERSION. Prerelease/build
// metadata is discarded, and the fourth PE field (revision) is always 0. The runtime
// version source is therefore single: the env the release pipeline exports before build.

fn parse_version_core(input: &str) -> Option<[u16; 4]> {
    let trimmed = input.trim().trim_start_matches('v');
    let core = trimmed.split(['-', '+']).next()?;
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let mut n = [0u16; 4];
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let value: u32 = part.parse().ok()?;
        if value > u16::MAX as u32 {
            return None;
        }
        n[i] = value as u16;
    }
    Some(n)
}

fn resolve_version(raw: Option<&str>, fallback: &str) -> ([u16; 4], String) {
    let n = raw
        .and_then(parse_version_core)
        .or_else(|| parse_version_core(fallback))
        .unwrap_or([0, 0, 0, 0]);
    let full = format!("{}.{}.{}.{}", n[0], n[1], n[2], n[3]);
    (n, full)
}

fn escape_rc_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => out.push_str(&format!("\\{:03o}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn render_version_rc(n: [u16; 4], full: &str, filename: &str) -> String {
    format!(
        r#"1 VERSIONINFO
FILEVERSION {a},{b},{c},{d}
PRODUCTVERSION {a},{b},{c},{d}
FILEOS 0x40004
FILETYPE 0x1
{{
 BLOCK "StringFileInfo" {{ BLOCK "040904E4" {{
  VALUE "CompanyName", "Summrise"
  VALUE "FileVersion", {fv}
  VALUE "ProductVersion", {pv}
  VALUE "ProductName", "Summrise"
  VALUE "OriginalFilename", {of}
 }} }}
 BLOCK "VarFileInfo" {{ VALUE "Translation", 0x409, 1252 }}
}}
"#,
        a = n[0],
        b = n[1],
        c = n[2],
        d = n[3],
        fv = escape_rc_string(full),
        pv = escape_rc_string(full),
        of = escape_rc_string(filename),
    )
}

// The emitter and tool discovery are compiled only into build scripts. `cfg(test)` is false
// there and true in the integration test harness, which keeps the Linux test path a no-op.
#[cfg(not(test))]
fn find_in_path(name: &str) -> Option<std::path::PathBuf> {
    for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

#[cfg(not(test))]
fn find_sdk_rc() -> Option<std::path::PathBuf> {
    for key in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Ok(root) = std::env::var(key) {
            let bin = std::path::Path::new(&root).join("Windows Kits/10/bin");
            if let Ok(entries) = std::fs::read_dir(bin) {
                let mut versions: Vec<std::path::PathBuf> = entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_dir())
                    .collect();
                versions.sort();
                for version in versions.iter().rev() {
                    let rc = version.join("x64/rc.exe");
                    if rc.is_file() {
                        return Some(rc);
                    }
                }
            }
        }
    }
    None
}

#[cfg(not(test))]
fn resource_tool() -> (std::path::PathBuf, bool) {
    if let Ok(w) = std::env::var("WINDRES") {
        let path = std::path::PathBuf::from(&w);
        assert!(path.is_file(), "WINDRES={:?} does not exist", path);
        return (path, false);
    }
    for name in ["windres", "x86_64-w64-mingw32-windres", "rc.exe", "rc"] {
        if let Some(path) = find_in_path(name) {
            return (path, name.starts_with("rc"));
        }
    }
    if let Some(path) = find_sdk_rc() {
        return (path, true);
    }
    panic!(
        "no resource compiler found: set WINDRES to a windres/rc.exe path, or install mingw-w64-binutils / Windows SDK rc.exe (FileVersion/ProductVersion come from SUMMRISE_BUILD_VERSION, default CARGO_PKG_VERSION)"
    );
}

#[cfg(not(test))]
pub fn emit_versioninfo() {
    // A non-Windows build must stay a no-op: no rc, no tool lookup, no link argument.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    for key in ["SUMMRISE_BUILD_VERSION", "WINDRES"] {
        println!("cargo:rerun-if-env-changed={}", key);
    }
    println!("cargo:rerun-if-changed=../build/versioninfo.rs");

    let raw = std::env::var("SUMMRISE_BUILD_VERSION").ok();
    let fallback = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let (n, full) = resolve_version(raw.as_deref(), &fallback);
    assert!(
        n != [0, 0, 0, 0],
        "no usable release version: set SUMMRISE_BUILD_VERSION to X.Y.Z (or check CARGO_PKG_VERSION)"
    );

    let pkg = std::env::var("CARGO_PKG_NAME").unwrap_or_default();
    let filename =
        std::env::var("SUMMRISE_VERSIONINFO_FILENAME").unwrap_or_else(|_| format!("{}.exe", pkg));
    let src = render_version_rc(n, &full, &filename);

    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo always sets OUT_DIR"));
    let rc = out.join("versioninfo.rc");
    std::fs::write(&rc, src).expect("write versioninfo.rc");

    let (tool, is_rc) = resource_tool();
    let obj = out.join(if is_rc {
        "versioninfo.res"
    } else {
        "versioninfo.o"
    });
    let status = if is_rc {
        std::process::Command::new(&tool)
            .arg("/nologo")
            .arg(format!("/fo{}", obj.display()))
            .arg(&rc)
            .status()
    } else {
        std::process::Command::new(&tool)
            .args(["-O", "coff", "-o"])
            .arg(&obj)
            .arg(&rc)
            .status()
    };
    match status {
        Ok(s) if s.success()
            && obj.is_file()
            && std::fs::metadata(&obj)
                .map(|m| m.len() > 0)
                .unwrap_or(false) => {}
        other => panic!("resource compiler {:?} failed: {:?}", tool, other),
    }
    println!("cargo:rustc-link-arg={}", obj.display());
}
