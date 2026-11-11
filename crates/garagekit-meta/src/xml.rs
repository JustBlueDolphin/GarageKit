//! Lenient XML loading for `.meta` files from the wild, plus small node helpers.
//!
//! Car packs ship metas with a BOM, junk before the declaration, bare `&`, `--` inside comments,
//! or a second `<?xml ?>` from copy-pasting two files together. The game's parser shrugs most of
//! that off, so we repair the same things (and say we did) instead of refusing the file.

use roxmltree::{Document, Node, ParsingOptions};
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct Loaded {
    /// The text that parsed (original, or repaired).
    pub text: String,
    /// What we had to fix to read it, in plain English. Empty if the file was clean.
    pub repairs: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct XmlError {
    pub message: String,
    pub line: u32,
    pub col: u32,
}

fn opts<'a>() -> ParsingOptions<'a> {
    ParsingOptions { allow_dtd: true, nodes_limit: 4_000_000, ..Default::default() }
}

/// Parse `raw` (bytes of a .meta), repairing common breakage if needed.
pub fn load(raw: &[u8]) -> Result<Loaded, XmlError> {
    let text = decode_text(raw);
    let mut repairs = Vec::new();
    match Document::parse_with_options(&text, opts()) {
        Ok(_) => return Ok(Loaded { text, repairs }),
        Err(first) => {
            let fixed = repair(&text, &mut repairs);
            match Document::parse_with_options(&fixed, opts()) {
                Ok(_) if !repairs.is_empty() => Ok(Loaded { text: fixed, repairs }),
                _ => {
                    let pos = first.pos();
                    Err(XmlError { message: first.to_string(), line: pos.row, col: pos.col })
                }
            }
        }
    }
}

/// The text of a .meta as [`load`] sees it before any repair: UTF-16 or UTF-8, BOM removed.
pub fn decode_text(raw: &[u8]) -> String {
    let mut text = decode(raw);
    if text.starts_with('\u{feff}') {
        text.remove(0);
    }
    text
}

fn decode(raw: &[u8]) -> String {
    // UTF-16 LE/BE with BOM (some editors save metas like that).
    if raw.len() >= 2 && (raw[0] == 0xFF && raw[1] == 0xFE || raw[0] == 0xFE && raw[1] == 0xFF) {
        let le = raw[0] == 0xFF;
        let units: Vec<u16> = raw[2..]
            .chunks_exact(2)
            .map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) })
            .collect();
        return String::from_utf16_lossy(&units);
    }
    String::from_utf8_lossy(raw).into_owned()
}

fn repair(src: &str, repairs: &mut Vec<String>) -> String {
    let mut s = src.to_string();

    // Junk (or just spaces, which XML forbids before <?xml) before the first tag.
    if let Some(first_lt) = s.find('<')
        && first_lt > 0
    {
        let junk = !s[..first_lt].trim().is_empty();
        s.drain(..first_lt);
        repairs.push(if junk { "removed text before the first tag" } else { "removed spaces before <?xml?>" }.into());
    }

    // Extra <?xml ... ?> declarations after the start.
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    let mut seen_decl = false;
    let mut dropped = 0;
    while let Some(i) = rest.find("<?xml") {
        let before = &rest[..i];
        let at_start = out.trim().is_empty() && before.trim().is_empty();
        out.push_str(before);
        let end = rest[i..].find("?>").map(|e| i + e + 2).unwrap_or(rest.len());
        if at_start && !seen_decl {
            out.push_str(&rest[i..end]);
            seen_decl = true;
        } else {
            dropped += 1;
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    if dropped > 0 {
        repairs.push(format!("removed {dropped} extra <?xml?> line(s) in the middle of the file"));
    }
    s = out;

    // `--` inside comments is illegal XML but common ("<!-- ---- REAR ---- -->").
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    let mut fixed_comments = 0;
    while let Some(i) = rest.find("<!--") {
        out.push_str(&rest[..i]);
        let body_start = i + 4;
        let Some(end_rel) = rest[body_start..].find("-->") else {
            out.push_str(&rest[i..]);
            rest = "";
            break;
        };
        let body = &rest[body_start..body_start + end_rel];
        let mut clean = body.replace("--", "- ");
        if clean.ends_with('-') {
            clean.push(' ');
        }
        if clean != body {
            fixed_comments += 1;
        }
        out.push_str("<!--");
        out.push_str(&clean);
        out.push_str("-->");
        rest = &rest[body_start + end_rel + 3..];
    }
    out.push_str(rest);
    if fixed_comments > 0 {
        repairs.push(format!("fixed {fixed_comments} comment(s) containing \"--\""));
    }
    s = out;

    // Bare & that isn't an entity.
    let mut out = String::with_capacity(s.len());
    let mut amps = 0;
    let mut rest = s.as_str();
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        if is_entity(&rest[i + 1..]) {
            out.push('&');
        } else {
            out.push_str("&amp;");
            amps += 1;
        }
        rest = &rest[i + 1..];
    }
    out.push_str(rest);
    if amps > 0 {
        repairs.push(format!("escaped {amps} bare '&' character(s)"));
    }
    if Document::parse_with_options(&out, opts()).is_err() {
        out = balance_tags(&out, repairs);
    }
    out
}

/// `tail` is what follows an `&`: is it `amp;`, `#123;`, `#x1F;`...? Only looks a few bytes ahead, so a
/// file that is one long run of `&` stays linear.
fn is_entity(tail: &str) -> bool {
    let Some(semi) = tail.bytes().take(12).position(|b| b == b';') else { return false };
    let name = &tail[..semi];
    if matches!(name, "amp" | "lt" | "gt" | "quot" | "apos") {
        return true;
    }
    let code = match name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
        Some(h) => u32::from_str_radix(h, 16).ok(),
        None => name.strip_prefix('#').filter(|d| d.bytes().all(|b| b.is_ascii_digit())).and_then(|d| d.parse().ok()),
    };
    // XML 1.0 `Char`: anything else (&#0;, &#xD800;) makes the parser reject the whole file.
    code.is_some_and(|c| matches!(c, 0x9 | 0xA | 0xD | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF))
}

/// Close tags that were left open (`<Item>` missing its `</Item>`), drop stray closing tags,
/// the way a browser would. Only used when the file doesn't parse otherwise.
fn balance_tags(s: &str, repairs: &mut Vec<String>) -> String {
    let mut out = String::with_capacity(s.len() + 64);
    let mut stack: Vec<&str> = Vec::new();
    // How many times each name is open right now, so a stray closer is rejected without a scan.
    let mut open: HashMap<&str, usize> = HashMap::new();
    let (mut added, mut first_added): (usize, Option<(String, usize)>) = (0, None);
    let mut dropped = 0;
    let mut i = 0;
    let line_at = |pos: usize| s[..pos].bytes().filter(|&b| b == b'\n').count() + 1;
    // Only the first closer's line is ever reported, so only that one pays for counting lines.
    let mut close = |out: &mut String, name: &str, at: usize| {
        out.push_str("</");
        out.push_str(name);
        out.push('>');
        added += 1;
        if first_added.is_none() {
            first_added = Some((name.to_string(), line_at(at)));
        }
    };
    while let Some(rel) = s[i..].find('<') {
        let lt = i + rel;
        out.push_str(&s[i..lt]);
        let rest = &s[lt..];
        // Comments, CDATA, declarations, PIs: copy through untouched.
        let skip_to = if rest.starts_with("<!--") {
            rest.find("-->").map(|e| e + 3)
        } else if rest.starts_with("<![CDATA[") {
            rest.find("]]>").map(|e| e + 3)
        } else if rest.starts_with("<?") || rest.starts_with("<!") {
            rest.find('>').map(|e| e + 1)
        } else {
            None
        };
        if let Some(n) = skip_to {
            out.push_str(&rest[..n]);
            i = lt + n;
            continue;
        }
        let Some(gt) = rest.find('>') else {
            out.push_str(rest);
            i = s.len();
            break;
        };
        let tag = &rest[..=gt];
        i = lt + gt + 1;
        if let Some(name) = tag.strip_prefix("</") {
            let name = name.trim_end_matches('>').trim();
            if open.get(name).is_some_and(|&n| n > 0) {
                while let Some(top) = stack.pop() {
                    if let Some(n) = open.get_mut(top) {
                        *n -= 1;
                    }
                    if top == name {
                        break;
                    }
                    close(&mut out, top, lt);
                }
                out.push_str(tag);
            } else {
                dropped += 1;
            }
        } else {
            let name_end = tag[1..].find(|c: char| c.is_whitespace() || c == '>' || c == '/').map(|e| e + 1).unwrap_or(tag.len() - 1);
            let name = &tag[1..name_end];
            if !tag.ends_with("/>") && !name.is_empty() {
                stack.push(name);
                *open.entry(name).or_default() += 1;
            }
            out.push_str(tag);
        }
    }
    if i < s.len() {
        out.push_str(&s[i..]);
    }
    while let Some(top) = stack.pop() {
        close(&mut out, top, s.len());
    }
    if let Some((first, line)) = first_added {
        repairs.push(format!("added {added} missing closing tag(s), first </{first}> at line {line}"));
    }
    if dropped > 0 {
        repairs.push(format!("removed {dropped} closing tag(s) that had no opening tag"));
    }
    out
}

pub fn parse(text: &str) -> Option<Document<'_>> {
    Document::parse_with_options(text, opts()).ok()
}

/// First child element with this tag name (case-insensitive: metas are written by hand).
pub fn child<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| c.is_element() && c.tag_name().name().eq_ignore_ascii_case(name))
}

pub fn children<'a, 'i>(n: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    n.children().filter(move |c| c.is_element() && c.tag_name().name().eq_ignore_ascii_case(name))
}

/// `<Item>` children of the child `name`.
pub fn items<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Vec<Node<'a, 'i>> {
    child(n, name).map(|c| children(c, "Item").collect()).unwrap_or_default()
}

/// All the text directly inside `n`, comments and processing instructions skipped (`roxmltree`'s own
/// `Node::text` gives nothing when a comment comes first: `<modelName><!-- x -->car</modelName>`).
pub fn node_text(n: Node) -> String {
    n.children().filter(|c| c.is_text()).filter_map(|c| c.text()).collect()
}

/// Trimmed text of child `name`, None when missing or empty.
pub fn text(n: Node, name: &str) -> Option<String> {
    let t = node_text(child(n, name)?).trim().to_string();
    (!t.is_empty()).then_some(t)
}

/// `value="..."` attribute of child `name`.
pub fn value(n: Node, name: &str) -> Option<String> {
    child(n, name)?.attribute("value").map(|v| v.trim().to_string())
}

/// Byte offset -> 1-based line in O(log n). (`Document::text_pos_at` rescans from the top of the
/// file on every call, which is quadratic over a meta with thousands of items.)
pub struct Lines(Vec<usize>);

impl Lines {
    pub fn new(text: &str) -> Lines {
        Lines(std::iter::once(0).chain(text.bytes().enumerate().filter(|&(_, b)| b == b'\n').map(|(i, _)| i + 1)).collect())
    }
    pub fn at(&self, pos: usize) -> u32 {
        self.0.partition_point(|&start| start <= pos) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repairs_common_breakage() {
        let raw = "\u{feff}junk\n<?xml version=\"1.0\"?>\n<A>\n<!-- -- REAR -- -->\n<B>Fish & Chips</B>\n<?xml version=\"1.0\"?>\n<C>&amp;</C>\n</A>";
        let l = load(raw.as_bytes()).expect("repairable");
        assert_eq!(l.repairs.len(), 4, "{:?}", l.repairs);
        let doc = parse(&l.text).unwrap();
        let root = doc.root_element();
        assert_eq!(text(root, "b").as_deref(), Some("Fish & Chips"));
        assert_eq!(text(root, "C").as_deref(), Some("&"));
    }

    #[test]
    fn clean_file_has_no_repairs_and_bad_file_errors() {
        assert!(load(b"<A><B value=\"1\"/></A>").unwrap().repairs.is_empty());
        let e = load(b"<A>\n<B x=1></B></A>").unwrap_err();
        assert_eq!(e.line, 2);
    }

    #[test]
    fn closes_unclosed_items() {
        let raw = "   <?xml version=\"1.0\"?>\n<A>\n<H>\n<Item>\n<n>CAR</n>\n</H>\n</A>";
        let l = load(raw.as_bytes()).expect("repairable");
        assert_eq!(l.repairs, vec!["removed spaces before <?xml?>", "added 1 missing closing tag(s), first </Item> at line 6"]);
        let doc = parse(&l.text).unwrap();
        let item = child(child(doc.root_element(), "H").unwrap(), "Item").unwrap();
        assert_eq!(text(item, "n").as_deref(), Some("CAR"));
    }

    #[test]
    fn utf16() {
        let s: Vec<u8> = [0xFFu8, 0xFE].into_iter().chain("<A>x</A>".encode_utf16().flat_map(|u| u.to_le_bytes())).collect();
        let l = load(&s).unwrap();
        assert_eq!(l.text, "<A>x</A>");
    }
}
