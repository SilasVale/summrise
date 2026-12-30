//! A small, dependency-free regular-expression matcher for repro `expect.output_matches` /
//! `expect.output_not_matches`.
//!
//! The device crate carries no regex dependency (the workspace's regex sits in another crate), and
//! the repro contract needs only a familiar subset, always case-insensitive: literals, `.`, `^`,
//! `$`, character classes (`[abc]`, `[^a-z]`, `\d`, `\w`, `\s` and their negations), grouping
//! (`(...)` and `(?:...)`), alternation (`|`) and the greedy quantifiers `*`, `+`, `?`, `{m}`,
//! `{m,}`, `{m,n}`. A pattern that uses something outside this subset is a compile-time
//! `record_invalid`, never a silent never-match.
//!
//! Matching is a position-set simulation (a tiny NFA) with a visited guard per node and a step
//! budget, so a pathological pattern cannot hang a loop worker. Case folding is simple lowercase
//! folding (ASCII exact; non-ASCII follows `char::to_lowercase`).

/// The longest text any single match inspects; the rest is ignored after this many characters.
/// `runs.exec` output is capped at 1 MiB per stream anyway, and a repro expectation is a signal,
/// not a full-text search engine.
const MATCH_TEXT_MAX_CHARS: usize = 1_048_576;

/// The most node/position evaluations one `is_match` may perform.
const STEP_BUDGET: usize = 20_000_000;

/// A compiled case-insensitive pattern.
#[derive(Clone, Debug)]
pub struct Pattern {
    root: Node,
}

#[derive(Clone, Debug)]
enum Node {
    Empty,
    Char(char),
    Any,
    Class {
        neg: bool,
        items: Vec<ClassItem>,
    },
    Start,
    End,
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Repeat {
        node: Box<Node>,
        min: usize,
        max: Option<usize>,
    },
}

#[derive(Clone, Debug)]
enum ClassItem {
    Char(char),
    Range(char, char),
    Digit,
    NotDigit,
    Word,
    NotWord,
    Space,
    NotSpace,
}

fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_space(c: char) -> bool {
    c.is_whitespace()
}

impl ClassItem {
    fn matches(&self, c: char) -> bool {
        match self {
            ClassItem::Char(expected) => fold(c) == fold(*expected),
            ClassItem::Range(low, high) => {
                let (low, high, c) = (fold(*low), fold(*high), fold(c));
                low <= high && c >= low && c <= high
            }
            ClassItem::Digit => c.is_ascii_digit(),
            ClassItem::NotDigit => !c.is_ascii_digit(),
            ClassItem::Word => is_word(c),
            ClassItem::NotWord => !is_word(c),
            ClassItem::Space => is_space(c),
            ClassItem::NotSpace => !is_space(c),
        }
    }
}

/// Why a pattern failed to compile. The message names the position and the construct, never a
/// caller value beyond the pattern itself (which the caller supplied).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternError {
    /// What is wrong, in one short phrase.
    pub message: String,
    /// The character offset in the pattern where the problem was found.
    pub at: usize,
}

impl std::fmt::Display for PatternError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (at character {})", self.message, self.at)
    }
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn error<T>(&self, message: impl Into<String>) -> Result<T, PatternError> {
        Err(PatternError {
            message: message.into(),
            at: self.pos,
        })
    }

    fn parse_alt(&mut self) -> Result<Node, PatternError> {
        let mut branches = vec![self.parse_seq()?];
        while self.peek() == Some('|') {
            self.pos += 1;
            branches.push(self.parse_seq()?);
        }
        if branches.len() == 1 {
            Ok(branches.remove(0))
        } else {
            Ok(Node::Alt(branches))
        }
    }

    fn parse_seq(&mut self) -> Result<Node, PatternError> {
        let mut items = Vec::new();
        while let Some(c) = self.peek() {
            if c == ')' || c == '|' {
                break;
            }
            let atom = self.parse_atom()?;
            let atom = self.parse_quantifier(atom)?;
            items.push(atom);
        }
        match items.len() {
            0 => Ok(Node::Empty),
            1 => Ok(items.remove(0)),
            _ => Ok(Node::Seq(items)),
        }
    }

    fn parse_quantifier(&mut self, atom: Node) -> Result<Node, PatternError> {
        let Some(c) = self.peek() else {
            return Ok(atom);
        };
        let (min, max) = match c {
            '*' => {
                self.pos += 1;
                (0, None)
            }
            '+' => {
                self.pos += 1;
                (1, None)
            }
            '?' => {
                self.pos += 1;
                (0, Some(1))
            }
            '{' => {
                let start = self.pos;
                self.pos += 1;
                let Some(min) = self.parse_number() else {
                    self.pos = start;
                    return Ok(atom);
                };
                let max = if self.peek() == Some(',') {
                    self.pos += 1;
                    self.parse_number()
                } else {
                    Some(min)
                };
                if self.peek() != Some('}') {
                    return self.error("unterminated {m,n} quantifier");
                }
                self.pos += 1;
                if let Some(max) = max {
                    if max < min {
                        return self.error("quantifier maximum is smaller than its minimum");
                    }
                }
                (min, max)
            }
            _ => return Ok(atom),
        };
        if matches!(atom, Node::Start | Node::End) {
            return self.error("a quantifier cannot apply to an anchor");
        }
        Ok(Node::Repeat {
            node: Box::new(atom),
            min,
            max,
        })
    }

    fn parse_number(&mut self) -> Option<usize> {
        let start = self.pos;
        let mut value = String::new();
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                value.push(c);
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return None;
        }
        value.parse::<usize>().ok()
    }

    fn parse_atom(&mut self) -> Result<Node, PatternError> {
        let Some(c) = self.bump() else {
            return self.error("unexpected end of pattern");
        };
        match c {
            '.' => Ok(Node::Any),
            '^' => Ok(Node::Start),
            '$' => Ok(Node::End),
            '(' => {
                if self.peek() == Some('?') {
                    // Only the non-capturing `(?:` form is supported; lookarounds are refused.
                    self.pos += 1;
                    if self.bump() != Some(':') {
                        return self.error("unsupported group `(?` construct (use `(?:` for non-capturing or `(` for a group)");
                    }
                }
                let inner = self.parse_alt()?;
                if self.bump() != Some(')') {
                    return self.error("unclosed group `(`");
                }
                Ok(inner)
            }
            '[' => self.parse_class(),
            '\\' => self.parse_escape(),
            '*' | '+' | '?' => self.error(format!("quantifier `{c}` has nothing to repeat")),
            ')' => self.error("unmatched closing `)`"),
            ']' | '}' => Ok(Node::Char(c)),
            other => Ok(Node::Char(other)),
        }
    }

    fn parse_escape(&mut self) -> Result<Node, PatternError> {
        let Some(c) = self.bump() else {
            return self.error("a trailing backslash escapes nothing");
        };
        Ok(match c {
            'd' => Node::Class {
                neg: false,
                items: vec![ClassItem::Digit],
            },
            'D' => Node::Class {
                neg: false,
                items: vec![ClassItem::NotDigit],
            },
            'w' => Node::Class {
                neg: false,
                items: vec![ClassItem::Word],
            },
            'W' => Node::Class {
                neg: false,
                items: vec![ClassItem::NotWord],
            },
            's' => Node::Class {
                neg: false,
                items: vec![ClassItem::Space],
            },
            'S' => Node::Class {
                neg: false,
                items: vec![ClassItem::NotSpace],
            },
            'n' => Node::Char('\n'),
            'r' => Node::Char('\r'),
            't' => Node::Char('\t'),
            other => Node::Char(other),
        })
    }

    fn parse_class(&mut self) -> Result<Node, PatternError> {
        let neg = if self.peek() == Some('^') {
            self.pos += 1;
            true
        } else {
            false
        };
        let mut items = Vec::new();
        let mut first = true;
        loop {
            let Some(c) = self.bump() else {
                return self.error("unclosed character class `[`");
            };
            if c == ']' && !first {
                break;
            }
            first = false;
            let item = if c == '\\' {
                let Some(escaped) = self.bump() else {
                    return self.error("a trailing backslash escapes nothing");
                };
                match escaped {
                    'd' => Some(ClassItem::Digit),
                    'D' => Some(ClassItem::NotDigit),
                    'w' => Some(ClassItem::Word),
                    'W' => Some(ClassItem::NotWord),
                    's' => Some(ClassItem::Space),
                    'S' => Some(ClassItem::NotSpace),
                    'n' => Some(ClassItem::Char('\n')),
                    'r' => Some(ClassItem::Char('\r')),
                    't' => Some(ClassItem::Char('\t')),
                    other => Some(ClassItem::Char(other)),
                }
            } else if c == ']' {
                // A `]` in the first position (after `[` or `[^`) is a literal.
                Some(ClassItem::Char(']'))
            } else {
                Some(ClassItem::Char(c))
            };
            let Some(item) = item else {
                return self.error("invalid escape in character class");
            };
            // A range: `a-z`, only when both sides are literal characters.
            if let ClassItem::Char(start) = item {
                if self.peek() == Some('-') {
                    // Look ahead for a non-`]` endpoint.
                    let dash_at = self.pos;
                    self.pos += 1;
                    match self.peek() {
                        Some(']') | None => {
                            // A trailing `-` is a literal.
                            self.pos = dash_at;
                            items.push(ClassItem::Char(start));
                        }
                        Some(_) => {
                            let Some(end_c) = self.bump() else {
                                return self.error("unclosed character class `[`");
                            };
                            let end = if end_c == '\\' {
                                let Some(escaped) = self.bump() else {
                                    return self.error("a trailing backslash escapes nothing");
                                };
                                match escaped {
                                    'n' => '\n',
                                    'r' => '\r',
                                    't' => '\t',
                                    other => other,
                                }
                            } else {
                                end_c
                            };
                            if fold(start) > fold(end) {
                                return self.error("character class range is reversed");
                            }
                            items.push(ClassItem::Range(start, end));
                        }
                    }
                    continue;
                }
            }
            items.push(item);
        }
        Ok(Node::Class { neg, items })
    }
}

impl Pattern {
    /// Compile a pattern. The match is always case-insensitive.
    pub fn compile(source: &str) -> Result<Pattern, PatternError> {
        let mut parser = Parser {
            chars: source.chars().collect(),
            pos: 0,
        };
        let root = parser.parse_alt()?;
        if parser.pos != parser.chars.len() {
            // parse_alt stops only at an unmatched `)`.
            return parser.error("unmatched closing `)`");
        }
        Ok(Pattern { root })
    }

    /// Whether the pattern matches anywhere in `text`.
    pub fn is_match(&self, text: &str) -> bool {
        let chars: Vec<char> = text.chars().take(MATCH_TEXT_MAX_CHARS).collect();
        let mut budget = STEP_BUDGET;
        for start in 0..=chars.len() {
            let ends = match_node(&self.root, &chars, start, &mut budget);
            if !ends.is_empty() {
                return true;
            }
            if budget == 0 {
                return false;
            }
        }
        false
    }
}

/// All positions reachable after matching `node` from `pos`; sorted and deduplicated so a node's
/// work is never repeated for the same position.
fn match_node(node: &Node, chars: &[char], pos: usize, budget: &mut usize) -> Vec<usize> {
    if *budget == 0 {
        return Vec::new();
    }
    *budget -= 1;
    match node {
        Node::Empty => vec![pos],
        Node::Char(c) => chars
            .get(pos)
            .filter(|actual| fold(**actual) == fold(*c))
            .map(|_| vec![pos + 1])
            .unwrap_or_default(),
        Node::Any => chars
            .get(pos)
            .filter(|actual| **actual != '\n')
            .map(|_| vec![pos + 1])
            .unwrap_or_default(),
        Node::Class { neg, items } => {
            let Some(c) = chars.get(pos) else {
                return Vec::new();
            };
            let hit = items.iter().any(|item| item.matches(*c));
            if hit != *neg {
                vec![pos + 1]
            } else {
                Vec::new()
            }
        }
        Node::Start => {
            if pos == 0 {
                vec![pos]
            } else {
                Vec::new()
            }
        }
        Node::End => {
            if pos == chars.len() {
                vec![pos]
            } else {
                Vec::new()
            }
        }
        Node::Seq(items) => {
            let mut positions = vec![pos];
            for item in items {
                let mut next: Vec<usize> = Vec::new();
                for current in &positions {
                    next.extend(match_node(item, chars, *current, budget));
                }
                next.sort_unstable();
                next.dedup();
                positions = next;
                if positions.is_empty() {
                    break;
                }
            }
            positions
        }
        Node::Alt(branches) => {
            let mut positions: Vec<usize> = Vec::new();
            for branch in branches {
                positions.extend(match_node(branch, chars, pos, budget));
            }
            positions.sort_unstable();
            positions.dedup();
            positions
        }
        Node::Repeat { node, min, max } => {
            let mut results: Vec<usize> = Vec::new();
            let mut frontier = vec![pos];
            let mut count = 0usize;
            if *min == 0 {
                results.push(pos);
            }
            loop {
                if let Some(max) = max {
                    if count >= *max {
                        break;
                    }
                }
                let mut next: Vec<usize> = Vec::new();
                for current in &frontier {
                    for reached in match_node(node, chars, *current, budget) {
                        // An empty-body repeat must not spin forever.
                        if reached != *current {
                            next.push(reached);
                        }
                    }
                }
                next.sort_unstable();
                next.dedup();
                if next.is_empty() {
                    break;
                }
                count += 1;
                if count >= *min {
                    results.extend(next.iter().copied());
                }
                frontier = next;
                if *budget == 0 {
                    break;
                }
            }
            results.sort_unstable();
            results.dedup();
            results
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yes(pattern: &str, text: &str) -> bool {
        Pattern::compile(pattern)
            .unwrap_or_else(|error| panic!("{pattern}: {error}"))
            .is_match(text)
    }

    #[test]
    fn literals_are_case_insensitive_and_substring() {
        assert!(yes("PASS", "all pass here"));
        assert!(yes("pass", "ALL PASS"));
        assert!(!yes("pass", "failed"));
        assert!(yes("", "anything"));
    }

    #[test]
    fn anchors_dot_and_classes_work() {
        assert!(yes("^ok$", "ok"));
        assert!(yes("^OK$", "Ok"));
        assert!(!yes("^ok$", "ok\n"));
        assert!(yes("a.c", "abc"));
        assert!(!yes("a.c", "a\nc"));
        assert!(yes("exit=\\d+", "exit=42"));
        assert!(!yes("exit=\\d+", "exit=abc"));
        assert!(yes("[A-C]", "b"));
        assert!(!yes("[^a-c]", "b"));
        assert!(yes("[^a-c]", "z"));
        assert!(yes("\\w+", "hello_1"));
        assert!(yes("\\s+", "a b"));
        assert!(yes("a|z", "zebra"));
    }

    #[test]
    fn quantifiers_and_groups_work() {
        assert!(yes("ab+c", "abbbc"));
        assert!(!yes("ab+c", "ac"));
        assert!(yes("ab*c", "ac"));
        assert!(yes("ab?c", "ac"));
        assert!(yes("(ab)+", "ababab"));
        assert!(yes("(?:ab|cd)+", "abcd"));
        assert!(yes("^a{2,3}$", "aaa"));
        assert!(!yes("^a{2,3}$", "aaaa"));
        assert!(yes("x{2,}", "xxx"));
        assert!(yes("(a|b)*c", "ababababc"));
    }

    #[test]
    fn invalid_patterns_are_errors() {
        for bad in ["(", "[abc", "a{2,1}", "*abc", "a{2", "[z-a]", "(?=x)"] {
            assert!(
                Pattern::compile(bad).is_err(),
                "{bad:?} must not compile silently"
            );
        }
    }
}
