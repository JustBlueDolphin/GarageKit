use garagekit_meta::{
    fixes::set_audio_name,
    labels::joaat,
    sounds::{SoundIndex, SoundKind as K, nametable},
    workspace::Workspace,
};
use std::{fs, path::Path};
fn put(root: &Path, res: &str, file: &str, bytes: impl AsRef<[u8]>) {
    let p = root.join(res).join(file);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, bytes).unwrap();
}
fn car(root: &Path, res: &str, model: &str, audio: &str) {
    put(root, res, "fxmanifest.lua", "");
    put(
        root,
        res,
        "vehicles.meta",
        format!(
            "<CVehicleModelInfo__InitDataList>\r\n  <InitDatas>\r\n    <Item>\r\n      <modelName>{model}</modelName>\r\n      {audio}\r\n      <txdName>keep</txdName>\r\n    </Item>\r\n  </InitDatas>\r\n</CVehicleModelInfo__InitDataList>\r\n"
        ),
    );
}
fn pack(root: &Path, res: &str, name: &str, byte: u8) {
    let mut rel = Vec::new();
    for n in [151u32, 8, 0] {
        rel.extend(n.to_le_bytes());
    }
    rel.extend([3, byte, 0, 0]);
    for n in [4, 0, 1, joaat(name), 4, 4, 0, 0] {
        rel.extend(n.to_le_bytes());
    }
    put(root, res, &format!("audio/{name}_game.dat151.rel"), rel);
    put(
        root,
        res,
        &format!("audio/{name}_game.dat151.nametable"),
        format!("{name}\0{name}_ENGINE\0"),
    );
    put(
        root,
        res,
        &format!("audio/{name}_sounds.dat54.rel"),
        [54, 0, 0, 0],
    );
    put(
        root,
        res,
        &format!("audio/{name}_sounds.dat54.nametable"),
        format!("{name}_EXHAUST\0"),
    );
    put(
        root,
        res,
        &format!("sfx/dlc_{name}/engine.awc"),
        [byte, 1, 2],
    );
    put(
        root,
        res,
        "fxmanifest.lua",
        format!(
            "files {{ 'audio/*.rel', 'sfx/**/*.awc' }}\ndata_file 'AUDIO_GAMEDATA' 'audio/{name}_game.dat'\ndata_file 'AUDIO_SOUNDDATA' 'audio/{name}_sounds.dat'\ndata_file 'AUDIO_WAVEPACK' 'sfx/dlc_{name}'"
        ),
    );
}
#[test]
fn finds_a_to_e_without_claiming_intent() {
    let t = tempfile::tempdir().unwrap();
    car(t.path(), "car", "v8", "<audioNameHash />");
    pack(t.path(), "sound_a", "v8", 1);
    pack(t.path(), "sound_b", "v8", 2);
    pack(t.path(), "car", "local_v8", 1);
    let ws = Workspace::load(t.path());
    let index = SoundIndex::build(&ws);
    let found = index.for_car(&ws, 0);
    for kind in [K::LinkedCustom, K::ProviderConflict] {
        assert!(found.iter().any(|f| f.kind == kind), "{kind:?}: {found:?}");
    }
    assert!(
        !found
            .iter()
            .any(|f| matches!(f.kind, K::ImplicitCustom | K::LocalPackMismatch))
    );
    assert!(found.iter().all(|f| f.suggested_sound.is_none()));
    car(
        t.path(),
        "missing",
        "unknown_car",
        "<audioNameHash>NOT_HERE</audioNameHash>",
    );
    car(t.path(), "base", "ADDER", "<audioNameHash />");
    let ws = Workspace::load(t.path());
    let index = SoundIndex::build(&ws);
    let found = index.scan(&ws);
    assert!(
        found
            .iter()
            .any(|f| f.kind == K::MissingSound && f.text.contains("fine if it is a base-game"))
    );
    assert!(found.iter().any(|f| f.kind == K::ImplicitBaseVehicle));
}
#[test]
fn declaration_packaging_and_profile_types_gate_providers() {
    let t = tempfile::tempdir().unwrap();
    car(t.path(), "car", "car", "<audioNameHash>v8</audioNameHash>");
    pack(t.path(), "sound", "v8", 1);
    let ws = Workspace::load(t.path());
    let index = SoundIndex::build(&ws);
    assert!(index.names["v8"][0].car_profile);
    assert!(!index.names["v8_engine"][0].car_profile);
    assert!(!index.names["v8_exhaust"][0].car_profile);
    for manifest in [
        "files {'audio/*.rel'}",
        "data_file 'AUDIO_GAMEDATA' 'audio/v8_game.dat'",
        "files {'audio/*.rel'}\ndata_file 'AUDIO_SOUNDDATA' 'audio/v8_game.dat'",
        "files {'audio/*.rel'}\ndata_file 'AUDIO_GAMEDATA' 'audio/v8_game.dat_extra'",
    ] {
        put(t.path(), "sound", "fxmanifest.lua", manifest);
        assert!(
            SoundIndex::build(&Workspace::load(t.path()))
                .names
                .is_empty()
        );
    }
    assert!(nametable(b"abc").is_empty());
    assert!(nametable(b"\xff\0").is_empty());
}
#[test]
fn identical_packs_and_explicit_external_choice_are_not_conflicts() {
    let t = tempfile::tempdir().unwrap();
    car(t.path(), "car", "car", "<audioNameHash>v8</audioNameHash>");
    for r in ["a", "b"] {
        pack(t.path(), r, "v8", 1);
    }
    let ws = Workspace::load(t.path());
    let found = SoundIndex::build(&ws).scan(&ws);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].kind, K::LinkedCustom);
    assert!(
        found[0]
            .places
            .iter()
            .any(|p| ws.resources[p.res].name == "a")
    );
    assert!(
        found[0]
            .places
            .iter()
            .any(|p| ws.resources[p.res].name == "b")
    );
}
#[test]
fn equal_size_different_wave_bytes_conflict_and_ambiguous_fix_is_not_guessed() {
    let t = tempfile::tempdir().unwrap();
    car(t.path(), "car", "car", "<audioNameHash>v8</audioNameHash>");
    for r in ["a", "b"] {
        pack(t.path(), r, "v8", 1);
    }
    put(t.path(), "b", "sfx/dlc_v8/engine.awc", [9, 1, 2]);
    let ws = Workspace::load(t.path());
    assert!(
        SoundIndex::build(&ws)
            .scan(&ws)
            .iter()
            .any(|f| f.kind == K::ProviderConflict)
    );
}
#[test]
fn fix_changes_only_selected_element_preserves_crlf_and_unique_backups() {
    let t = tempfile::tempdir().unwrap();
    car(t.path(), "car", "car", "<audioNameHash>OLD</audioNameHash>");
    let path = t.path().join("car/vehicles.meta");
    let old = fs::read_to_string(&path).unwrap();
    let ws = Workspace::load(t.path());
    let first = set_audio_name(&ws, 0, "NEW").unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        old.replace(
            "<audioNameHash>OLD</audioNameHash>",
            "<audioNameHash>NEW</audioNameHash>"
        )
    );
    assert_eq!(
        fs::read(first.backup.as_ref().unwrap()).unwrap(),
        old.as_bytes()
    );
    assert!(set_audio_name(&ws, 0, "THIRD").is_err()); // stale span/text cannot overwrite changes
    let ws = Workspace::load(t.path());
    let noop = set_audio_name(&ws, 0, "NEW").unwrap();
    assert!(!noop.changed && noop.backup.is_none());
    let second = set_audio_name(&ws, 0, "THIRD").unwrap();
    assert_ne!(first.backup, second.backup);
    assert_eq!(fs::read(first.backup.unwrap()).unwrap(), old.as_bytes());
    assert!(
        fs::read_to_string(second.backup.unwrap())
            .unwrap()
            .contains(">NEW<")
    );
}
#[test]
fn fix_inserts_missing_and_expands_empty_without_touching_other_car() {
    let t = tempfile::tempdir().unwrap();
    for audio in ["", "<audioNameHash />"] {
        car(t.path(), "car", "car", audio);
        let p = t.path().join("car/vehicles.meta");
        let src = fs::read_to_string(&p).unwrap();
        let other = "<Item><modelName>other</modelName><audioNameHash>KEEP</audioNameHash></Item>";
        fs::write(
            &p,
            src.replace("</InitDatas>", &format!("{other}</InitDatas>")),
        )
        .unwrap();
        let ws = Workspace::load(t.path());
        set_audio_name(&ws, 0, "v8").unwrap();
        let result = fs::read_to_string(&p).unwrap();
        assert!(result.contains(other));
        assert!(result.contains("\r\n      <audioNameHash>v8</audioNameHash>"));
    }
}
#[test]
fn fix_rejects_unreadable_escrowed_repaired_ambiguous_and_invalid_input() {
    let t = tempfile::tempdir().unwrap();
    car(t.path(), "car", "car", "<audioNameHash />");
    let mut ws = Workspace::load(t.path());
    for value in ["", "a&b", "a<b", "../sound", " a "] {
        assert!(set_audio_name(&ws, 0, value).is_err());
    }
    assert!(set_audio_name(&ws, 99, "a").is_err());
    let v = ws.vehicles[0].entry;
    ws.resources[v.res].metas[v.meta].error = Some("unreadable".into());
    assert!(set_audio_name(&ws, 0, "a").is_err());
    ws.resources[v.res].metas[v.meta].error = None;
    ws.resources[v.res]
        .files
        .iter_mut()
        .find(|f| f.rel == "vehicles.meta")
        .unwrap()
        .escrowed = true;
    assert!(set_audio_name(&ws, 0, "a").is_err());
    car(t.path(), "car", "car", "<audioNameHash/><audioNameHash/>");
    assert!(set_audio_name(&Workspace::load(t.path()), 0, "a").is_err());
    car(
        t.path(),
        "car",
        "car",
        "<audioNameHash>bad & value</audioNameHash>",
    );
    assert!(set_audio_name(&Workspace::load(t.path()), 0, "a").is_err());
    assert!(
        !fs::read_dir(t.path().join("car")).unwrap().any(|p| p
            .unwrap()
            .path()
            .extension()
            .is_some_and(|s| s == "bak"))
    );
}

#[test]
fn rel_profiles_work_without_optional_nametables_and_stock_names_are_not_missing() {
    let t = tempfile::tempdir().unwrap();
    car(t.path(), "car", "car", "<audioNameHash>v8</audioNameHash>");
    pack(t.path(), "sound", "v8", 1);
    fs::remove_file(t.path().join("sound/audio/v8_game.dat151.nametable")).unwrap();
    let ws = Workspace::load(t.path());
    assert!(
        SoundIndex::build(&ws)
            .scan(&ws)
            .iter()
            .any(|f| f.kind == K::LinkedCustom)
    );
    car(
        t.path(),
        "car",
        "car",
        "<audioNameHash>STANIER</audioNameHash>",
    );
    let ws = Workspace::load(t.path());
    assert!(
        !SoundIndex::build(&ws)
            .scan(&ws)
            .iter()
            .any(|f| f.kind == K::MissingSound)
    );
}

#[test]
fn multiple_local_profiles_require_a_choice() {
    let t = tempfile::tempdir().unwrap();
    car(
        t.path(),
        "car",
        "car",
        "<audioNameHash>external</audioNameHash>",
    );
    pack(t.path(), "car", "first", 1);
    pack(t.path(), "car", "second", 1);
    put(
        t.path(),
        "car",
        "fxmanifest.lua",
        "files {'audio/*.rel', 'sfx/**/*.awc'}\ndata_file 'AUDIO_GAMEDATA' 'audio/*_game.dat'\ndata_file 'AUDIO_SOUNDDATA' 'audio/*_sounds.dat'\ndata_file 'AUDIO_WAVEPACK' 'sfx/*'",
    );
    let ws = Workspace::load(t.path());
    let found = SoundIndex::build(&ws).scan(&ws);
    assert!(!found.iter().any(|f| f.kind == K::LocalPackMismatch));
}

fn waves(root: &Path, res: &str, name: &str) {
    put(
        root,
        res,
        "fxmanifest.lua",
        "files {'sfx/**/*.awc'}\ndata_file 'AUDIO_WAVEPACK' 'sfx/dlc_shared'",
    );
    put(root, res, &format!("sfx/dlc_shared/{name}.awc"), [1, 2, 3]);
    put(
        root,
        res,
        &format!("sfx/dlc_shared/{name}_npc.awc"),
        [4, 5, 6],
    );
}
#[test]
fn gb811s2_links_by_awc_name_across_resources_without_a_fix() {
    use garagekit_meta::checks::Level;
    use garagekit_meta::sounds::{SoundSource, effective_sound};
    let t = tempfile::tempdir().unwrap();
    for field in ["", "<audioNameHash />", "<audioNameHash>  </audioNameHash>"] {
        car(t.path(), "gb_vehicles_a_to_m", "gb811s2", field);
        waves(t.path(), "gb_vehicles_audio", "gb811s2");
        // An unrelated local pack must not turn this valid name-link into a warning.
        pack(t.path(), "gb_vehicles_a_to_m", "unrelated", 1);
        let ws = Workspace::load(t.path());
        let info = effective_sound(&ws, 0);
        assert_eq!(info.name, "gb811s2");
        let SoundSource::Custom {
            res,
            linked_by_name,
        } = info.source
        else {
            panic!("expected custom")
        };
        assert!(linked_by_name);
        assert_eq!(ws.resources[res].name, "gb_vehicles_audio");
        assert_eq!(info.issues.len(), 1);
        assert_eq!(info.issues[0].level, Level::Info);
        assert_eq!(
            info.issues[0].text,
            "Engine sound: gb811s2 (custom, from gb_vehicles_audio, linked by name)"
        );
        assert!(info.issues[0].suggested_sound.is_none());
    }
    fs::remove_file(
        t.path()
            .join("gb_vehicles_audio/sfx/dlc_shared/gb811s2.awc"),
    )
    .unwrap();
    let ws = Workspace::load(t.path());
    assert!(matches!(
        effective_sound(&ws, 0).source,
        SoundSource::Custom {
            linked_by_name: true,
            ..
        }
    ));
    put(
        t.path(),
        "gb_vehicles_audio",
        "fxmanifest.lua",
        "files {'sfx/**/*.awc'}",
    );
    let ws = Workspace::load(t.path());
    assert!(matches!(
        effective_sound(&ws, 0).source,
        SoundSource::BaseGameOrUnknown
    ));
    put(
        t.path(),
        "gb_vehicles_audio",
        "fxmanifest.lua",
        "data_file 'AUDIO_WAVEPACK' 'sfx/dlc_shared'",
    );
    let ws = Workspace::load(t.path());
    assert!(matches!(
        effective_sound(&ws, 0).source,
        SoundSource::BaseGameOrUnknown
    ));
}
#[test]
fn suggests_only_an_unresolved_explicit_name_with_matching_pack_evidence() {
    let t = tempfile::tempdir().unwrap();
    car(
        t.path(),
        "car",
        "gb811s2",
        "<audioNameHash>gb811s3</audioNameHash>",
    );
    waves(t.path(), "audio", "gb811s2");
    let ws = Workspace::load(t.path());
    let found = SoundIndex::build(&ws).for_car(&ws, 0);
    let fix = found.iter().find(|f| f.suggested_sound.is_some()).unwrap();
    assert_eq!(fix.suggested_sound.as_deref(), Some("gb811s2"));
    assert!(fix.places.iter().any(|p| p.file.ends_with("gb811s2.awc")));
    // A valid explicit choice is not overridden just because a matching car pack exists.
    for name in ["ADDER", "external"] {
        waves(t.path(), "external_audio", "external");
        car(
            t.path(),
            "car",
            "gb811s2",
            &format!("<audioNameHash>{name}</audioNameHash>"),
        );
        let ws = Workspace::load(t.path());
        assert!(
            SoundIndex::build(&ws)
                .for_car(&ws, 0)
                .iter()
                .all(|f| f.suggested_sound.is_none())
        );
    }
}

#[test]
fn similar_external_sound_without_car_evidence_is_not_a_fix() {
    let t = tempfile::tempdir().unwrap();
    car(
        t.path(),
        "car",
        "gstjcr1",
        "<audioNameHash>jester4</audioNameHash>",
    );
    waves(t.path(), "unrelated", "jester3");
    let ws = Workspace::load(t.path());
    assert!(
        SoundIndex::build(&ws)
            .for_car(&ws, 0)
            .iter()
            .all(|f| f.suggested_sound.is_none())
    );
}
