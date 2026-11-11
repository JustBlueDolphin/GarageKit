//! One test per bug the robustness work found. Each failed against the code before the fix.

mod common;

use common::*;
use garagekit_meta::labels::{LabelIndex, scan_lua};
use garagekit_meta::manifest;
use garagekit_meta::metas;
use garagekit_meta::xml;
use std::time::Instant;

fn fast(what: &str, f: impl FnOnce()) {
    let t = Instant::now();
    f();
    let el = t.elapsed();
    assert!(el < limit(), "{what} took {el:?}");
}

// ---- xml.rs ------------------------------------------------------------------------------

/// A file that is one long run of `&` used to rescan the whole rest of the file for each one: minutes.
#[test]
fn bare_ampersand_run_is_linear() {
    let mut raw = b"<A>".to_vec();
    raw.extend(std::iter::repeat_n(b'&', 1_500_000));
    raw.extend(b"</A>");
    fast("1.5 MB of '&'", || {
        let l = xml::load(&raw).expect("every & can be escaped");
        assert!(l.repairs.iter().any(|r| r.contains("bare '&'")));
    });
}

#[test]
fn numeric_entities_are_checked_not_just_shaped_like_entities() {
    // &#0; and &#xD800; aren't legal XML characters: they get escaped like any other stray &.
    let l = xml::load(b"<A>&#0; &#xD800; &#x41; &#66; &#; &#x; &#12a;</A>").expect("repairable");
    assert!(l.text.contains("&amp;#0;") && l.text.contains("&amp;#xD800;") && l.text.contains("&amp;#;") && l.text.contains("&amp;#12a;"), "{}", l.text);
    assert!(l.text.contains("&#x41;") && l.text.contains("&#66;"), "{}", l.text);
    assert_eq!(xml::parse(&l.text).unwrap().root_element().text(), Some("&#0; &#xD800; A B &#; &#x; &#12a;"));
}

/// Every unclosed `<a>` counted the lines of the whole file again; every stray closer scanned the open stack.
#[test]
fn tag_balancing_is_linear() {
    fast("100k unclosed tags", || {
        let raw = format!("<R>\n{}", "<a>\n".repeat(100_000));
        let r = xml::load(raw.as_bytes());
        // Too deep for the parser is a fine answer; hanging is not.
        if let Err(e) = r {
            assert!(e.line >= 1);
        }
    });
    fast("100k stray closers under 50k open tags", || {
        let raw = format!("<R>{}{}", "<a>".repeat(50_000), "</b>".repeat(100_000));
        let _ = xml::load(raw.as_bytes());
    });
    // And the report is unchanged: how many were added and where the first one was.
    let l = xml::load(b"<R>\n<a>\n<b>\n<c>\n</R>").unwrap();
    assert_eq!(l.repairs, vec!["added 3 missing closing tag(s), first </c> at line 5"], "{:?}", l.repairs);
}

/// `Document::text_pos_at` rescans from the top for each item: quadratic over a big meta.
#[test]
fn reading_a_meta_with_200k_items_is_linear() {
    let items: String = (0..200_000).map(|i| format!("<Item><modelName>car{i}</modelName></Item>\n")).collect();
    let raw = format!("<CVehicleModelInfo__InitDataList><InitDatas>\n{items}</InitDatas></CVehicleModelInfo__InitDataList>");
    fast("200k vehicles", || {
        let m = metas::read("vehicles.meta", raw.as_bytes());
        assert_eq!(m.data.vehicles.len(), 200_000);
        assert_eq!(m.data.vehicles[0].line, 2);
        assert_eq!(m.data.vehicles[199_999].line, 200_001);
    });
}

#[test]
fn line_index_agrees_with_roxmltree() {
    let mut rng = Rng::new(seed() ^ 0x55);
    let parts = ["<a>", "</a>", "\n", "\r\n", "x", " ", "<b/>", "<!-- c -->", "é"];
    for _ in 0..2_000 {
        let text: String = (0..rng.below(40)).map(|_| *rng.pick(&parts)).collect();
        let src = format!("<r>{text}</r>");
        let Some(doc) = xml::parse(&src) else { continue };
        let lines = xml::Lines::new(&src);
        for n in doc.descendants().filter(|n| n.is_element()) {
            assert_eq!(lines.at(n.range().start), doc.text_pos_at(n.range().start).row, "{src:?}");
        }
    }
}

/// `Node::text` is None when a comment precedes the text, which silently dropped the car.
#[test]
fn comments_inside_values_do_not_hide_them() {
    let v = br#"<CVehicleModelInfo__InitDataList><InitDatas><Item>
        <modelName><!-- the spawn name -->mycar</modelName>
        <txdName>my<!-- x -->car</txdName>
        <flags><!--a--> F1 <![CDATA[F2]]> </flags>
    </Item></InitDatas></CVehicleModelInfo__InitDataList>"#;
    let m = metas::read("vehicles.meta", v);
    let e = &m.data.vehicles[0];
    assert_eq!((e.model_name.as_str(), e.txd_name.as_deref()), ("mycar", Some("mycar")));
    assert_eq!(e.flags, vec!["F1", "F2"]);
    let h = br#"<CHandlingDataMgr><HandlingData><Item><handlingName>H</handlingName><strModelFlags><!--c-->440010</strModelFlags></Item></HandlingData></CHandlingDataMgr>"#;
    assert_eq!(metas::read("handling.meta", h).data.handling[0].fields, vec![("strModelFlags".to_string(), "440010".to_string())]);
    let k = br#"<CVehicleModelInfoVariation><variationData><Item><modelName>c</modelName><kits><Item><!--x-->kit_a</Item></kits></Item></variationData></CVehicleModelInfoVariation>"#;
    assert_eq!(metas::read("carvariations.meta", k).data.variations[0].kits, vec!["kit_a"]);
}

// ---- manifest.rs -------------------------------------------------------------------------

/// An unterminated string swallowed its newline, so every later line number was one too small.
#[test]
fn unterminated_string_keeps_line_numbers() {
    let m = manifest::parse("fxmanifest.lua", "fx_version 'cerulean'\nclient_script 'oops\ndata_file 'A' 'a.meta'\ndata_file 'B' 'b.meta'\n");
    assert_eq!(m.data_files.iter().map(|d| (d.kind.as_str(), d.line)).collect::<Vec<_>>(), vec![("A", 3), ("B", 4)]);
}

/// `\` + newline continues a string and is a line break all the same.
#[test]
fn backslash_newline_in_a_string_counts_a_line() {
    for nl in ["\n", "\r\n"] {
        let src = format!("files {{ 'a\\{nl}b' }}{nl}data_file 'A' 'a.meta'{nl}");
        let m = manifest::parse("fxmanifest.lua", &src);
        assert_eq!(m.data_files[0].line, 3, "{nl:?}");
        assert_eq!(m.files, vec!["a\nb"]);
    }
}

#[test]
fn normalize_rel_strips_every_leading_prefix() {
    assert_eq!(manifest::normalize_rel("/./data/x.meta"), "data/x.meta");
    assert_eq!(manifest::normalize_rel(".//data\\x.meta"), "data/x.meta");
    assert_eq!(manifest::normalize_rel("././/./x"), "x");
    assert_eq!(manifest::normalize_rel("../x"), "../x", "parent hops stay visible, they are matched literally and never opened");
}

// ---- labels.rs ---------------------------------------------------------------------------

/// Thousands of `AddTextEntry(k, (` openers on one line were each scanned to the end of the line.
#[test]
fn label_scan_is_linear_on_one_huge_line() {
    for unit in ["AddTextEntry(k, (", "AddTextEntry('", "AddTextEntryByHash(`", "AddTextEntry(a,'"] {
        let src = unit.repeat(80_000);
        fast(unit, || {
            let _ = scan_lua(&src);
        });
    }
}

#[test]
fn commented_out_labels_do_not_count() {
    let src = "-- AddTextEntry('ADDER', 'Old')\n--[[ AddTextEntry('ZED', 'Zed') ]]\n--[==[\nAddTextEntry('Q', 'q')\n]==]\nAddTextEntry('ADDER', 'New') -- AddTextEntry('X', 'x')\nlocal s = 'a -- b' AddTextEntry('S', 'Still -- here')\n";
    let mut idx = LabelIndex::default();
    idx.add_lua(src);
    assert_eq!(idx.get("adder"), Some("New"), "the commented-out first definition must not win");
    assert_eq!(idx.get("zed"), None);
    assert_eq!(idx.get("q"), None);
    assert_eq!(idx.get("x"), None);
    assert_eq!(idx.get("s"), Some("Still -- here"), "-- inside a string is not a comment");
    assert_eq!(idx.len(), 2);
}

#[test]
fn labels_that_cannot_be_read_whole_are_skipped() {
    let src = "AddTextEntry('A', 'Foo' .. suffix)\nAddTextEntry('B', 'Foo')\nAddTextEntryByHash(GetHashKey(model), 'Var')\nAddTextEntry(name, 'Var2')\nAddTextEntryByHash(GetHashKey(\"lit\"), 'Lit')\nAddTextEntry('N', 'Line1\\nLine2')\n";
    let got = scan_lua(src);
    assert_eq!(got, vec![("lit".to_string(), "Lit".to_string()), ("B".to_string(), "Foo".to_string()), ("N".to_string(), "Line1\nLine2".to_string())], "{got:?}");
}
