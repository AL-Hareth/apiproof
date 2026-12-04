//! Maps JSON pointers to line and column numbers in the source text.
//!
//! `serde_json::Value` carries no positions, so after a successful parse this
//! scanner walks the same text once and records where each object key (or
//! array element) starts. Diagnostics use it to report `line` and `column`.
//! It is only run on text that already parsed, so it stops quietly on
//! anything unexpected instead of reporting errors.

use std::collections::HashMap;

/// Pointer (RFC 6901) → 1-based (line, column). Columns count characters.
#[derive(Debug, Clone, Default)]
pub struct PositionIndex {
    map: HashMap<String, (usize, usize)>,
}

impl PositionIndex {
    /// Builds the index for `text`, which must be valid JSON.
    pub fn build(text: &str) -> Self {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut scanner = Scanner {
            chars: text.chars().collect(),
            pos: 0,
            line: 1,
            col: 1,
            map: HashMap::new(),
        };
        scanner.skip_ws();
        let start = (scanner.line, scanner.col);
        scanner.map.insert(String::new(), start);
        scanner.value(String::new());
        PositionIndex { map: scanner.map }
    }

    /// The position of `pointer`, or of its nearest ancestor that exists in
    /// the text (useful when the diagnostic is about a missing key).
    pub fn lookup(&self, pointer: &str) -> Option<(usize, usize)> {
        let mut current = pointer;
        loop {
            if let Some(position) = self.map.get(current) {
                return Some(*position);
            }
            // Move to the parent by dropping the last `/segment`. The root
            // pointer "" has no `/`, so the search ends there.
            let last_slash = current.rfind('/')?;
            current = &current[..last_slash];
        }
    }
}

/// Escapes one pointer segment (RFC 6901).
pub fn escape_segment(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

struct Scanner {
    chars: Vec<char>,
    pos: usize,
    line: usize,
    col: usize,
    map: HashMap<String, (usize, usize)>,
}

impl Scanner {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        if c == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(c)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.bump();
        }
    }

    fn value(&mut self, pointer: String) {
        self.skip_ws();
        match self.peek() {
            Some('{') => self.object(pointer),
            Some('[') => self.array(pointer),
            Some('"') => {
                self.string();
            }
            Some(_) => {
                while let Some(c) = self.peek() {
                    if matches!(c, ',' | '}' | ']' | ' ' | '\t' | '\n' | '\r') {
                        break;
                    }
                    self.bump();
                }
            }
            None => {}
        }
    }

    fn object(&mut self, pointer: String) {
        self.bump(); // {
        loop {
            self.skip_ws();
            match self.peek() {
                Some('}') => {
                    self.bump();
                    return;
                }
                Some('"') => {
                    let at = (self.line, self.col);
                    let key = self.string();
                    let child = format!("{pointer}/{}", escape_segment(&key));
                    self.map.insert(child.clone(), at);
                    self.skip_ws();
                    if self.peek() != Some(':') {
                        return;
                    }
                    self.bump();
                    self.value(child);
                    self.skip_ws();
                    if self.peek() == Some(',') {
                        self.bump();
                    }
                }
                _ => return,
            }
        }
    }

    fn array(&mut self, pointer: String) {
        self.bump(); // [
        let mut index = 0usize;
        loop {
            self.skip_ws();
            match self.peek() {
                Some(']') => {
                    self.bump();
                    return;
                }
                Some(_) => {
                    let child = format!("{pointer}/{index}");
                    self.map.insert(child.clone(), (self.line, self.col));
                    let before = self.pos;
                    self.value(child);
                    if self.pos == before {
                        return;
                    }
                    index += 1;
                    self.skip_ws();
                    if self.peek() == Some(',') {
                        self.bump();
                    }
                }
                None => return,
            }
        }
    }

    /// Reads a string literal and returns its decoded content.
    fn string(&mut self) -> String {
        self.bump(); // opening quote
        let mut out = String::new();
        while let Some(c) = self.bump() {
            match c {
                '"' => break,
                '\\' => match self.bump() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('r') => out.push('\r'),
                    Some('b') => out.push('\u{8}'),
                    Some('f') => out.push('\u{c}'),
                    Some('u') => {
                        let hi = self.hex4();
                        let code = if (0xD800..0xDC00).contains(&hi)
                            && self.peek() == Some('\\')
                            && self.chars.get(self.pos + 1) == Some(&'u')
                        {
                            self.bump();
                            self.bump();
                            let lo = self.hex4();
                            0x10000 + ((hi - 0xD800) << 10) + (lo.wrapping_sub(0xDC00) & 0x3FF)
                        } else {
                            hi
                        };
                        out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                    }
                    Some(other) => out.push(other),
                    None => break,
                },
                other => out.push(other),
            }
        }
        out
    }

    fn hex4(&mut self) -> u32 {
        let mut n = 0u32;
        for _ in 0..4 {
            let d = self.bump().and_then(|c| c.to_digit(16)).unwrap_or(0);
            n = n * 16 + d;
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_keys_and_elements() {
        let text = "{\n  \"a\": [1, {\"b/c\": true}],\n  \"\\u00e9\": null\n}";
        let idx = PositionIndex::build(text);
        assert_eq!(idx.lookup(""), Some((1, 1)));
        assert_eq!(idx.lookup("/a"), Some((2, 3)));
        assert_eq!(idx.lookup("/a/0"), Some((2, 9)));
        assert_eq!(idx.lookup("/a/1"), Some((2, 12)));
        assert_eq!(idx.lookup("/a/1/b~1c"), Some((2, 13)));
        assert_eq!(idx.lookup("/é"), Some((3, 3)));
    }

    #[test]
    fn missing_pointers_fall_back_to_the_nearest_ancestor() {
        let idx = PositionIndex::build("{\n  \"req\": {}\n}");
        assert_eq!(idx.lookup("/req/url"), Some((2, 3)));
    }
}
