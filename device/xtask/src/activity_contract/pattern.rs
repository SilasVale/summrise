//! The hand-written ASCII `pattern` subset matcher (adjudication
//! C-S5-3=B in the parent module's register): parser and evaluator
//! for the JSON-Schema `pattern` keyword, extracted verbatim from
//! `activity_contract.rs` as the first split cut. The supported
//! surface and the rejected boundary are registered in the parent
//! header and pinned by
//! `activity_contract::tests::t_v1_pattern_subset_support_and_boundary`.
//!
//! Only the entry points the parent still calls cross this seam:
//! `pattern_compile` (schema inspection), `pattern_matches`
//! (schema validation), and the JS whitespace / line-terminator
//! predicates the Rust source scanner shares. Everything else
//! stays private to this module.

// ─── schema `pattern` subset matcher (C-S5-3=B) ─────────────────────────────

#[derive(Debug, Clone)]
enum ClassItem {
    Range(char, char),
    Digit(bool),
    Word(bool),
    Space(bool),
}

impl ClassItem {
    fn matches(&self, c: char) -> bool {
        match self {
            ClassItem::Range(lo, hi) => *lo <= c && c <= *hi,
            ClassItem::Digit(positive) => c.is_ascii_digit() == *positive,
            ClassItem::Word(positive) => is_ascii_word(c) == *positive,
            ClassItem::Space(positive) => is_js_space(c) == *positive,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct CharClass {
    negated: bool,
    items: Vec<ClassItem>,
}

impl CharClass {
    fn matches(&self, c: char) -> bool {
        let inside = self.items.iter().any(|item| item.matches(c));
        inside != self.negated
    }
}

fn is_ascii_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

pub(super) fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{000B}' | '\u{000C}' | '\r' | ' ' | '\u{00A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

pub(super) fn is_js_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

#[derive(Debug, Clone)]
pub(super) enum PatternAst {
    Empty,
    Char(char),
    AnyChar,
    Class(CharClass),
    Start,
    End,
    Seq(Vec<PatternAst>),
    Alt(Vec<PatternAst>),
    Repeat {
        inner: Box<PatternAst>,
        min: u32,
        max: Option<u32>,
    },
}

const MAX_PATTERN_REPEAT: u32 = 1000;

struct PatternParser {
    chars: Vec<char>,
    pos: usize,
}

pub(super) fn pattern_compile(pattern: &str) -> Result<PatternAst, String> {
    let mut parser = PatternParser {
        chars: pattern.chars().collect(),
        pos: 0,
    };
    let ast = parser.parse_alt()?;
    if parser.pos != parser.chars.len() {
        return Err(format!("unexpected '{}'", parser.chars[parser.pos]));
    }
    Ok(ast)
}

pub(super) fn pattern_matches(pattern: &str, text: &str) -> Result<bool, String> {
    let ast = pattern_compile(pattern)?;
    let text_chars: Vec<char> = text.chars().collect();
    for start in 0..=text_chars.len() {
        let mut positions = std::collections::HashSet::new();
        positions.insert(start);
        if !eval_pattern(&ast, &positions, &text_chars).is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn eval_pattern(
    ast: &PatternAst,
    positions: &std::collections::HashSet<usize>,
    text: &[char],
) -> std::collections::HashSet<usize> {
    match ast {
        PatternAst::Empty => positions.clone(),
        PatternAst::Char(want) => positions
            .iter()
            .filter_map(|&p| {
                if p < text.len() && text[p] == *want {
                    Some(p + 1)
                } else {
                    None
                }
            })
            .collect(),
        PatternAst::AnyChar => positions
            .iter()
            .filter_map(|&p| {
                if p < text.len() && !is_js_line_terminator(text[p]) {
                    Some(p + 1)
                } else {
                    None
                }
            })
            .collect(),
        PatternAst::Class(class) => positions
            .iter()
            .filter_map(|&p| {
                if p < text.len() && class.matches(text[p]) {
                    Some(p + 1)
                } else {
                    None
                }
            })
            .collect(),
        PatternAst::Start => positions.iter().copied().filter(|&p| p == 0).collect(),
        PatternAst::End => positions
            .iter()
            .copied()
            .filter(|&p| p == text.len())
            .collect(),
        PatternAst::Seq(nodes) => {
            let mut current = positions.clone();
            for node in nodes {
                current = eval_pattern(node, &current, text);
                if current.is_empty() {
                    break;
                }
            }
            current
        }
        PatternAst::Alt(branches) => {
            let mut out = std::collections::HashSet::new();
            for branch in branches {
                out.extend(eval_pattern(branch, positions, text));
            }
            out
        }
        PatternAst::Repeat { inner, min, max } => {
            let mut current = positions.clone();
            let mut accepted: std::collections::HashSet<usize> = std::collections::HashSet::new();
            if *min == 0 {
                accepted.extend(current.iter().copied());
            }
            let hard_cap = (*max).unwrap_or(u32::MAX) as usize;
            let safety_cap = hard_cap
                .min(MAX_PATTERN_REPEAT as usize)
                .saturating_add(2 * (text.len() + 2));
            let mut count: usize = 0;
            loop {
                count += 1;
                if count > safety_cap && max.is_none() {
                    break;
                }
                if let Some(limit) = max {
                    if count > *limit as usize {
                        break;
                    }
                }
                let next = eval_pattern(inner, &current, text);
                if next.is_empty() {
                    break;
                }
                let progressed = next != current;
                if count >= *min as usize {
                    accepted.extend(next.iter().copied());
                }
                if !progressed {
                    // Empty-match padding can reach `min` without moving.
                    if let Some(limit) = max {
                        if *limit >= *min {
                            accepted.extend(next.iter().copied());
                        }
                    } else {
                        accepted.extend(next.iter().copied());
                    }
                    break;
                }
                current = next;
            }
            accepted
        }
    }
}

impl PatternParser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek();
        if c.is_some() {
            self.pos += 1;
        }
        c
    }

    fn parse_alt(&mut self) -> Result<PatternAst, String> {
        let mut branches = vec![self.parse_seq()?];
        while self.peek() == Some('|') {
            self.bump();
            branches.push(self.parse_seq()?);
        }
        if branches.len() == 1 {
            Ok(branches.pop().unwrap())
        } else {
            Ok(PatternAst::Alt(branches))
        }
    }

    fn parse_seq(&mut self) -> Result<PatternAst, String> {
        let mut nodes = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            nodes.push(self.parse_repeated()?);
        }
        match nodes.len() {
            0 => Ok(PatternAst::Empty),
            1 => Ok(nodes.pop().unwrap()),
            _ => Ok(PatternAst::Seq(nodes)),
        }
    }

    fn parse_repeated(&mut self) -> Result<PatternAst, String> {
        let atom = self.parse_atom()?;
        let (min, max) = match self.peek() {
            Some('*') => {
                self.bump();
                (0, None)
            }
            Some('+') => {
                self.bump();
                (1, None)
            }
            Some('?') => {
                self.bump();
                (0, Some(1))
            }
            Some('{') => match self.try_parse_bounds()? {
                Some(bounds) => bounds,
                None => return Ok(atom),
            },
            _ => return Ok(atom),
        };
        if matches!(atom, PatternAst::Start | PatternAst::End) {
            return Err("quantifier cannot follow an anchor".to_string());
        }
        if min > MAX_PATTERN_REPEAT || max.is_some_and(|m| m > MAX_PATTERN_REPEAT) {
            return Err("repeat count exceeds the supported subset bound".to_string());
        }
        // Lazy marker: existence semantics are identical, consume and go.
        if self.peek() == Some('?') {
            self.bump();
        }
        if matches!(self.peek(), Some('*') | Some('+') | Some('?')) {
            return Err("double quantifier".to_string());
        }
        Ok(PatternAst::Repeat {
            inner: Box::new(atom),
            min,
            max,
        })
    }

    /// Parses `{n}`, `{n,}` or `{n,m}` at the cursor. Returns `None`
    /// (consuming nothing) when the `{` does not open a well-formed
    /// quantifier, so it stays a literal, JS-style.
    fn try_parse_bounds(&mut self) -> Result<Option<(u32, Option<u32>)>, String> {
        let save = self.pos;
        self.bump(); // '{'
        let read_number = |parser: &mut PatternParser| -> Option<u32> {
            let start = parser.pos;
            let mut value: u64 = 0;
            while let Some(c) = parser.peek() {
                if let Some(digit) = c.to_digit(10) {
                    value = value.saturating_mul(10).saturating_add(u64::from(digit));
                    parser.bump();
                } else {
                    break;
                }
            }
            if parser.pos == start {
                None
            } else {
                Some(value.min(u64::from(u32::MAX)) as u32)
            }
        };
        let Some(min) = read_number(self) else {
            self.pos = save;
            return Ok(None);
        };
        let max = match self.peek() {
            Some('}') => {
                self.bump();
                Some(min)
            }
            Some(',') => {
                self.bump();
                if self.peek() == Some('}') {
                    self.bump();
                    None
                } else {
                    match read_number(self) {
                        Some(parsed) if self.peek() == Some('}') => {
                            self.bump();
                            Some(parsed)
                        }
                        _ => {
                            self.pos = save;
                            return Ok(None);
                        }
                    }
                }
            }
            _ => {
                self.pos = save;
                return Ok(None);
            }
        };
        if let Some(upper) = max {
            if upper < min {
                return Err("quantifier bounds out of order".to_string());
            }
        }
        Ok(Some((min, max)))
    }

    fn parse_atom(&mut self) -> Result<PatternAst, String> {
        let c = self
            .bump()
            .ok_or_else(|| "unexpected end of pattern".to_string())?;
        match c {
            '^' => Ok(PatternAst::Start),
            '$' => Ok(PatternAst::End),
            '.' => Ok(PatternAst::AnyChar),
            '(' => self.parse_group(),
            '[' => Ok(PatternAst::Class(self.parse_class()?)),
            '*' | '+' | '?' => Err("quantifier without a target".to_string()),
            '\\' => self.parse_escape(false),
            _ => Ok(PatternAst::Char(c)),
        }
    }

    fn parse_group(&mut self) -> Result<PatternAst, String> {
        if self.peek() == Some('?') {
            // Only the non-capturing form is in the supported subset.
            let save = self.pos;
            self.bump();
            if self.peek() == Some(':') {
                self.bump();
            } else {
                self.pos = save;
                return Err("unsupported group construct (lookaround or named group)".to_string());
            }
        }
        let inner = self.parse_alt()?;
        if self.bump() != Some(')') {
            return Err("unclosed group".to_string());
        }
        Ok(inner)
    }

    fn parse_escape(&mut self, in_class: bool) -> Result<PatternAst, String> {
        let item = self.parse_escape_item(in_class)?;
        Ok(match item {
            EscapeItem::Char(c) => PatternAst::Char(c),
            EscapeItem::Class(item) => PatternAst::Class(CharClass {
                negated: false,
                items: vec![item],
            }),
        })
    }

    fn parse_escape_item(&mut self, in_class: bool) -> Result<EscapeItem, String> {
        let c = self
            .bump()
            .ok_or_else(|| "trailing backslash".to_string())?;
        match c {
            'd' => Ok(EscapeItem::Class(ClassItem::Digit(true))),
            'D' => Ok(EscapeItem::Class(ClassItem::Digit(false))),
            'w' => Ok(EscapeItem::Class(ClassItem::Word(true))),
            'W' => Ok(EscapeItem::Class(ClassItem::Word(false))),
            's' => Ok(EscapeItem::Class(ClassItem::Space(true))),
            'S' => Ok(EscapeItem::Class(ClassItem::Space(false))),
            'n' => Ok(EscapeItem::Char('\n')),
            'r' => Ok(EscapeItem::Char('\r')),
            't' => Ok(EscapeItem::Char('\t')),
            'f' => Ok(EscapeItem::Char('\u{000C}')),
            'v' => Ok(EscapeItem::Char('\u{000B}')),
            '0' => Ok(EscapeItem::Char('\0')),
            'b' if in_class => Ok(EscapeItem::Char('\u{0008}')),
            'x' => Ok(EscapeItem::Char(self.parse_hex(2)?)),
            'u' => Ok(EscapeItem::Char(self.parse_unicode_escape()?)),
            'b' | 'B' | 'p' | 'P' | 'k' | 'c' => Err(format!(
                "unsupported escape '\\{c}' in the pattern subset (C-S5-3 boundary)"
            )),
            '1'..='9' => {
                Err("backreferences are outside the pattern subset (C-S5-3 boundary)".to_string())
            }
            _ if c.is_ascii_alphanumeric() => Err(format!(
                "unsupported escape '\\{c}' in the pattern subset (C-S5-3 boundary)"
            )),
            _ => Ok(EscapeItem::Char(c)),
        }
    }

    fn parse_hex(&mut self, digits: usize) -> Result<char, String> {
        let mut value: u32 = 0;
        for _ in 0..digits {
            let c = self
                .bump()
                .ok_or_else(|| "truncated hex escape".to_string())?;
            let digit = c
                .to_digit(16)
                .ok_or_else(|| "invalid hex escape".to_string())?;
            value = value * 16 + digit;
        }
        char::from_u32(value).ok_or_else(|| "hex escape is not a character".to_string())
    }

    fn parse_unicode_escape(&mut self) -> Result<char, String> {
        if self.peek() == Some('{') {
            self.bump();
            let mut value: u32 = 0;
            let mut seen = false;
            loop {
                let c = self
                    .bump()
                    .ok_or_else(|| "unclosed unicode escape".to_string())?;
                if c == '}' {
                    break;
                }
                let digit = c
                    .to_digit(16)
                    .ok_or_else(|| "invalid unicode escape".to_string())?;
                value = value
                    .checked_mul(16)
                    .and_then(|v| v.checked_add(digit))
                    .ok_or_else(|| "unicode escape out of range".to_string())?;
                seen = true;
            }
            if !seen {
                return Err("empty unicode escape".to_string());
            }
            char::from_u32(value).ok_or_else(|| "unicode escape is not a character".to_string())
        } else {
            self.parse_hex(4)
        }
    }

    fn parse_class(&mut self) -> Result<CharClass, String> {
        let negated = if self.peek() == Some('^') {
            self.bump();
            true
        } else {
            false
        };
        let mut items: Vec<ClassItem> = Vec::new();
        let mut first = true;
        loop {
            let Some(c) = self.peek() else {
                return Err("unterminated character class".to_string());
            };
            if c == ']' && !first {
                self.bump();
                break;
            }
            first = false;
            // One class atom: a builtin class escape, or a single char
            // (which may then be the low end of a range).
            let low: char = if c == '\\' {
                self.bump();
                match self.parse_escape_item(true)? {
                    EscapeItem::Class(item) => {
                        items.push(item);
                        continue;
                    }
                    EscapeItem::Char(ch) => ch,
                }
            } else {
                self.bump();
                c
            };
            if self.peek() == Some('-')
                && self
                    .chars
                    .get(self.pos + 1)
                    .is_some_and(|&next| next != ']')
            {
                self.bump(); // '-'
                let high_char = self
                    .peek()
                    .ok_or_else(|| "unterminated character class".to_string())?;
                let high: char = if high_char == '\\' {
                    self.bump();
                    match self.parse_escape_item(true)? {
                        EscapeItem::Char(ch) => ch,
                        EscapeItem::Class(_) => {
                            return Err("character class range endpoint cannot be a class escape"
                                .to_string());
                        }
                    }
                } else {
                    self.bump();
                    high_char
                };
                if high < low {
                    return Err("character class range out of order".to_string());
                }
                items.push(ClassItem::Range(low, high));
            } else {
                items.push(ClassItem::Range(low, low));
            }
        }
        Ok(CharClass { negated, items })
    }
}

enum EscapeItem {
    Char(char),
    Class(ClassItem),
}
