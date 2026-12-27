//! Hello: a small native MCP plugin for Summrise.
//!
//! It speaks MCP 2025-06-18 over stdio: one JSON-RPC 2.0 message per line. stdout carries protocol
//! JSON only; diagnostics go to stderr; stdin EOF ends the process. Build it with `rustc main.rs
//! -o hello.exe` (see README.md) — there are no dependencies beyond the Rust standard library.

use std::io::{self, BufRead, Write};

/// The one envelope this example needs to read and echo back.
#[derive(Clone, Debug, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(entries) => entries
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Json::String(text) => Some(text),
            _ => None,
        }
    }
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if (control as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", control as u32));
            }
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn write_json(value: &Json, out: &mut String) {
    match value {
        Json::Null => out.push_str("null"),
        Json::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Json::Number(raw) => out.push_str(raw),
        Json::String(text) => out.push_str(&escape(text)),
        Json::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Json::Object(entries) => {
            out.push('{');
            for (index, (key, item)) in entries.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&escape(key));
                out.push(':');
                write_json(item, out);
            }
            out.push('}');
        }
    }
}

fn to_json(value: &Json) -> String {
    let mut out = String::new();
    write_json(value, &mut out);
    out
}

struct Parser<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            chars: input.chars().peekable(),
        }
    }

    fn skip_whitespace(&mut self) {
        while self.chars.peek().is_some_and(|c| c.is_whitespace()) {
            self.chars.next();
        }
    }

    fn parse_value(&mut self) -> Result<Json, String> {
        self.skip_whitespace();
        match self.chars.peek().copied() {
            Some('{') => self.parse_object(),
            Some('[') => self.parse_array(),
            Some('"') => self.parse_string().map(Json::String),
            Some('t') => self.expect_word("true", Json::Bool(true)),
            Some('f') => self.expect_word("false", Json::Bool(false)),
            Some('n') => self.expect_word("null", Json::Null),
            Some(c) if c == '-' || c.is_ascii_digit() => self.parse_number(),
            Some(other) => Err(format!("unexpected character {other:?}")),
            None => Err("unexpected end of input".to_owned()),
        }
    }

    fn expect_word(&mut self, word: &str, value: Json) -> Result<Json, String> {
        for expected in word.chars() {
            if self.chars.next() != Some(expected) {
                return Err(format!("expected {word}"));
            }
        }
        Ok(value)
    }

    fn parse_object(&mut self) -> Result<Json, String> {
        self.chars.next();
        let mut entries = Vec::new();
        self.skip_whitespace();
        if self.chars.peek() == Some(&'}') {
            self.chars.next();
            return Ok(Json::Object(entries));
        }
        loop {
            self.skip_whitespace();
            if self.chars.peek() != Some(&'"') {
                return Err("object key must be a string".to_owned());
            }
            let key = self.parse_string()?;
            self.skip_whitespace();
            if self.chars.next() != Some(':') {
                return Err("expected ':' after object key".to_owned());
            }
            let value = self.parse_value()?;
            entries.push((key, value));
            self.skip_whitespace();
            match self.chars.next() {
                Some(',') => continue,
                Some('}') => return Ok(Json::Object(entries)),
                other => return Err(format!("expected ',' or '}}', got {other:?}")),
            }
        }
    }

    fn parse_array(&mut self) -> Result<Json, String> {
        self.chars.next();
        let mut items = Vec::new();
        self.skip_whitespace();
        if self.chars.peek() == Some(&']') {
            self.chars.next();
            return Ok(Json::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_whitespace();
            match self.chars.next() {
                Some(',') => continue,
                Some(']') => return Ok(Json::Array(items)),
                other => return Err(format!("expected ',' or ']', got {other:?}")),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.chars.next();
        let mut text = String::new();
        loop {
            match self.chars.next() {
                None => return Err("unterminated string".to_owned()),
                Some('"') => return Ok(text),
                Some('\\') => match self.chars.next() {
                    Some('"') => text.push('"'),
                    Some('\\') => text.push('\\'),
                    Some('/') => text.push('/'),
                    Some('b') => text.push('\u{0008}'),
                    Some('f') => text.push('\u{000c}'),
                    Some('n') => text.push('\n'),
                    Some('r') => text.push('\r'),
                    Some('t') => text.push('\t'),
                    Some('u') => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if self.chars.next() != Some('\\') || self.chars.next() != Some('u') {
                                return Err("unpaired high surrogate".to_owned());
                            }
                            let low = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err("invalid low surrogate".to_owned());
                            }
                            let combined = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                            let ch = char::from_u32(combined)
                                .ok_or_else(|| "invalid unicode escape".to_owned())?;
                            text.push(ch);
                        } else {
                            let ch = char::from_u32(code)
                                .ok_or_else(|| "invalid unicode escape".to_owned())?;
                            text.push(ch);
                        }
                    }
                    other => return Err(format!("invalid escape {other:?}")),
                },
                Some(character) => text.push(character),
            }
        }
    }

    fn parse_hex4(&mut self) -> Result<u32, String> {
        let mut value = 0u32;
        for _ in 0..4 {
            let digit = self
                .chars
                .next()
                .and_then(|c| c.to_digit(16))
                .ok_or_else(|| "invalid \\u escape".to_owned())?;
            value = value * 16 + digit;
        }
        Ok(value)
    }

    fn parse_number(&mut self) -> Result<Json, String> {
        let mut raw = String::new();
        while let Some(character) = self.chars.peek().copied() {
            if character == '-'
                || character == '+'
                || character == '.'
                || character.is_ascii_digit()
                || character == 'e'
                || character == 'E'
            {
                raw.push(character);
                self.chars.next();
            } else {
                break;
            }
        }
        if raw.is_empty() {
            return Err("missing number".to_owned());
        }
        Ok(Json::Number(raw))
    }

    fn finish(mut self) -> Result<Json, String> {
        let value = self.parse_value()?;
        self.skip_whitespace();
        if self.chars.next().is_some() {
            return Err("trailing characters after JSON".to_owned());
        }
        Ok(value)
    }
}

fn parse(input: &str) -> Result<Json, String> {
    Parser::new(input).finish()
}

fn result(id: &Json, result: &str) -> String {
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{result}}}",
        to_json(id)
    )
}

fn error(id: &Json, code: i32, message: &str) -> String {
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{},\"error\":{{\"code\":{code},\"message\":{}}}}}",
        to_json(id),
        escape(message)
    )
}

fn text_result(text: &str, is_error: bool) -> String {
    let mut result = format!(
        "{{\"content\":[{{\"type\":\"text\",\"text\":{}}}]",
        escape(text)
    );
    if is_error {
        result.push_str(",\"isError\":true");
    }
    result.push('}');
    result
}

fn call_tool(name: Option<&str>, arguments: Option<&Json>, greeting: &str) -> Option<String> {
    match name {
        Some("greet") => {
            let who = arguments
                .and_then(|arguments| arguments.get("name"))
                .and_then(Json::as_str)
                .filter(|name| !name.is_empty())
                .unwrap_or("world");
            Some(text_result(&format!("{greeting}, {who}!"), false))
        }
        Some("echo") => {
            let text = arguments
                .and_then(|arguments| arguments.get("text"))
                .and_then(Json::as_str);
            Some(match text {
                Some(text) => text_result(text, false),
                None => text_result("echo needs a string argument named text.", true),
            })
        }
        _ => None,
    }
}

fn tools_list() -> &'static str {
    "[{\"name\":\"greet\",\"title\":\"Greet\",\"description\":\"Greet someone by name.\",\
      \"inputSchema\":{\"type\":\"object\",\"properties\":{\"name\":{\"type\":\"string\",\
      \"description\":\"Who to greet; defaults to world.\"}},\"additionalProperties\":false},\
      \"annotations\":{\"readOnlyHint\":true}},\
      {\"name\":\"echo\",\"title\":\"Echo\",\"description\":\"Echo the text back unchanged.\",\
      \"inputSchema\":{\"type\":\"object\",\"properties\":{\"text\":{\"type\":\"string\",\
      \"description\":\"The text to echo.\"}},\"required\":[\"text\"],\
      \"additionalProperties\":false},\"annotations\":{\"readOnlyHint\":true}}]"
}

fn main() {
    let greeting = std::env::var("HELLO_GREETING")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "hi".to_owned());
    let stdin = io::stdin();
    let mut reader = io::BufReader::new(stdin.lock());
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(error) => {
                eprintln!("hello: read failed: {error}");
                break;
            }
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let request = match parse(trimmed) {
            Ok(Json::Object(entries)) => Json::Object(entries),
            Ok(_) => {
                let _ = writeln!(out, "{}", error(&Json::Null, -32600, "Invalid Request"));
                let _ = out.flush();
                continue;
            }
            Err(detail) => {
                eprintln!("hello: invalid JSON: {detail}");
                let _ = writeln!(out, "{}", error(&Json::Null, -32700, "Parse error"));
                let _ = out.flush();
                continue;
            }
        };
        let id = request.get("id");
        let method = request.get("method").and_then(Json::as_str);
        let params = request.get("params");
        let response = match id {
            // A notification has no id and gets no answer; initialized is the expected one.
            None => {
                if method != Some("notifications/initialized") {
                    eprintln!(
                        "hello: ignored notification: {}",
                        method.unwrap_or("<none>")
                    );
                }
                continue;
            }
            Some(id) => match method {
                Some("initialize") => Some(result(
                    id,
                    "{\"protocolVersion\":\"2025-06-18\",\"capabilities\":{\"tools\":{}},\
                     \"serverInfo\":{\"name\":\"hello\",\"version\":\"0.1.0\"}}",
                )),
                Some("ping") => Some(result(id, "{}")),
                Some("tools/list") => Some(result(id, &format!("{{\"tools\":{}}}", tools_list()))),
                Some("tools/call") => {
                    let name = params
                        .and_then(|params| params.get("name"))
                        .and_then(Json::as_str);
                    let arguments = params.and_then(|params| params.get("arguments"));
                    match call_tool(name, arguments, &greeting) {
                        Some(tool_result) => Some(result(id, &tool_result)),
                        None => Some(error(
                            id,
                            -32602,
                            &format!("unknown tool: {}", name.unwrap_or("<none>")),
                        )),
                    }
                }
                Some(other) => Some(error(id, -32601, &format!("method not found: {other}"))),
                None => Some(error(id, -32600, "Invalid Request")),
            },
        };
        if let Some(response) = response {
            if writeln!(out, "{response}").is_err() {
                break;
            }
            if out.flush().is_err() {
                break;
            }
        }
    }
}
