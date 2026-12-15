//! `payload-contract`: the wasm payload types are declared once, in Rust.
//!
//! `device/console-logic/src/payload.rs` is a deliberately small DSL of payload declarations
//! (`///` docs, `#[derive(Serialize)]`, `pub struct` fields, unit `pub enum`s, the serde
//! attributes the contract understands). This subcommand parses that file and emits
//! `device/console-page/web/src/contract/payload.gen.ts`: one TypeScript interface (or literal
//! union) per type, a runtime shape table, and a decoder per type. `--check` regenerates in
//! memory and fails when the committed artifact differs, the same freshness idea as
//! `console-logic`.
//!
//! The DSL is a whitelist, not a Rust parser: every construct this file does not name is a hard
//! error with its line number, never a silently skipped declaration. That is what keeps the
//! contract from drifting into "the generator did not understand this field, so TS does not have
//! it".

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;

const REL_INPUT: &str = "device/console-logic/src/payload.rs";
const REL_OUTPUT: &str = "device/console-page/web/src/contract/payload.gen.ts";

const FIX_CMD: &str =
    "cargo run --manifest-path device/Cargo.toml -p summrise-xtask -- payload-contract";

const USAGE: &str =
    "usage: summrise-xtask payload-contract [--check]\n\
     \x20 generate device/console-page/web/src/contract/payload.gen.ts from device/console-logic/src/payload.rs\n\
     \x20 --check  regenerate in memory and exit 1 when the committed artifact differs\n";

pub fn run(root: &Path, args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let code = run_inner(root, args, stdout, stderr);
    let _ = stdout.flush();
    let _ = stderr.flush();
    code
}

fn run_inner(root: &Path, args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let mut check = false;
    for arg in args {
        match arg.as_str() {
            "--check" => check = true,
            "-h" | "--help" => {
                let _ = stdout.write_all(USAGE.as_bytes());
                return 0;
            }
            other => {
                let _ = writeln!(stderr, "payload contract: unknown argument '{other}'");
                let _ = stderr.write_all(USAGE.as_bytes());
                return 2;
            }
        }
    }

    let source = match std::fs::read_to_string(root.join(REL_INPUT)) {
        Ok(source) => source,
        Err(error) => {
            let _ = writeln!(stderr, "payload contract: cannot read {REL_INPUT}: {error}");
            return 1;
        }
    };
    let generated = match generate(&source) {
        Ok(generated) => generated,
        Err(error) => {
            let _ = writeln!(stderr, "payload contract: {REL_INPUT}: {error}");
            return 1;
        }
    };
    let lines = generated.text.lines().count();

    if check {
        let committed = match std::fs::read_to_string(root.join(REL_OUTPUT)) {
            Ok(committed) => committed,
            Err(error) => {
                let _ = writeln!(
                    stderr,
                    "payload contract: cannot read {REL_OUTPUT}: {error}"
                );
                let _ = writeln!(stderr, "  fix: {FIX_CMD}");
                return 1;
            }
        };
        if committed != generated.text {
            let _ = writeln!(
                stderr,
                "payload contract: {REL_OUTPUT} is stale ({} types; first difference below)",
                generated.types
            );
            report_first_difference(&committed, &generated.text, stderr);
            let _ = writeln!(stderr, "  fix: {FIX_CMD}");
            return 1;
        }
        let _ = writeln!(
            stdout,
            "payload contract: ok ({} types, {lines} lines)",
            generated.types
        );
        return 0;
    }

    let output = root.join(REL_OUTPUT);
    if let Some(parent) = output.parent() {
        if let Err(error) = std::fs::create_dir_all(parent) {
            let _ = writeln!(
                stderr,
                "payload contract: cannot create {}: {error}",
                parent.display()
            );
            return 1;
        }
    }
    if let Err(error) = std::fs::write(&output, &generated.text) {
        let _ = writeln!(
            stderr,
            "payload contract: cannot write {REL_OUTPUT}: {error}"
        );
        return 1;
    }
    let _ = writeln!(
        stdout,
        "payload contract: wrote {REL_OUTPUT} ({} types, {lines} lines)",
        generated.types
    );
    0
}

fn report_first_difference(committed: &str, generated: &str, stderr: &mut dyn Write) {
    let committed_lines: Vec<&str> = committed.lines().collect();
    let generated_lines: Vec<&str> = generated.lines().collect();
    let mut index = 0;
    while index < committed_lines.len()
        && index < generated_lines.len()
        && committed_lines[index] == generated_lines[index]
    {
        index += 1;
    }
    let line = index + 1;
    let committed_line = committed_lines
        .get(index)
        .copied()
        .unwrap_or("<end of file>");
    let generated_line = generated_lines
        .get(index)
        .copied()
        .unwrap_or("<end of file>");
    let _ = writeln!(stderr, "  at line {line}:");
    let _ = writeln!(stderr, "    committed: {committed_line}");
    let _ = writeln!(stderr, "    generated: {generated_line}");
}

/// One generated artifact: the text, and how many contract types it carries.
#[derive(Debug)]
struct Generated {
    text: String,
    types: usize,
}

/// The parsed contract: every payload declaration, in the order the source declares them.
#[derive(Debug, Default, PartialEq)]
struct Contract {
    types: Vec<PayloadType>,
}

#[derive(Debug, PartialEq)]
struct PayloadType {
    name: String,
    docs: Vec<String>,
    kind: TypeKind,
}

#[derive(Debug, PartialEq)]
enum TypeKind {
    Struct {
        fields: Vec<Field>,
        rename_all: Option<RenameAll>,
    },
    Enum {
        variants: Vec<Variant>,
        rename_all: Option<RenameAll>,
    },
}

#[derive(Debug, PartialEq)]
struct Field {
    name: String,
    docs: Vec<String>,
    ty: FieldType,
    rename: Option<String>,
    skip_if_none: bool,
}

#[derive(Debug, PartialEq)]
struct Variant {
    name: String,
    rename: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RenameAll {
    SnakeCase,
    CamelCase,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum FieldType {
    String,
    Bool,
    /// `f64`/`f32`/`u8`/`u16`/`u32`: a JS number.
    Number,
    /// `serde_json::Number`: a JS number whose integer/float spelling is the wire's.
    JsonNumber,
    Unknown,
    Option(Box<FieldType>),
    Vec(Box<FieldType>),
    Map(Box<FieldType>),
    Named(String),
}

fn generate(source: &str) -> Result<Generated, String> {
    let contract = parse_contract(source)?;
    emit(&contract)
}

// ── parsing ───────────────────────────────────────────────────────────────────────────────

fn line_error(index: usize, message: impl std::fmt::Display) -> String {
    format!("line {}: {message}", index + 1)
}

fn parse_contract(source: &str) -> Result<Contract, String> {
    let lines: Vec<&str> = source.lines().collect();
    let mut types: Vec<PayloadType> = Vec::new();
    let mut docs: Vec<String> = Vec::new();
    let mut attrs: Vec<String> = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index].trim();
        if line.is_empty() {
            index += 1;
        } else if let Some(doc) = line.strip_prefix("///") {
            docs.push(doc.strip_prefix(' ').unwrap_or(doc).to_string());
            index += 1;
        } else if line.starts_with("//") || line.starts_with("use ") {
            if !docs.is_empty() || !attrs.is_empty() {
                return Err(line_error(
                    index,
                    "docs or attributes sit above a line that is not a declaration",
                ));
            }
            // Module docs and imports carry no contract information.
            index += 1;
        } else if line.starts_with("#[") {
            if !line.ends_with(']') {
                return Err(line_error(index, "an attribute must be on one line"));
            }
            // The contract is the declarations above the test module; Rust tests pin the
            // wire shapes and are not part of the generated artifact.
            if line == "#[cfg(test)]" {
                break;
            }
            attrs.push(line.to_string());
            index += 1;
        } else if line.starts_with("pub struct ") {
            let (ty, next) = parse_struct(&lines, index, &docs, &attrs)?;
            if types.iter().any(|known| known.name == ty.name) {
                return Err(line_error(
                    index,
                    format!("duplicate declaration `{}`", ty.name),
                ));
            }
            types.push(ty);
            docs.clear();
            attrs.clear();
            index = next;
        } else if line.starts_with("pub enum ") {
            let (ty, next) = parse_enum(&lines, index, &docs, &attrs)?;
            if types.iter().any(|known| known.name == ty.name) {
                return Err(line_error(
                    index,
                    format!("duplicate declaration `{}`", ty.name),
                ));
            }
            types.push(ty);
            docs.clear();
            attrs.clear();
            index = next;
        } else {
            return Err(line_error(
                index,
                "unexpected line (the payload DSL knows only docs, attributes, `use`, `pub struct` and `pub enum`)",
            ));
        }
    }
    if !docs.is_empty() || !attrs.is_empty() {
        return Err("trailing docs or attributes with no declaration".to_string());
    }

    let names: BTreeSet<&str> = types.iter().map(|ty| ty.name.as_str()).collect();
    for ty in &types {
        match &ty.kind {
            TypeKind::Struct { fields, .. } => {
                for field in fields {
                    check_named(&field.ty, &names)?;
                }
            }
            TypeKind::Enum { .. } => {}
        }
    }
    Ok(Contract { types })
}

fn check_named(ty: &FieldType, names: &BTreeSet<&str>) -> Result<(), String> {
    match ty {
        FieldType::Named(name) => {
            if names.contains(name.as_str()) {
                Ok(())
            } else {
                Err(format!("unknown type `{name}` (declare it in {REL_INPUT})"))
            }
        }
        FieldType::Option(inner) | FieldType::Vec(inner) | FieldType::Map(inner) => {
            check_named(inner, names)
        }
        _ => Ok(()),
    }
}

#[derive(Default)]
struct Attrs {
    serialize: bool,
    deserialize: bool,
    serde: Vec<SerdeAttr>,
}

#[derive(Debug, PartialEq)]
enum SerdeAttr {
    RenameAll(RenameAll),
    Rename(String),
    SkipIfNone,
    Default,
}

fn parse_attrs(attrs: &[String], index: usize) -> Result<Attrs, String> {
    let mut parsed = Attrs::default();
    for attr in attrs {
        let inner = attr
            .strip_prefix("#[")
            .and_then(|rest| rest.strip_suffix(']'))
            .ok_or_else(|| line_error(index, format!("malformed attribute `{attr}`")))?;
        if let Some(derives) = inner
            .strip_prefix("derive(")
            .and_then(|rest| rest.strip_suffix(')'))
        {
            for derive in derives.split(',') {
                match derive.trim() {
                    "Serialize" => parsed.serialize = true,
                    "Deserialize" => parsed.deserialize = true,
                    other => {
                        return Err(line_error(
                            index,
                            format!("unsupported derive `{other}` (only Serialize is supported)"),
                        ))
                    }
                }
            }
        } else if let Some(serde) = inner
            .strip_prefix("serde(")
            .and_then(|rest| rest.strip_suffix(')'))
        {
            for item in serde.split(',') {
                let item = item.trim();
                let (key, value) = match item.split_once('=') {
                    Some((key, value)) => (key.trim(), Some(value.trim())),
                    None => (item, None),
                };
                match (key, value) {
                    ("rename_all", Some(value)) => parsed
                        .serde
                        .push(SerdeAttr::RenameAll(parse_rename_all(value)?)),
                    ("rename", Some(value)) => parsed
                        .serde
                        .push(SerdeAttr::Rename(unquote(value).to_string())),
                    ("skip_serializing_if", Some(value)) => {
                        if unquote(value) != "Option::is_none" {
                            return Err(line_error(
                                index,
                                format!(
                                    "unsupported serde attribute `skip_serializing_if = {value}`"
                                ),
                            ));
                        }
                        parsed.serde.push(SerdeAttr::SkipIfNone);
                    }
                    ("default", None) => parsed.serde.push(SerdeAttr::Default),
                    _ => {
                        return Err(line_error(
                            index,
                            format!("unsupported serde attribute `{item}`"),
                        ))
                    }
                }
            }
        } else {
            return Err(line_error(index, format!("unsupported attribute `{attr}`")));
        }
    }
    Ok(parsed)
}

fn unquote(text: &str) -> &str {
    text.strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(text)
}

fn parse_rename_all(value: &str) -> Result<RenameAll, String> {
    match unquote(value) {
        "snake_case" => Ok(RenameAll::SnakeCase),
        "camelCase" => Ok(RenameAll::CamelCase),
        other => Err(format!(
            "unsupported serde rename_all value `{other}` (snake_case or camelCase)"
        )),
    }
}

fn parse_struct(
    lines: &[&str],
    start: usize,
    docs: &[String],
    attrs: &[String],
) -> Result<(PayloadType, usize), String> {
    let header = lines[start].trim();
    let Some(name) = header
        .strip_prefix("pub struct ")
        .and_then(|rest| rest.strip_suffix(" {"))
    else {
        return Err(line_error(start, "expected `pub struct Name {`"));
    };
    if !is_ident(name) {
        return Err(line_error(start, format!("`{name}` is not a type name")));
    }
    let parsed = parse_attrs(attrs, start)?;
    require_serialize(&parsed, start)?;
    let mut rename_all = None;
    for attr in &parsed.serde {
        match attr {
            SerdeAttr::RenameAll(value) => rename_all = Some(*value),
            other => {
                return Err(line_error(
                    start,
                    format!("serde attribute `{other:?}` is not allowed on a struct declaration"),
                ))
            }
        }
    }

    let mut fields: Vec<Field> = Vec::new();
    let mut field_docs: Vec<String> = Vec::new();
    let mut field_attrs: Vec<String> = Vec::new();
    let mut index = start + 1;
    while index < lines.len() {
        let line = lines[index].trim();
        if line.is_empty() {
            index += 1;
        } else if let Some(doc) = line.strip_prefix("///") {
            field_docs.push(doc.strip_prefix(' ').unwrap_or(doc).to_string());
            index += 1;
        } else if line.starts_with("#[") {
            if !line.ends_with(']') {
                return Err(line_error(index, "an attribute must be on one line"));
            }
            field_attrs.push(line.to_string());
            index += 1;
        } else if line == "}" {
            if !field_docs.is_empty() || !field_attrs.is_empty() {
                return Err(line_error(
                    index,
                    "trailing docs or attributes on a field that does not exist",
                ));
            }
            return Ok((
                PayloadType {
                    name: name.to_string(),
                    docs: docs.to_vec(),
                    kind: TypeKind::Struct { fields, rename_all },
                },
                index + 1,
            ));
        } else if line.starts_with("pub ") {
            let parsed = parse_attrs(&field_attrs, index)?;
            let field = parse_field(line, index, &field_docs, &parsed)?;
            if fields.iter().any(|known| known.name == field.name) {
                return Err(line_error(
                    index,
                    format!("duplicate field `{}`", field.name),
                ));
            }
            fields.push(field);
            field_docs.clear();
            field_attrs.clear();
            index += 1;
        } else {
            return Err(line_error(
                index,
                "expected a field (`pub name: Type,`) or `}`",
            ));
        }
    }
    Err(line_error(start, format!("unclosed struct `{name}`")))
}

fn parse_field(line: &str, index: usize, docs: &[String], attrs: &Attrs) -> Result<Field, String> {
    let Some(rest) = line.strip_prefix("pub ") else {
        return Err(line_error(index, "expected `pub name: Type,`"));
    };
    let Some((name, ty)) = rest.split_once(':') else {
        return Err(line_error(index, "expected `pub name: Type,`"));
    };
    let name = name.trim();
    if !is_ident(name) {
        return Err(line_error(index, format!("`{name}` is not a field name")));
    }
    let Some(ty) = ty.trim().strip_suffix(',') else {
        return Err(line_error(index, "a field must end with `,`"));
    };
    let ty = parse_type(ty.trim()).map_err(|error| line_error(index, error))?;

    let mut rename = None;
    let mut skip_if_none = false;
    for attr in &attrs.serde {
        match attr {
            SerdeAttr::Rename(value) => rename = Some(value.clone()),
            SerdeAttr::SkipIfNone => skip_if_none = true,
            // `default` only changes deserialization, and the contract is Serialize-only today.
            SerdeAttr::Default => {}
            SerdeAttr::RenameAll(_) => {
                return Err(line_error(
                    index,
                    "rename_all belongs on the declaration, not a field",
                ))
            }
        }
    }
    if skip_if_none && !matches!(ty, FieldType::Option(_)) {
        return Err(line_error(
            index,
            "skip_serializing_if = \"Option::is_none\" needs an Option field",
        ));
    }
    Ok(Field {
        name: name.to_string(),
        docs: docs.to_vec(),
        ty,
        rename,
        skip_if_none,
    })
}

fn parse_enum(
    lines: &[&str],
    start: usize,
    docs: &[String],
    attrs: &[String],
) -> Result<(PayloadType, usize), String> {
    let header = lines[start].trim();
    let Some(name) = header
        .strip_prefix("pub enum ")
        .and_then(|rest| rest.strip_suffix(" {"))
    else {
        return Err(line_error(start, "expected `pub enum Name {`"));
    };
    if !is_ident(name) {
        return Err(line_error(start, format!("`{name}` is not a type name")));
    }
    let parsed = parse_attrs(attrs, start)?;
    require_serialize(&parsed, start)?;
    let mut rename_all = None;
    for attr in &parsed.serde {
        match attr {
            SerdeAttr::RenameAll(value) => rename_all = Some(*value),
            other => {
                return Err(line_error(
                    start,
                    format!("serde attribute `{other:?}` is not allowed on an enum declaration"),
                ))
            }
        }
    }

    let mut variants: Vec<Variant> = Vec::new();
    let mut variant_docs: Vec<String> = Vec::new();
    let mut variant_attrs: Vec<String> = Vec::new();
    let mut index = start + 1;
    while index < lines.len() {
        let line = lines[index].trim();
        if line.is_empty() {
            index += 1;
        } else if let Some(doc) = line.strip_prefix("///") {
            variant_docs.push(doc.strip_prefix(' ').unwrap_or(doc).to_string());
            index += 1;
        } else if line.starts_with("#[") {
            if !line.ends_with(']') {
                return Err(line_error(index, "an attribute must be on one line"));
            }
            variant_attrs.push(line.to_string());
            index += 1;
        } else if line == "}" {
            if !variant_docs.is_empty() || !variant_attrs.is_empty() {
                return Err(line_error(
                    index,
                    "trailing docs or attributes on a variant that does not exist",
                ));
            }
            if variants.is_empty() {
                return Err(line_error(start, "an enum needs at least one variant"));
            }
            return Ok((
                PayloadType {
                    name: name.to_string(),
                    docs: docs.to_vec(),
                    kind: TypeKind::Enum {
                        variants,
                        rename_all,
                    },
                },
                index + 1,
            ));
        } else {
            let parsed = parse_attrs(&variant_attrs, index)?;
            let mut rename = None;
            for attr in &parsed.serde {
                match attr {
                    SerdeAttr::Rename(value) => rename = Some(value.clone()),
                    other => {
                        return Err(line_error(
                            index,
                            format!("serde attribute `{other:?}` is not allowed on a variant"),
                        ))
                    }
                }
            }
            let Some(variant) = line.strip_suffix(',') else {
                return Err(line_error(index, "a variant must end with `,`"));
            };
            let variant = variant.trim();
            if variant.contains('(') || variant.contains('{') {
                return Err(line_error(
                    index,
                    "unit variants only (the contract cannot express a payload variant yet)",
                ));
            }
            if !is_ident(variant) {
                return Err(line_error(
                    index,
                    format!("`{variant}` is not a variant name"),
                ));
            }
            if variants.iter().any(|known| known.name == variant) {
                return Err(line_error(index, format!("duplicate variant `{variant}`")));
            }
            variants.push(Variant {
                name: variant.to_string(),
                rename,
            });
            variant_docs.clear();
            variant_attrs.clear();
            index += 1;
        }
    }
    Err(line_error(start, format!("unclosed enum `{name}`")))
}

fn require_serialize(attrs: &Attrs, index: usize) -> Result<(), String> {
    if attrs.deserialize {
        return Err(line_error(
            index,
            "only `#[derive(Serialize)]` is supported for now (Deserialize payloads come in a later batch)",
        ));
    }
    if !attrs.serialize {
        return Err(line_error(
            index,
            "missing `#[derive(Serialize)]` (every payload declaration states its direction)",
        ));
    }
    Ok(())
}

fn is_ident(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn parse_type(text: &str) -> Result<FieldType, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("empty type".to_string());
    }
    if let Some(inner) = generic_arg(text, "Option") {
        return Ok(FieldType::Option(Box::new(parse_type(inner)?)));
    }
    if let Some(inner) = generic_arg(text, "Vec") {
        return Ok(FieldType::Vec(Box::new(parse_type(inner)?)));
    }
    if let Some(inner) = generic_arg(text, "BTreeMap") {
        let (key, value) = split_top_level(inner, ',')
            .ok_or_else(|| "BTreeMap needs a key and a value type".to_string())?;
        if key.trim() != "String" {
            return Err(format!(
                "unsupported BTreeMap key `{}` (only String: JS object keys are strings)",
                key.trim()
            ));
        }
        return Ok(FieldType::Map(Box::new(parse_type(value)?)));
    }
    match text {
        "String" => Ok(FieldType::String),
        "bool" => Ok(FieldType::Bool),
        "f64" | "f32" | "u8" | "u16" | "u32" => Ok(FieldType::Number),
        "serde_json::Number" => Ok(FieldType::JsonNumber),
        "serde_json::Value" => Ok(FieldType::Unknown),
        "u64" | "i64" | "u128" | "i128" | "usize" | "isize" => Err(format!(
            "unsupported type `{text}` (a JS number is exact only to 2^53; use f64, u32 or serde_json::Number)"
        )),
        _ if is_ident(text) => Ok(FieldType::Named(text.to_string())),
        _ => Err(format!("unsupported type `{text}`")),
    }
}

fn generic_arg<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.strip_prefix(name)?
        .strip_prefix('<')?
        .strip_suffix('>')
}

/// Split at the first `separator` that is not inside `<...>`.
fn split_top_level(text: &str, separator: char) -> Option<(&str, &str)> {
    let mut depth = 0usize;
    for (index, c) in text.char_indices() {
        match c {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            c if c == separator && depth == 0 => {
                return Some((&text[..index], &text[index + 1..]));
            }
            _ => {}
        }
    }
    None
}

// ── emitting ─────────────────────────────────────────────────────────────────────────────

fn emit(contract: &Contract) -> Result<Generated, String> {
    if contract.types.is_empty() {
        return Err("no payload declarations".to_string());
    }
    let order = declaration_order(contract)?;
    let has_enum = contract
        .types
        .iter()
        .any(|ty| matches!(ty.kind, TypeKind::Enum { .. }));
    let mut text = String::new();
    text.push_str("// GENERATED FILE - DO NOT EDIT.\n");
    text.push_str("// Source: device/console-logic/src/payload.rs\n");
    text.push_str("// Regenerate: cargo run --manifest-path device/Cargo.toml -p summrise-xtask -- payload-contract\n");
    text.push_str("// Check:      cargo run --manifest-path device/Cargo.toml -p summrise-xtask -- payload-contract --check\n");
    text.push('\n');
    if has_enum {
        text.push_str("import { check, decode, type ShapeOf } from \"./decode\";\n");
    } else {
        text.push_str("import { decode, type ShapeOf } from \"./decode\";\n");
    }
    for index in order {
        text.push('\n');
        emit_type(&contract.types[index], &mut text);
    }
    Ok(Generated {
        text,
        types: contract.types.len(),
    })
}

fn emit_type(ty: &PayloadType, text: &mut String) {
    emit_docs(&ty.docs, "", text);
    match &ty.kind {
        TypeKind::Struct { fields, rename_all } => {
            let _ = writeln!(text, "export interface {} {{", ty.name);
            for field in fields {
                emit_docs(&field.docs, "  ", text);
                let _ = writeln!(text, "  {};", field_ts(field, *rename_all));
            }
            text.push_str("}\n");
            let _ = writeln!(
                text,
                "export const {}Shape: ShapeOf<{}> = {{",
                ty.name, ty.name
            );
            text.push_str("  kind: \"object\",\n  fields: {\n");
            for field in fields {
                let name = field_name(field, *rename_all);
                let _ = writeln!(text, "    {name}: {},", field_shape(field));
            }
            text.push_str("  },\n};\n");
            let _ = writeln!(
                text,
                "export function decode{}(text: string): {} | null {{\n  return decode<{}>({}Shape, text, \"{}\");\n}}",
                ty.name, ty.name, ty.name, ty.name, ty.name
            );
        }
        TypeKind::Enum {
            variants,
            rename_all,
        } => {
            let literals: Vec<String> = variants
                .iter()
                .map(|variant| format!("\"{}\"", variant_name(variant, *rename_all)))
                .collect();
            let _ = writeln!(text, "export type {} = {};", ty.name, literals.join(" | "));
            let _ = writeln!(
                text,
                "export const {}Shape: ShapeOf<{}> = {{\n  kind: \"literals\",\n  values: [{}],\n}};",
                ty.name,
                ty.name,
                literals.join(", ")
            );
            let _ = writeln!(
                text,
                "export function is{}(value: unknown): value is {} {{\n  return check({}Shape, value, \"{}\");\n}}",
                ty.name, ty.name, ty.name, ty.name
            );
            let _ = writeln!(
                text,
                "export function decode{}(text: string): {} | null {{\n  return decode<{}>({}Shape, text, \"{}\");\n}}",
                ty.name, ty.name, ty.name, ty.name, ty.name
            );
        }
    }
}

fn emit_docs(docs: &[String], indent: &str, text: &mut String) {
    match docs {
        [] => {}
        [one] => {
            let _ = writeln!(text, "{indent}/** {} */", one.replace("*/", "* /"));
        }
        many => {
            let _ = writeln!(text, "{indent}/**");
            for doc in many {
                let _ = writeln!(text, "{indent} * {}", doc.replace("*/", "* /"));
            }
            let _ = writeln!(text, "{indent} */");
        }
    }
}

fn field_name(field: &Field, rename_all: Option<RenameAll>) -> String {
    match &field.rename {
        Some(rename) => rename.clone(),
        None => apply_rename_all(&field.name, rename_all),
    }
}

fn variant_name(variant: &Variant, rename_all: Option<RenameAll>) -> String {
    match &variant.rename {
        Some(rename) => rename.clone(),
        None => apply_rename_all(&variant.name, rename_all),
    }
}

fn apply_rename_all(name: &str, rename_all: Option<RenameAll>) -> String {
    match rename_all {
        None => name.to_string(),
        Some(RenameAll::SnakeCase) => to_snake_case(name),
        Some(RenameAll::CamelCase) => to_camel_case(&to_snake_case(name)),
    }
}

fn to_snake_case(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    for (index, c) in chars.iter().copied().enumerate() {
        if c.is_ascii_uppercase() {
            let previous = index.checked_sub(1).map(|i| chars[i]);
            let next = chars.get(index + 1).copied();
            let boundary = match previous {
                Some(previous) => {
                    previous.is_ascii_lowercase()
                        || previous.is_ascii_digit()
                        || (previous.is_ascii_uppercase()
                            && next.is_some_and(|next| next.is_ascii_lowercase()))
                }
                None => false,
            };
            if boundary && !out.ends_with('_') {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn to_camel_case(snake: &str) -> String {
    let mut parts = snake.split('_');
    let mut out = parts.next().unwrap_or("").to_string();
    for part in parts {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.push(first.to_ascii_uppercase());
            out.push_str(chars.as_str());
        }
    }
    out
}

fn ts_type(ty: &FieldType) -> String {
    match ty {
        FieldType::String => "string".to_string(),
        FieldType::Bool => "boolean".to_string(),
        FieldType::Number | FieldType::JsonNumber => "number".to_string(),
        FieldType::Unknown => "unknown".to_string(),
        FieldType::Named(name) => name.clone(),
        FieldType::Option(inner) => format!("{} | null", ts_type(inner)),
        FieldType::Vec(inner) => {
            let inner = ts_type(inner);
            if inner.contains('|') {
                format!("({inner})[]")
            } else {
                format!("{inner}[]")
            }
        }
        FieldType::Map(inner) => format!("Record<string, {}>", ts_type(inner)),
    }
}

fn field_ts(field: &Field, rename_all: Option<RenameAll>) -> String {
    let name = field_name(field, rename_all);
    match (&field.ty, field.skip_if_none) {
        (FieldType::Option(inner), true) => format!("{name}?: {}", ts_type(inner)),
        (ty, _) => format!("{name}: {}", ts_type(ty)),
    }
}

fn shape_expr(ty: &FieldType) -> String {
    match ty {
        FieldType::String => "{ kind: \"string\" }".to_string(),
        FieldType::Bool => "{ kind: \"boolean\" }".to_string(),
        FieldType::Number | FieldType::JsonNumber => "{ kind: \"number\" }".to_string(),
        FieldType::Unknown => "{ kind: \"unknown\" }".to_string(),
        FieldType::Named(name) => format!("{name}Shape"),
        FieldType::Option(inner) => format!("{{ kind: \"nullable\", of: {} }}", shape_expr(inner)),
        FieldType::Vec(inner) => format!("{{ kind: \"array\", of: {} }}", shape_expr(inner)),
        FieldType::Map(inner) => format!("{{ kind: \"record\", of: {} }}", shape_expr(inner)),
    }
}

fn field_shape(field: &Field) -> String {
    match (&field.ty, field.skip_if_none) {
        (FieldType::Option(inner), true) => {
            format!("{{ shape: {}, optional: true }}", shape_expr(inner))
        }
        (ty, _) => format!("{{ shape: {} }}", shape_expr(ty)),
    }
}

fn declaration_order(contract: &Contract) -> Result<Vec<usize>, String> {
    let by_name: std::collections::BTreeMap<&str, usize> = contract
        .types
        .iter()
        .enumerate()
        .map(|(index, ty)| (ty.name.as_str(), index))
        .collect();
    let mut state = vec![0u8; contract.types.len()];
    let mut order = Vec::with_capacity(contract.types.len());
    for index in 0..contract.types.len() {
        visit(index, contract, &by_name, &mut state, &mut order)?;
    }
    Ok(order)
}

fn visit(
    index: usize,
    contract: &Contract,
    by_name: &std::collections::BTreeMap<&str, usize>,
    state: &mut [u8],
    order: &mut Vec<usize>,
) -> Result<(), String> {
    match state[index] {
        1 => {
            return Err(format!(
            "payload type `{}` is recursive (a shape table cannot reference itself at module init)",
            contract.types[index].name
        ))
        }
        2 => return Ok(()),
        _ => {}
    }
    state[index] = 1;
    if let TypeKind::Struct { fields, .. } = &contract.types[index].kind {
        let mut seen = BTreeSet::new();
        for field in fields {
            collect_named(&field.ty, &mut seen);
        }
        for name in seen {
            visit(by_name[name.as_str()], contract, by_name, state, order)?;
        }
    }
    state[index] = 2;
    order.push(index);
    Ok(())
}

fn collect_named(ty: &FieldType, names: &mut BTreeSet<String>) {
    match ty {
        FieldType::Named(name) => {
            names.insert(name.clone());
        }
        FieldType::Option(inner) | FieldType::Vec(inner) | FieldType::Map(inner) => {
            collect_named(inner, names);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIMPLE: &str = "\
use serde::Serialize;

/// A server refusal, with the code a user can act on.
#[derive(Serialize)]
pub struct FrameStreamError {
    pub code: String,
    #[serde(skip_serializing_if = \"Option::is_none\")]
    pub required: Option<String>,
}
";

    fn parse(source: &str) -> Contract {
        parse_contract(source).expect("source parses")
    }

    fn emit_source(source: &str) -> String {
        emit(&parse(source)).expect("source emits").text
    }

    // ── parser ───────────────────────────────────────────────────────────────────────────

    #[test]
    fn parses_a_struct_with_docs_and_fields() {
        let contract = parse(SIMPLE);
        assert_eq!(contract.types.len(), 1);
        let ty = &contract.types[0];
        assert_eq!(ty.name, "FrameStreamError");
        assert_eq!(
            ty.docs,
            vec!["A server refusal, with the code a user can act on."]
        );
        let TypeKind::Struct { fields, rename_all } = &ty.kind else {
            panic!("expected a struct, got {:?}", ty.kind);
        };
        assert_eq!(*rename_all, None);
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].name, "code");
        assert_eq!(fields[0].ty, FieldType::String);
        assert!(!fields[0].skip_if_none);
        assert_eq!(fields[1].name, "required");
        assert_eq!(fields[1].ty, FieldType::Option(Box::new(FieldType::String)));
        assert!(fields[1].skip_if_none);
    }

    #[test]
    fn parses_unit_enum_with_rename_all() {
        let contract = parse(
            "\
/// What the terminal did with a tool answer.
#[derive(Serialize)]
#[serde(rename_all = \"snake_case\")]
pub enum TerminalDelivery {
    NotSent,
    OutcomeUnknown,
    Answered,
}
",
        );
        let ty = &contract.types[0];
        let TypeKind::Enum {
            variants,
            rename_all,
        } = &ty.kind
        else {
            panic!("expected an enum, got {:?}", ty.kind);
        };
        assert_eq!(*rename_all, Some(RenameAll::SnakeCase));
        let names: Vec<&str> = variants
            .iter()
            .map(|variant| variant.name.as_str())
            .collect();
        assert_eq!(names, vec!["NotSent", "OutcomeUnknown", "Answered"]);
    }

    #[test]
    fn parses_field_rename_and_keeps_source_order() {
        let contract = parse(
            "\
#[derive(Serialize)]
pub struct Window {
    pub start: f64,
    #[serde(rename = \"topPx\")]
    pub top_px: Option<f64>,
    pub total: u32,
}
",
        );
        let TypeKind::Struct { fields, .. } = &contract.types[0].kind else {
            panic!("expected a struct");
        };
        let names: Vec<&str> = fields.iter().map(|field| field.name.as_str()).collect();
        assert_eq!(names, vec!["start", "top_px", "total"]);
        assert_eq!(fields[1].rename.as_deref(), Some("topPx"));
        assert_eq!(fields[2].ty, FieldType::Number);
    }

    #[test]
    fn parses_the_supported_field_types() {
        let contract = parse(
            "\
#[derive(Serialize)]
pub struct Everything {
    pub text: String,
    pub flag: bool,
    pub ratio: f32,
    pub index: u16,
    pub count: serde_json::Number,
    pub loose: serde_json::Value,
    pub rows: Vec<String>,
    pub by_key: BTreeMap<String, bool>,
    pub maybe: Option<Vec<FrameTarget>>,
}

#[derive(Serialize)]
pub struct FrameTarget {
    pub id: String,
}
",
        );
        let TypeKind::Struct { fields, .. } = &contract.types[0].kind else {
            panic!("expected a struct");
        };
        assert_eq!(fields[0].ty, FieldType::String);
        assert_eq!(fields[1].ty, FieldType::Bool);
        assert_eq!(fields[2].ty, FieldType::Number);
        assert_eq!(fields[3].ty, FieldType::Number);
        assert_eq!(fields[4].ty, FieldType::JsonNumber);
        assert_eq!(fields[5].ty, FieldType::Unknown);
        assert_eq!(fields[6].ty, FieldType::Vec(Box::new(FieldType::String)));
        assert_eq!(fields[7].ty, FieldType::Map(Box::new(FieldType::Bool)));
        assert_eq!(
            fields[8].ty,
            FieldType::Option(Box::new(FieldType::Vec(Box::new(FieldType::Named(
                "FrameTarget".to_string()
            )))))
        );
    }

    #[test]
    fn rejects_unsupported_scalar() {
        for scalar in ["u64", "i64", "usize", "i128", "HashMap<String, String>"] {
            let source =
                format!("#[derive(Serialize)]\npub struct Bad {{\n    pub value: {scalar},\n}}\n");
            let error = parse_contract(&source).expect_err(scalar);
            assert!(error.contains("unsupported type"), "{scalar}: {error}");
        }
    }

    #[test]
    fn rejects_unknown_serde_attribute() {
        let error = parse_contract(
            "\
#[derive(Serialize)]
pub struct Bad {
    #[serde(flatten)]
    pub value: String,
}
",
        )
        .expect_err("flatten is rejected");
        assert!(error.contains("unsupported serde attribute"), "{error}");
    }

    #[test]
    fn rejects_tuple_struct() {
        let error = parse_contract("#[derive(Serialize)]\npub struct Bad(pub String);\n")
            .expect_err("tuple");
        assert!(error.contains("expected `pub struct Name {`"), "{error}");
    }

    #[test]
    fn rejects_a_named_type_that_is_not_declared() {
        let error =
            parse_contract("#[derive(Serialize)]\npub struct Bad {\n    pub value: Missing,\n}\n")
                .expect_err("missing type");
        assert!(error.contains("unknown type `Missing`"), "{error}");
    }

    #[test]
    fn rejects_non_unit_enum_variant() {
        let error = parse_contract("#[derive(Serialize)]\npub enum Bad {\n    A(String),\n}\n")
            .expect_err("tuple variant");
        assert!(error.contains("unit variants only"), "{error}");
    }

    #[test]
    fn rejects_a_line_the_dsl_does_not_know() {
        let error = parse_contract(
            "#[derive(Serialize)]\npub struct Ok {\n    pub value: String,\n}\n\nimpl Ok {}\n",
        )
        .expect_err("impl line");
        assert!(error.contains("line 6"), "{error}");
    }

    #[test]
    fn rejects_a_type_without_derive() {
        let error =
            parse_contract("pub struct Bad {\n    pub value: String,\n}\n").expect_err("no derive");
        assert!(error.contains("missing `#[derive(Serialize)]`"), "{error}");
    }

    #[test]
    fn rejects_deserialize_only() {
        let error =
            parse_contract("#[derive(Deserialize)]\npub struct Bad {\n    pub value: String,\n}\n")
                .expect_err("deserialize only");
        assert!(error.contains("Serialize"), "{error}");
    }

    #[test]
    fn rejects_skip_if_none_on_a_non_option() {
        let error = parse_contract(
            "#[derive(Serialize)]\npub struct Bad {\n    #[serde(skip_serializing_if = \"Option::is_none\")]\n    pub value: String,\n}\n",
        )
        .expect_err("skip without Option");
        assert!(error.contains("Option"), "{error}");
    }

    #[test]
    fn stops_at_the_cfg_test_module() {
        let contract = parse(
            "\
#[derive(Serialize)]
pub struct Payload {
    pub id: String,
}

#[cfg(test)]
mod tests {
    fn pins_the_old_shape() {
        let _ = Payload { id: String::new() };
    }
}
",
        );
        assert_eq!(contract.types.len(), 1);
        assert_eq!(contract.types[0].name, "Payload");
    }

    // ── emitter ──────────────────────────────────────────────────────────────────────────

    #[test]
    fn emits_header_interface_shape_and_decoder_for_a_struct() {
        let text = emit_source(SIMPLE);
        assert!(text.starts_with(
            "// GENERATED FILE - DO NOT EDIT.\n\
             // Source: device/console-logic/src/payload.rs\n"
        ));
        assert!(text.contains("-- payload-contract --check"), "{text}");
        assert!(
            text.contains("/** A server refusal, with the code a user can act on. */"),
            "{text}"
        );
        assert!(
            text.contains(
                "export interface FrameStreamError {\n  code: string;\n  required?: string;\n}"
            ),
            "{text}"
        );
        assert!(
            text.contains("export const FrameStreamErrorShape: ShapeOf<FrameStreamError> = {"),
            "{text}"
        );
        assert!(
            text.contains("code: { shape: { kind: \"string\" } },"),
            "{text}"
        );
        assert!(
            text.contains("required: { shape: { kind: \"string\" }, optional: true },"),
            "{text}"
        );
        assert!(
            text.contains(
                "export function decodeFrameStreamError(text: string): FrameStreamError | null {\n  return decode<FrameStreamError>(FrameStreamErrorShape, text, \"FrameStreamError\");\n}"
            ),
            "{text}"
        );
    }

    #[test]
    fn emits_literal_union_shape_and_guard_for_an_enum() {
        let text = emit_source(
            "\
/// What the terminal did with a tool answer.
#[derive(Serialize)]
#[serde(rename_all = \"snake_case\")]
pub enum TerminalDelivery {
    NotSent,
    OutcomeUnknown,
    Answered,
}
",
        );
        assert!(
            text.contains(
                "export type TerminalDelivery = \"not_sent\" | \"outcome_unknown\" | \"answered\";"
            ),
            "{text}"
        );
        assert!(
            text.contains("export const TerminalDeliveryShape: ShapeOf<TerminalDelivery> = {"),
            "{text}"
        );
        assert!(
            text.contains("values: [\"not_sent\", \"outcome_unknown\", \"answered\"],"),
            "{text}"
        );
        assert!(
            text.contains(
                "export function isTerminalDelivery(value: unknown): value is TerminalDelivery {"
            ),
            "{text}"
        );
        assert!(
            text.contains(
                "export function decodeTerminalDelivery(text: string): TerminalDelivery | null {"
            ),
            "{text}"
        );
    }

    #[test]
    fn emits_named_shape_reference_and_orders_dependencies_first() {
        let text = emit_source(
            "\
#[derive(Serialize)]
pub struct Outer {
    pub inner: Inner,
    pub many: Vec<Inner>,
}

#[derive(Serialize)]
pub struct Inner {
    pub id: String,
}
",
        );
        let inner_shape = text.find("export const InnerShape").expect("InnerShape");
        let outer_shape = text.find("export const OuterShape").expect("OuterShape");
        assert!(inner_shape < outer_shape, "{text}");
        assert!(text.contains("inner: { shape: InnerShape },"), "{text}");
        assert!(
            text.contains("many: { shape: { kind: \"array\", of: InnerShape } },"),
            "{text}"
        );
    }

    #[test]
    fn emits_the_nullable_record_map_and_unknown_mappings() {
        let text = emit_source(
            "\
#[derive(Serialize)]
pub struct Shapes {
    pub plain: Option<String>,
    pub skipped: Option<String>,
    pub loose: serde_json::Value,
    pub by_key: BTreeMap<String, u32>,
}
",
        );
        // (`skipped` has no skip attribute here, so both Options are nullable.)
        assert!(
            text.contains("plain: { shape: { kind: \"nullable\", of: { kind: \"string\" } } },"),
            "{text}"
        );
        assert!(
            text.contains("loose: { shape: { kind: \"unknown\" } },"),
            "{text}"
        );
        assert!(
            text.contains("by_key: { shape: { kind: \"record\", of: { kind: \"number\" } } },"),
            "{text}"
        );
        assert!(text.contains("plain: string | null;"), "{text}");
    }

    #[test]
    fn emits_deterministically() {
        let first = emit_source(SIMPLE);
        let second = emit_source(SIMPLE);
        assert_eq!(first, second);
        assert!(
            !first.contains("/mnt/"),
            "no absolute paths in the artifact"
        );
    }

    // ── run / --check ───────────────────────────────────────────────────────────────────

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let root =
            std::env::temp_dir().join(format!("payload-contract-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("device/console-logic/src")).unwrap();
        std::fs::create_dir_all(root.join("device/console-page/web/src/contract")).unwrap();
        root
    }

    fn run_args(root: &Path, args: &[&str]) -> (i32, String, String) {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        let mut stdout: Vec<u8> = Vec::new();
        let mut stderr: Vec<u8> = Vec::new();
        let code = run(root, &args, &mut stdout, &mut stderr);
        (
            code,
            String::from_utf8(stdout).unwrap(),
            String::from_utf8(stderr).unwrap(),
        )
    }

    fn write_input(root: &Path, source: &str) {
        std::fs::write(root.join(REL_INPUT), source).unwrap();
    }

    #[test]
    fn generation_writes_the_artifact() {
        let root = temp_root("generate");
        write_input(&root, SIMPLE);
        let (code, stdout, stderr) = run_args(&root, &[]);
        assert_eq!(code, 0, "{stderr}");
        assert!(stdout.contains("payload contract: wrote"), "{stdout}");
        let written = std::fs::read_to_string(root.join(REL_OUTPUT)).unwrap();
        assert!(
            written.contains("export interface FrameStreamError"),
            "{written}"
        );
    }

    #[test]
    fn check_succeeds_when_the_artifact_matches() {
        let root = temp_root("check-ok");
        write_input(&root, SIMPLE);
        assert_eq!(run_args(&root, &[]).0, 0);
        let (code, stdout, stderr) = run_args(&root, &["--check"]);
        assert_eq!(code, 0, "{stderr}");
        assert!(
            stdout.starts_with("payload contract: ok (1 types,"),
            "{stdout}"
        );
    }

    #[test]
    fn check_fails_when_the_artifact_is_stale() {
        let root = temp_root("check-stale");
        write_input(&root, SIMPLE);
        assert_eq!(run_args(&root, &[]).0, 0);
        // A source edit that was not regenerated: the artifact now lies.
        write_input(
            &root,
            &SIMPLE.replace(
                "pub code: String,",
                "pub code: String,\n    pub extra: bool,",
            ),
        );
        let (code, stdout, stderr) = run_args(&root, &["--check"]);
        assert_eq!(code, 1);
        assert!(stdout.is_empty(), "{stdout}");
        assert!(stderr.contains("is stale"), "{stderr}");
        assert!(stderr.contains("committed:"), "{stderr}");
        assert!(stderr.contains("generated:"), "{stderr}");
        assert!(stderr.contains("fix: cargo run"), "{stderr}");
    }

    #[test]
    fn check_fails_when_the_artifact_is_missing() {
        let root = temp_root("check-missing");
        write_input(&root, SIMPLE);
        let (code, _, stderr) = run_args(&root, &["--check"]);
        assert_eq!(code, 1);
        assert!(stderr.contains("cannot read"), "{stderr}");
        assert!(stderr.contains("fix: cargo run"), "{stderr}");
    }

    #[test]
    fn a_source_error_names_the_file_and_the_line() {
        let root = temp_root("source-error");
        write_input(
            &root,
            "#[derive(Serialize)]\npub struct Bad {\n    pub value: u64,\n}\n",
        );
        let (code, _, stderr) = run_args(&root, &[]);
        assert_eq!(code, 1);
        assert!(stderr.contains(REL_INPUT), "{stderr}");
        assert!(stderr.contains("line 3"), "{stderr}");
        assert!(stderr.contains("unsupported type"), "{stderr}");
    }

    #[test]
    fn unknown_argument_is_a_usage_error() {
        let root = temp_root("bad-arg");
        let (code, stdout, stderr) = run_args(&root, &["--wat"]);
        assert_eq!(code, 2);
        assert!(stdout.is_empty(), "{stdout}");
        assert!(stderr.contains("unknown argument '--wat'"), "{stderr}");
        assert!(stderr.contains("usage:"), "{stderr}");
    }

    #[test]
    fn help_prints_usage_and_exits_zero() {
        let root = temp_root("help");
        let (code, stdout, stderr) = run_args(&root, &["--help"]);
        assert_eq!(code, 0);
        assert!(stderr.is_empty(), "{stderr}");
        assert!(stdout.contains("usage:"), "{stdout}");
    }
}
