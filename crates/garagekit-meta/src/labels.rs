//! Display names: `AddTextEntry('GAMENAME', 'Nice Name')` and friends in a resource's Lua, and
//! `dlctext.meta`. Keys are matched case-insensitively and by joaat hash, like the game does.

use std::collections::HashMap;

/// Jenkins one-at-a-time hash over the lowercase string (GTA's `GetHashKey`).
pub fn joaat(s: &str) -> u32 {
    let mut h: u32 = 0;
    for b in s.bytes() {
        h = h.wrapping_add(b.to_ascii_lowercase() as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

#[derive(Debug, Clone, Default)]
pub struct LabelIndex {
    by_hash: HashMap<u32, String>,
}

impl LabelIndex {
    pub fn insert_key(&mut self, key: &str, text: String) {
        let key = key.trim();
        let hash = parse_hash_literal(key).unwrap_or_else(|| joaat(key));
        self.by_hash.entry(hash).or_insert(text);
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.by_hash.get(&joaat(key)).map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.by_hash.len()
    }
    pub fn is_empty(&self) -> bool {
        self.by_hash.is_empty()
    }

    /// Scan Lua source for label registrations.
    pub fn add_lua(&mut self, src: &str) {
        for (key, text) in scan_lua(src) {
            self.insert_key(&key, text);
        }
    }
}

/// "0x1A2B3C4D" or a decimal hash (possibly negative, as signed int).
fn parse_hash_literal(s: &str) -> Option<u32> {
    if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return u32::from_str_radix(h, 16).ok();
    }
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
        return s.parse::<i64>().ok().map(|v| v as u32);
    }
    None
}

/// Returns `(key, text)` pairs from AddTextEntry / AddTextEntryByHash calls. Calls inside Lua
/// comments don't count, and a text that isn't one plain string literal (`'a' .. b`) is skipped
/// rather than registered half-read.
pub fn scan_lua(src: &str) -> Vec<(String, String)> {
    let src = blank_comments(src);
    let src = src.as_str();
    let mut out = Vec::new();
    for (call, by_hash) in [("AddTextEntryByHash", true), ("AddTextEntry", false)] {
        let mut rest = src;
        while let Some(i) = rest.find(call) {
            let after = &rest[i + call.len()..];
            rest = after;
            // AddTextEntry must not match the prefix of AddTextEntryByHash.
            if !by_hash && after.starts_with("ByHash") {
                continue;
            }
            let Some(args) = after.trim_start().strip_prefix('(') else { continue };
            let Some((key, after_key)) = take_arg(args, MAX_KEY, false) else { continue };
            let Some(after_comma) = after_key.trim_start().strip_prefix(',') else { continue };
            let Some((Arg::Str(text), after_text)) = take_arg(after_comma, MAX_TEXT, true) else { continue };
            if !matches!(after_text.trim_start().chars().next(), Some(')' | ',')) {
                continue;
            }
            let key = match key {
                Arg::Str(k) => k,
                Arg::Raw(r) => match raw_key(&r) {
                    Some(k) => k,
                    None => continue,
                },
            };
            if !key.is_empty() {
                out.push((key, text));
            }
        }
    }
    out
}

/// Longest key / text we look for. Real labels are a few dozen characters; the cap keeps a file
/// full of unterminated `AddTextEntry('` openers on one line from being scanned quadratically.
/// shortcut: a label text over 1024 bytes (key over 128) is ignored, raise the caps if long ones matter.
const MAX_KEY: usize = 128;
const MAX_TEXT: usize = 1024;

/// An unquoted key: `GetHashKey('x')` / `joaat("x")` / `` `x` `` / `0x1A2B` / `12345`. A variable
/// (`GetHashKey(model)`) can't be resolved statically, so it gives no key.
fn raw_key(r: &str) -> Option<String> {
    let r = r.trim();
    if let Some(inner) = r.strip_prefix('`').and_then(|x| x.strip_suffix('`')) {
        return Some(inner.trim().to_string());
    }
    if let Some((f, args)) = r.split_once('(')
        && f.trim().bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
    {
        let inner = args.trim().strip_suffix(')')?.trim();
        let q = inner.chars().next().filter(|&c| c == '\'' || c == '"')?;
        return inner.strip_prefix(q)?.strip_suffix(q).map(str::to_string);
    }
    (parse_hash_literal(r).is_some()).then(|| r.to_string())
}

/// `src` with every Lua comment overwritten by spaces (newlines kept), so scanning can't see
/// registrations that are commented out. Strings are skipped so a `--` inside one isn't a comment.
fn blank_comments(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = b.to_vec();
    let blank = |out: &mut [u8], from: usize, to: usize| {
        for c in &mut out[from..to] {
            if *c != b'\n' {
                *c = b' ';
            }
        }
    };
    // `[==[` at `i`: (level, index just past the opener).
    let long_open = |i: usize| -> Option<(usize, usize)> {
        let mut j = i + 1;
        while b.get(j) == Some(&b'=') {
            j += 1;
        }
        (b.get(i) == Some(&b'[') && b.get(j) == Some(&b'[')).then_some((j - i - 1, j + 1))
    };
    let long_end = |from: usize, level: usize| -> usize {
        let mut close = vec![b']'];
        close.extend(std::iter::repeat_n(b'=', level));
        close.push(b']');
        src[from..].find(std::str::from_utf8(&close).unwrap_or("]]")).map(|e| from + e + close.len()).unwrap_or(b.len())
    };
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'-' if b.get(i + 1) == Some(&b'-') => {
                let end = match long_open(i + 2) {
                    Some((level, body)) => long_end(body, level),
                    None => b[i..].iter().position(|&c| c == b'\n').map_or(b.len(), |e| i + e),
                };
                blank(&mut out, i, end);
                i = end;
            }
            q @ (b'\'' | b'"') => {
                i += 1;
                while i < b.len() && b[i] != q && b[i] != b'\n' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b'[' => match long_open(i) {
                Some((level, body)) => i = long_end(body, level),
                None => i += 1,
            },
            _ => i += 1,
        }
    }
    // Only ASCII bytes were overwritten, in runs that start and end on ASCII, so this stays valid UTF-8.
    String::from_utf8(out).unwrap_or_else(|_| src.to_string())
}

enum Arg {
    Str(String),
    Raw(String),
}

/// One argument starting at `s`, looking at most `max` bytes ahead. `quoted_only` refuses anything
/// but a string literal right away (the text of a label must be one).
fn take_arg(s: &str, max: usize, quoted_only: bool) -> Option<(Arg, &str)> {
    let s = s.trim_start();
    let q = s.chars().next()?;
    if q == '"' || q == '\'' {
        let mut out = String::new();
        let mut chars = s[1..].char_indices();
        while let Some((i, c)) = chars.next() {
            if i > max {
                return None;
            }
            if c == '\\' {
                if let Some((_, n)) = chars.next() {
                    out.push(match n {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        other => other,
                    });
                }
            } else if c == q {
                return Some((Arg::Str(out), &s[1 + i + 1..]));
            } else if c == '\n' {
                return None;
            } else {
                out.push(c);
            }
        }
        None
    } else if quoted_only {
        None
    } else {
        // Unquoted: up to the comma at depth 0.
        let mut depth = 0;
        for (i, c) in s.char_indices() {
            if i > max {
                return None;
            }
            match c {
                '(' => depth += 1,
                ')' if depth == 0 => return Some((Arg::Raw(s[..i].trim().to_string()), &s[i..])),
                ')' => depth -= 1,
                ',' if depth == 0 => return Some((Arg::Raw(s[..i].trim().to_string()), &s[i..])),
                '\n' => return None,
                _ => {}
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joaat_known_values() {
        assert_eq!(joaat("adder"), 0xB779A091);
        assert_eq!(joaat("ADDER"), 0xB779A091);
    }

    #[test]
    fn scans_all_label_styles() {
        let src = r#"Citizen.CreateThread(function()
            AddTextEntry("bulletgts", "Bullet GTS")
            AddTextEntry('0x05BB8E20', 'Debadge Rear')
            AddTextEntryByHash(GetHashKey('mycar'), "My Car")
            AddTextEntryByHash(0xB779A091, "Adder Custom")
            AddTextEntryByHash(`zentorno`, 'Zentorno \'R\'')
        end)"#;
        let mut idx = LabelIndex::default();
        idx.add_lua(src);
        assert_eq!(idx.get("BULLETGTS"), Some("Bullet GTS"));
        assert_eq!(idx.get("mycar"), Some("My Car"));
        assert_eq!(idx.get("adder"), Some("Adder Custom"));
        assert_eq!(idx.get("zentorno"), Some("Zentorno 'R'"));
        assert_eq!(idx.len(), 5);
    }
}
