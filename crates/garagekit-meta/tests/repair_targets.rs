//! Exercise the same scan → review → write → rescan path as the desktop app.
use garagekit_meta::{
    conflicts::{self, ConflictKind},
    fixes::{self, IdChange, IdKind},
    pack,
    workspace::Workspace,
};
use std::{fs, path::Path};

fn resource(dir: &Path, body: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("fxmanifest.lua"),
        "files { '*.meta' }\ndata_file 'CARCOLS_FILE' 'carcols.meta'\ndata_file 'VEHICLE_VARIATION_FILE' 'carvariations.meta'\ndata_file 'HANDLING_FILE' 'handling.meta'\n",
    ).unwrap();
    fs::write(
        dir.join("carcols.meta"),
        format!("<CVehicleModelInfoVarGlobal>{body}</CVehicleModelInfoVarGlobal>"),
    )
    .unwrap();
}

fn reviewed(ws: &Workspace, kind: ConflictKind) -> Vec<IdChange> {
    let scan = conflicts::scan(ws);
    let conflicts: Vec<_> = scan.iter().filter(|c| c.kind == kind).collect();
    assert_eq!(conflicts.len(), 1, "{scan:?}");
    fixes::plan_id_changes(ws, &conflicts)
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
}

#[test]
fn compact_xml_only_changes_the_flagged_item_on_a_shared_line() {
    let dir = tempfile::tempdir().unwrap();
    resource(
        dir.path(),
        concat!(
            r#"<Kits><Item><kitName>healthy</kitName><id value="17"/></Item>"#,
            r#"<Item><kitName>invalid</kitName><id value="70000"/></Item></Kits>"#,
            r#"<Sirens><Item><id value="42"/><name>first</name></Item>"#,
            r#"<Item><id value="65535"/><name>second</name></Item></Sirens>"#,
            r#"<Lights><Item><id value="43"/><name>first</name></Item>"#,
            r#"<Item><id value="999"/><name>second</name></Item></Lights>"#,
        ),
    );
    let path = dir.path().join("carcols.meta");
    let original = fs::read_to_string(&path).unwrap();
    let mut expected = original.clone();
    let ws = Workspace::load(dir.path());
    let mut edits = Vec::new();
    for (kind, target, value) in [
        (ConflictKind::ModKitRange, "invalid", "70000"),
        (ConflictKind::SirenRange, "second", "65535"),
        (ConflictKind::LightRange, "second", "999"),
    ] {
        let planned = reviewed(&ws, kind);
        assert_eq!(planned.len(), 1);
        assert_eq!(planned[0].name, target);
        assert_eq!(planned[0].old, value);
        expected = expected.replace(value, &planned[0].new);
        edits.extend(planned);
    }
    let backups = fixes::apply_id_changes(&ws, &edits).unwrap();
    assert_eq!(backups.len(), 1);
    assert_eq!(fs::read_to_string(&backups[0]).unwrap(), original);
    assert_eq!(fs::read_to_string(path).unwrap(), expected);
    assert!(
        conflicts::scan(&Workspace::load(dir.path()))
            .iter()
            .all(|c| fixes::id_fix_kind(c).is_none())
    );
}

#[test]
fn compact_kit_and_handling_name_repairs_leave_first_siblings_intact() {
    let dir = tempfile::tempdir().unwrap();
    for (name, id) in [("a", 5), ("b", 6)] {
        let root = dir.path().join(name);
        resource(
            &root,
            &format!(
                r#"<Kits><Item><kitName>{name}_first</kitName><id value="{id}1"/></Item><Item><kitName>shared_kit</kitName><id value="{id}2"/></Item></Kits>"#
            ),
        );
        fs::write(root.join("handling.meta"), format!(
            r#"<CHandlingDataMgr><HandlingData><Item type="CHandlingData"><handlingName>{name}_first</handlingName></Item><Item type="CHandlingData"><handlingName>COMMON</handlingName><fMass value="{id}00"/></Item></HandlingData></CHandlingDataMgr>"#
        )).unwrap();
    }
    let ws = Workspace::load(dir.path());
    let mut edits = reviewed(&ws, ConflictKind::ModKitName);
    edits.extend(reviewed(&ws, ConflictKind::HandlingName));
    assert_eq!(edits.len(), 2);
    assert_eq!(edits[0].old, "shared_kit");
    assert_eq!(edits[1].old, "COMMON");
    let files = ["b/carcols.meta", "b/handling.meta"].map(|r| dir.path().join(r));
    let before = files.each_ref().map(|p| fs::read_to_string(p).unwrap());
    fixes::apply_id_changes(&ws, &edits).unwrap();
    for (i, file) in files.iter().enumerate() {
        assert_eq!(
            fs::read_to_string(file).unwrap(),
            before[i].replace(&edits[i].old, &edits[i].new)
        );
    }
    assert!(
        conflicts::scan(&Workspace::load(dir.path()))
            .iter()
            .all(|c| fixes::id_fix_kind(c).is_none())
    );
}

const VARIATIONS: &str = concat!(
    r#"<CVehicleModelInfoVariation><variationData>"#,
    r#"<Item><modelName>one</modelName><sirenSettings value="0"/><lightSettings value="0"/></Item>"#,
    r#"<Item><modelName>two</modelName><sirenSettings value="0"/></Item>"#,
    r#"<Item><modelName>three</modelName><sirenSettings value="40"/></Item>"#,
    r#"</variationData></CVehicleModelInfoVariation>"#,
);

#[test]
fn reserved_siren_repair_does_not_assign_sirens_to_civilian_cars() {
    let dir = tempfile::tempdir().unwrap();
    resource(
        dir.path(),
        r#"<Sirens><Item><id value="0"/><name>reserved</name></Item></Sirens>"#,
    );
    let vars = dir.path().join("carvariations.meta");
    fs::write(&vars, VARIATIONS).unwrap();
    let ws = Workspace::load(dir.path());
    let edits = reviewed(&ws, ConflictKind::SirenRange);
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].old, "0");
    assert!(!edits[0].preview.contains("carvariations.meta"));
    let backups = fixes::apply_id_changes(&ws, &edits).unwrap();
    assert_eq!(backups.len(), 1, "only carcols.meta changes");
    assert_eq!(fs::read_to_string(vars).unwrap(), VARIATIONS);
    let again = Workspace::load(dir.path());
    assert!(
        !conflicts::scan(&again)
            .iter()
            .any(|c| c.kind == ConflictKind::SirenRange)
    );
}

#[test]
fn pack_siren_renames_preserve_zero_but_update_real_references() {
    for old in [0, 40] {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a", "b"] {
            let root = dir.path().join(name);
            resource(
                &root,
                &format!(r#"<Sirens><Item><id value="{old}"/><name>{name}</name></Item></Sirens>"#),
            );
        }
        let vars = dir.path().join("b/carvariations.meta");
        fs::write(&vars, VARIATIONS).unwrap();
        let ws = Workspace::load(dir.path());
        let plan = pack::plan(&ws, &[0, 1], "sample", 1);
        let choices = plan.recommended();
        // Every zero definition is invalid, even the first. A normal clash
        // needs only one new ID. Neither case may rewrite "no siren" references.
        assert_eq!(choices.len(), if old == 0 { 2 } else { 1 });
        assert!(choices.iter().all(|f| matches!(
            f,
            pack::PackFix::Rename {
                kind: IdKind::Siren,
                ..
            }
        )));
        let new = choices
            .iter()
            .find_map(|f| match f {
                pack::PackFix::Rename { res: 1, new, .. } => Some(new),
                _ => None,
            })
            .expect("a replacement for the second resource");
        let fixed = pack::plan_fixed(&ws, &[0, 1], "sample", 1, &choices);
        assert!(!fixed.has_errors(), "{:?}", fixed.issues);
        let out = tempfile::tempdir().unwrap();
        pack::apply(&fixed, out.path()).unwrap();
        assert!(
            !conflicts::scan(&Workspace::load(out.path()))
                .iter()
                .any(
                    |c| matches!(c.kind, ConflictKind::SirenRange | ConflictKind::SirenId)
                        && c.level == garagekit_meta::checks::Level::Error
                )
        );
        let packed =
            fs::read_to_string(out.path().join("sample/data/[b]/carvariations.meta")).unwrap();
        let expected = if old == 0 {
            VARIATIONS.to_owned()
        } else {
            VARIATIONS.replace("40", new)
        };
        assert_eq!(packed, expected);
        assert_eq!(fs::read_to_string(&vars).unwrap(), VARIATIONS);
    }
}
