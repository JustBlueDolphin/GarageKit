//! Minimal Lua lexical scanner for safe literal AddTextEntry edits.
use crate::{Error, Result};
#[derive(Clone)]
struct Token {
    start: usize,
    end: usize,
    quote: Option<u8>,
}
fn scan(s: &str) -> Result<Vec<Token>> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = if s.starts_with('\u{feff}') { 3 } else { 0 };
    fn long(b: &[u8], i: usize) -> Option<(usize, usize)> {
        if b.get(i) != Some(&b'[') {
            return None;
        }
        let mut j = i + 1;
        while b.get(j) == Some(&b'=') {
            j += 1;
        }
        (b.get(j) == Some(&b'[')).then_some((j + 1, j - i - 1))
    }
    while i < b.len() {
        if b[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        let comment = b.get(i..i + 2) == Some(b"--");
        if comment {
            i += 2;
        }
        if let Some((body, n)) = long(b, i) {
            let close = format!("]{}]", "=".repeat(n));
            let p = s[body..].find(&close).ok_or_else(|| {
                Error("The labels script has an unfinished long string or comment.".into())
            })?;
            i = body + p + close.len();
            if !comment {
                out.push(Token {
                    start,
                    end: i,
                    quote: None,
                });
            }
            continue;
        }
        if comment {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        let quote = if b[i] == b'\'' || b[i] == b'"' {
            let q = b[i];
            i += 1;
            loop {
                if i >= b.len() || b[i] == b'\n' || b[i] == b'\r' {
                    return Err(Error("The labels script has an unfinished string.".into()));
                }
                if b[i] == b'\\' {
                    i += 1;
                    if b.get(i) == Some(&b'\r') && b.get(i + 1) == Some(&b'\n') {
                        i += 1;
                    }
                    i += 1;
                    continue;
                }
                if b[i] == q {
                    i += 1;
                    break;
                }
                i += 1;
            }
            Some(q)
        } else {
            if b[i].is_ascii_alphabetic() || b[i] == b'_' {
                i += 1;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
            } else {
                i += s[i..].chars().next().unwrap().len_utf8();
            }
            None
        };
        out.push(Token {
            start,
            end: i,
            quote,
        });
    }
    let mut delimiters = Vec::new();
    let mut blocks = Vec::new();
    for t in &out {
        if t.quote.is_some() {
            continue;
        }
        let word = &s[t.start..t.end];
        if word.starts_with('[') && word.len() > 1 {
            continue;
        }
        match word {
            "(" | "[" | "{" => delimiters.push(word),
            ")" | "]" | "}" => {
                let expected = match word {
                    ")" => "(",
                    "]" => "[",
                    _ => "{",
                };
                if delimiters.pop() != Some(expected) {
                    return Err(Error("The labels script has unbalanced brackets.".into()));
                }
            }
            "function" | "if" | "do" | "repeat" => blocks.push(word),
            "end" => {
                if blocks.pop().is_none() {
                    return Err(Error("The labels script has an unmatched end.".into()));
                }
            }
            "until" => {
                if blocks.pop() != Some("repeat") {
                    return Err(Error("The labels script has an unmatched until.".into()));
                }
            }
            _ => {}
        }
    }
    if !delimiters.is_empty() || !blocks.is_empty() {
        return Err(Error(
            "The labels script has unfinished brackets or blocks.".into(),
        ));
    }
    Ok(out)
}
pub fn patch(text: &str, entries: &[(String, String)]) -> Result<String> {
    let mut out = text.to_string();
    for (key, value) in entries {
        let tokens = scan(&out)?;
        let mut edits = Vec::new();
        let mut last = None;
        let word = |i: usize| &out[tokens[i].start..tokens[i].end];
        for start in 0..tokens.len().saturating_sub(1) {
            if tokens[start].quote.is_some()
                || !matches!(word(start), "AddTextEntry" | "AddTextEntryByHash")
                || word(start + 1) != "("
            {
                continue;
            }
            let mut depth = 0;
            let mut comma = None;
            let mut end = None;
            for i in start + 1..tokens.len() {
                if tokens[i].quote.is_some() {
                    continue;
                }
                match word(i) {
                    "(" => depth += 1,
                    ")" => {
                        depth -= 1;
                        if depth == 0 {
                            end = Some(i);
                            break;
                        }
                    }
                    "," if depth == 1 && comma.is_none() => comma = Some(i),
                    _ => {}
                }
            }
            let (Some(comma), Some(end)) = (comma, end) else {
                continue;
            };
            let val = comma + 1;
            if val + 1 != end || tokens[val].quote.is_none() {
                continue;
            }
            last = Some(tokens[end].end);
            let call = &out[tokens[start].start..tokens[end].end];
            let hash = |s: &str| {
                if let Some(s) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
                    u32::from_str_radix(s, 16).ok()
                } else {
                    s.parse::<i64>().ok().map(|h| h as u32)
                }
                .unwrap_or_else(|| garagekit_meta::labels::joaat(s))
            };
            if garagekit_meta::labels::scan_lua(call)
                .iter()
                .any(|(k, _)| hash(k) == garagekit_meta::labels::joaat(key))
            {
                edits.push((
                    tokens[val].start + 1..tokens[val].end - 1,
                    super::patching::lua_escape(value, tokens[val].quote.unwrap() as char),
                ));
            }
        }
        if edits.is_empty() {
            let line = format!(
                "\nAddTextEntry('{}', '{}')\n",
                super::patching::lua_escape(key, '\''),
                super::patching::lua_escape(value, '\'')
            );
            out.insert_str(last.unwrap_or(out.len()), &line);
        } else {
            for (r, s) in edits.into_iter().rev() {
                out.replace_range(r, &s);
            }
        }
        scan(&out)?;
    }
    Ok(out)
}
