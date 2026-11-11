use garagekit_meta::{
    checks::Level,
    conflicts::{ConflictKind as K, scan},
    workspace::Workspace,
};
use std::{fs, path::Path};
fn put(root: &Path, resource: &str, file: &str, text: &str) {
    let dir = root.join(resource);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("fxmanifest.lua"), "").unwrap();
    fs::write(dir.join(file), text).unwrap();
}
fn cols(body: &str) -> String {
    format!("<CVehicleModelInfoVarGlobal>{body}</CVehicleModelInfoVarGlobal>")
}
fn kit(name: &str, id: &str, part: &str) -> String {
    format!(
        "<Kits><Item><kitName>{name}</kitName><id value='{id}'/><visibleMods><Item><modelName>{part}</modelName></Item></visibleMods></Item></Kits>"
    )
}
fn variation(car: &str, kit: &str, siren: u64, light: u64) -> String {
    format!(
        "<CVehicleModelInfoVariation><variationData><Item><modelName>{car}</modelName><kits><Item>{kit}</Item></kits><sirenSettings value='{siren}'/><lightSettings value='{light}'/></Item></variationData></CVehicleModelInfoVariation>"
    )
}
#[test]
fn kit_id_name_and_identical_copies() {
    let t = tempfile::tempdir().unwrap();
    let a = cols(&kit("custom", "500", "bumper"));
    put(t.path(), "a", "carcols.meta", &a);
    put(
        t.path(),
        "b",
        "carcols.meta",
        &a.replace("<id", "\n<!-- comment --> <id"),
    );
    let found = scan(&Workspace::load(t.path()));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].kind, K::ModKitName);
    assert_eq!(found[0].level, Level::Info);
    put(
        t.path(),
        "b",
        "carcols.meta",
        &cols(&kit("custom", "500", "spoiler")),
    );
    let found = scan(&Workspace::load(t.path()));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].level, Level::Error);
    put(
        t.path(),
        "c",
        "carcols.meta",
        &cols(&kit("another", "500", "wing")),
    );
    assert!(
        scan(&Workspace::load(t.path()))
            .iter()
            .any(|c| c.kind == K::ModKitId && c.places.len() == 3)
    );
}
#[test]
fn setting_collisions_and_duplicate_blocks() {
    let t = tempfile::tempdir().unwrap();
    for bucket in ["Sirens", "Lights"] {
        let file = format!("{bucket}.meta");
        for (r, v) in [("a", 1), ("b", 2), ("c", 1)] {
            put(
                t.path(),
                r,
                &file,
                &cols(&format!(
                    "<{bucket}><Item><id value='42'/><intensity value='{v}'/></Item></{bucket}>"
                )),
            );
        }
    }
    let found = scan(&Workspace::load(t.path()));
    for kind in [K::SirenId, K::LightId] {
        let c = found.iter().find(|c| c.kind == kind).unwrap();
        assert_eq!(c.level, Level::Warning);
        assert_eq!(c.places.len(), 3);
    }
    for bucket in ["Sirens", "Lights"] {
        put(
            t.path(),
            "b",
            &format!("{bucket}.meta"),
            &cols(&format!(
                "<{bucket}><Item><id value='42'/><intensity value='1'/></Item></{bucket}>"
            )),
        );
    }
    assert!(
        scan(&Workspace::load(t.path()))
            .iter()
            .all(|c| c.level == Level::Info)
    );
}
#[test]
fn range_boundaries_and_missing_references() {
    let t = tempfile::tempdir().unwrap();
    for id in [0, 1023, 1024, 65535, 65536] {
        put(
            t.path(),
            &format!("k{id}"),
            "carcols.meta",
            &cols(&kit(&format!("kit{id}"), &id.to_string(), "part")),
        );
    }
    put(
        t.path(),
        "bad",
        "carcols.meta",
        &cols(&kit("bad", "-1", "part")),
    );
    put(
        t.path(),
        "v",
        "carvariations.meta",
        &variation("car", "missing_custom", 400, 256),
    );
    let found = scan(&Workspace::load(t.path()));
    assert_eq!(found.iter().filter(|c| c.kind == K::ModKitRange).count(), 2);
    for kind in [
        K::MissingModKit,
        K::MissingSiren,
        K::MissingLight,
        K::SirenRange,
        K::LightRange,
    ] {
        assert!(found.iter().any(|c| c.kind == kind), "{kind:?}");
    }
    for (id, expected) in [
        (0, None),
        (254, None),
        (255, Some(Level::Error)),
        (256, Some(Level::Warning)),
        (65534, Some(Level::Warning)),
        (65535, Some(Level::Error)),
        (65536, Some(Level::Error)),
    ] {
        put(
            t.path(),
            "v",
            "carvariations.meta",
            &variation("car", "0_default_modkit", id, 255),
        );
        let found = scan(&Workspace::load(t.path()));
        assert_eq!(
            found
                .iter()
                .find(|c| c.kind == K::SirenRange)
                .map(|c| c.level),
            expected
        );
        assert!(!found.iter().any(|c| c.kind == K::MissingModKit
            || c.kind == K::LightRange
            || c.kind == K::MissingLight));
    }
}
#[test]
fn resolved_extended_settings_and_default_references() {
    let t = tempfile::tempdir().unwrap();
    put(
        t.path(),
        "v",
        "carvariations.meta",
        &variation("car", "0_default_modkit", 1, 1),
    );
    assert!(scan(&Workspace::load(t.path())).is_empty());
    put(
        t.path(),
        "v",
        "carvariations.meta",
        &variation("car", "custom", 400, 256),
    );
    put(
        t.path(),
        "defs",
        "carcols.meta",
        &cols(
            &(kit("custom", "300", "part")
                + "<Sirens><Item><id value='400'/></Item></Sirens><Lights><Item><id value='256'/></Item></Lights>"),
        ),
    );
    assert!(
        !scan(&Workspace::load(t.path()))
            .iter()
            .any(|c| matches!(c.kind, K::MissingModKit | K::MissingSiren | K::MissingLight))
    );
}
#[test]
fn names_parents_variations_and_stable_order() {
    let t = tempfile::tempdir().unwrap();
    for (r, value) in [("a", "one"), ("b", "two"), ("c", "three")] {
        put(
            t.path(),
            r,
            "vehicles.meta",
            &format!(
                "<CVehicleModelInfo__InitDataList><InitDatas><Item><modelName>car</modelName><txdName>{value}</txdName></Item></InitDatas><txdRelationships><Item><child>child</child><parent>{value}</parent></Item></txdRelationships></CVehicleModelInfo__InitDataList>"
            ),
        );
        put(
            t.path(),
            r,
            "handling.meta",
            &format!(
                "<CHandlingDataMgr><HandlingData><Item><handlingName>handling</handlingName><value>{value}</value></Item></HandlingData></CHandlingDataMgr>"
            ),
        );
        put(
            t.path(),
            r,
            "carvariations.meta",
            &variation("car", "0_default_modkit", 0, if r == "a" { 1 } else { 2 }),
        );
    }
    let ws = Workspace::load(t.path());
    let found = scan(&ws);
    for kind in [
        K::SpawnName,
        K::HandlingName,
        K::TxdParent,
        K::VariationName,
    ] {
        let c = found.iter().find(|c| c.kind == kind).unwrap();
        assert_eq!(c.places.len(), 3);
        assert!(c.places.iter().all(|p| p.line.is_some()));
    }
    assert_eq!(found, scan(&ws));
    assert!(
        found
            .windows(2)
            .all(|p| (p[0].level, p[0].kind, &p[0].key) <= (p[1].level, p[1].kind, &p[1].key))
    );
}
#[test]
fn mod_parts_and_stream_files_group_every_copy() {
    let t = tempfile::tempdir().unwrap();
    for (r, id) in [("a", 1000), ("b", 1001), ("c", 1002)] {
        put(
            t.path(),
            r,
            "carcols.meta",
            &cols(&kit(r, &id.to_string(), "shared_part")),
        );
        put(t.path(), r, "carvariations.meta", &variation(r, r, 0, 0));
        let dir = t.path().join(r).join("stream");
        fs::create_dir_all(&dir).unwrap();
        for file in ["shared_part.yft", "car.ytd"] {
            fs::write(dir.join(file), vec![0; id]).unwrap();
        }
        fs::write(dir.join("identical.yft"), b"same").unwrap();
    }
    let found = scan(&Workspace::load(t.path()));
    for kind in [K::SharedModPart, K::ModPartFile, K::StreamFile] {
        let c = found.iter().find(|c| c.kind == kind).unwrap();
        assert_eq!(c.places.len(), 3);
    }
    assert!(!found.iter().any(|c| c.key == "identical.yft"));
    assert_eq!(
        found
            .iter()
            .find(|c| c.kind == K::SharedModPart)
            .unwrap()
            .level,
        Level::Info
    );
}
#[test]
fn same_parent_and_single_kit_shared_by_cars_are_not_conflicts() {
    let t = tempfile::tempdir().unwrap();
    put(
        t.path(),
        "a",
        "carcols.meta",
        &cols(&kit("shared", "800", "part")),
    );
    for r in ["a", "b"] {
        put(
            t.path(),
            r,
            "carvariations.meta",
            &variation(r, "shared", 0, 0),
        );
    }
    assert!(scan(&Workspace::load(t.path())).is_empty());
}

#[test]
fn zero_siren_definition_is_reserved_but_zero_reference_is_normal() {
    let t = tempfile::tempdir().unwrap();
    put(
        t.path(),
        "v",
        "carvariations.meta",
        &variation("car", "0_default_modkit", 0, 0),
    );
    assert!(scan(&Workspace::load(t.path())).is_empty());
    put(
        t.path(),
        "v",
        "carcols.meta",
        &cols("<Sirens><Item><id value='0'/></Item></Sirens>"),
    );
    let found = scan(&Workspace::load(t.path()));
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].kind, found[0].level),
        (K::SirenRange, Level::Error)
    );
}
