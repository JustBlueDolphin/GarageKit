//! Surgical metadata edits. Kit spans come from garagekit-meta; copied items retain all other fields.
use crate::{Error, Result};
use roxmltree::Document;
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
fn field(block: &str, tag: &str, value: &str) -> Result<String> {
    let doc = Document::parse(block).map_err(|e| Error(e.to_string()))?;
    let value = escape(value);
    let n = doc.root_element().children().find(|n| n.has_tag_name(tag));
    let mut out = block.to_string();
    if let Some(n) = n {
        out.replace_range(n.range(), &format!("<{tag}>{value}</{tag}>"));
    } else {
        let p = block
            .rfind("</Item>")
            .ok_or_else(|| Error("The livery entry is incomplete.".into()))?;
        out.insert_str(p, &format!("<{tag}>{value}</{tag}>"));
    }
    Ok(out)
}
/// Patch one kit, using its existing byte span. `old` is None for an addition.
pub fn patch_kit(
    text: &str,
    span: std::ops::Range<usize>,
    template: &str,
    entries: &[(Option<String>, String, String)],
) -> Result<String> {
    let block = text
        .get(span.clone())
        .ok_or_else(|| Error("The mod kit changed. Scan the resource again.".into()))?;
    let doc =
        Document::parse(block).map_err(|e| Error(format!("Couldn't read the mod kit: {e}")))?;
    let visible = doc
        .root_element()
        .children()
        .find(|n| n.has_tag_name("visibleMods"))
        .ok_or_else(|| Error("This mod kit has no visible livery entries.".into()))?;
    let items: Vec<_> = visible
        .children()
        .filter(|n| n.has_tag_name("Item"))
        .collect();
    let model = |n: &roxmltree::Node| {
        n.children()
            .find(|c| c.has_tag_name("modelName"))
            .and_then(|n| n.text())
            .unwrap_or("")
            .to_string()
    };
    let source = items
        .iter()
        .find(|n| model(n).eq_ignore_ascii_case(template))
        .ok_or_else(|| Error("The template's mod kit entry is missing.".into()))?;
    let mut edits = Vec::new();
    let mut additions = String::new();
    let mut taken: std::collections::HashSet<String> = items
        .iter()
        .map(|n| model(n).to_ascii_lowercase())
        .collect();
    for (old, name, label) in entries {
        if old.is_none() && !taken.insert(name.to_ascii_lowercase()) {
            return Err(Error(format!(
                "The mod kit already contains {name}. Choose Replace to update it."
            )));
        }
        let n = if let Some(old) = old {
            items
                .iter()
                .find(|n| model(n).eq_ignore_ascii_case(old))
                .ok_or_else(|| Error("The livery to replace is missing from its mod kit.".into()))?
        } else {
            source
        };
        let copy = field(
            &field(&block[n.range()], "modelName", name)?,
            "modShopLabel",
            label,
        )?;
        if old.is_some() {
            edits.push((n.range(), copy));
        } else {
            additions.push_str("\n");
            additions.push_str(&copy);
        }
    }
    if !additions.is_empty() {
        let p = block[..visible.range().end]
            .rfind("</visibleMods>")
            .ok_or_else(|| Error("The visible mods list is incomplete.".into()))?;
        additions.push('\n');
        edits.push((p..p, additions));
    }
    edits.sort_by_key(|e| std::cmp::Reverse(e.0.start));
    let mut patched = block.to_string();
    for (r, s) in edits {
        patched.replace_range(r, &s);
    }
    let mut out = text.to_string();
    out.replace_range(span, &patched);
    Ok(out)
}
pub(crate) fn lua_escape(s: &str, quote: char) -> String {
    s.replace('\\', "\\\\")
        .replace(quote, &format!("\\{quote}"))
        .replace('\r', "\\r")
        .replace('\n', "\\n")
        .replace('\0', "\\000")
}
/// Update existing entries in place and add new ones immediately after a registration (inside its thread).
pub fn patch_lua(text: &str, entries: &[(String, String)]) -> Result<String> {
    crate::lua::patch(text, entries)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replaces_hashed_registrations_in_their_original_thread() {
        let s = "CreateThread(function()\nAddTextEntryByHash(GetHashKey('MEDBISON_LIV1'), \"Old\")\nend)";
        let out = patch_lua(
            s,
            &[
                ("MEDBISON_LIV1".into(), "New".into()),
                ("MEDBISON_LIV2".into(), "Next".into()),
            ],
        )
        .unwrap();
        assert!(out.contains("GetHashKey('MEDBISON_LIV1'), \"New\""));
        assert!(out.find("'MEDBISON_LIV2'").unwrap() < out.find("end)").unwrap());
        let mut labels = garagekit_meta::labels::LabelIndex::default();
        labels.add_lua(&out);
        assert_eq!(labels.get("MEDBISON_LIV1"), Some("New"));
    }
    #[test]
    fn multiline_and_commented_registrations_are_safe() {
        let s = "CreateThread(function()\nAddTextEntry('OLD',\n 'Old')\nend)\n--[=[\nAddTextEntry('FAKE', 'Fake')\n]=]\n";
        let out = patch_lua(s, &[("NEW".into(), "New".into())]).unwrap();
        assert!(out.contains("AddTextEntry('OLD',\n 'Old')\nAddTextEntry('NEW', 'New')"));
        assert!(out.contains("--[=[\nAddTextEntry('FAKE', 'Fake')\n]=]"));
        assert!(out.find("'NEW'").unwrap() < out.find("end)").unwrap());
        let comment_only = "--[[\nAddTextEntry('OLD', 'Old')\n]]\n";
        assert!(
            patch_lua(comment_only, &[("NEW".into(), "New".into())])
                .unwrap()
                .starts_with(comment_only)
        );
        assert!(patch_lua("AddTextEntry('OLD', 'Old'", &[("NEW".into(), "New".into())]).is_err());
    }
    #[test]
    fn missing_stream_file_does_not_allow_duplicate_kit_model() {
        let s = "<Item><visibleMods><Item><modelName>car_liv1</modelName></Item><Item><modelName>CAR_LIV2</modelName></Item></visibleMods></Item>";
        assert!(
            patch_kit(
                s,
                0..s.len(),
                "car_liv1",
                &[(None, "car_liv2".into(), "New".into())]
            )
            .unwrap_err()
            .to_string()
            .contains("Replace")
        );
    }
    #[test]
    fn verbatim_kit_and_replace() {
        let s = "<Item><kitName>x</kitName><visibleMods><Item custom='yes'><modelName>liv1</modelName><!--keep--><modShopLabel /><type>VMT_LIVERY_MOD</type><bone>odd</bone></Item></visibleMods></Item>";
        let o = patch_kit(
            s,
            0..s.len(),
            "liv1",
            &[(None, "liv2".into(), "A&B".into())],
        )
        .unwrap();
        assert!(o.contains("<modShopLabel>A&amp;B</modShopLabel>"));
        assert_eq!(o.matches("<!--keep-->").count(), 2);
        assert_eq!(
            Document::parse(&o)
                .unwrap()
                .descendants()
                .filter(|n| n.has_tag_name("bone"))
                .count(),
            2
        );
    }
    #[test]
    fn names_inside_thread() {
        let s = "CreateThread(function()\n AddTextEntry('OLD', 'Old')\nend)\n";
        let o = patch_lua(
            s,
            &[
                ("OLD".into(), "It's new".into()),
                ("NEW".into(), "Name".into()),
            ],
        )
        .unwrap();
        assert!(o.contains("It\\'s new"));
        assert!(o.find("'NEW'").unwrap() < o.find("end)").unwrap());
        assert_eq!(garagekit_meta::labels::scan_lua(&o).len(), 2);
    }
}
