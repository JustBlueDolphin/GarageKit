use super::*;
use std::{fs, path::PathBuf};

const COLUMNS: &str = concat!(
    r#"<CVehicleModelInfoVarGlobal><Kits><Item><kitName>first</kitName><id value="17"/></Item>"#,
    r#"<Item><kitName>second</kitName><id value="70000"/></Item></Kits></CVehicleModelInfoVarGlobal>"#,
);

fn fixture(fixes: bool) -> (tempfile::TempDir, PathBuf, Session) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("resources");
    let car = root.join("coupe");
    fs::create_dir_all(&car).unwrap();
    fs::write(
        car.join("fxmanifest.lua"),
        "files { '*.meta' }\ndata_file 'CARCOLS_FILE' 'carcols.meta'\n",
    )
    .unwrap();
    let file = car.join("carcols.meta");
    fs::write(&file, COLUMNS).unwrap();
    let mut config = Config::parse(["--root".into(), root.into()])
        .unwrap()
        .unwrap();
    config.allow_fixes = fixes;
    (dir, file, Session::new(config))
}

fn conflict(session: &mut Session) -> Conflict {
    let findings = session
        .conflicts(Search {
            query: Some("ModKitRange".into()),
            offset: None,
            limit: None,
        })
        .unwrap();
    assert_eq!(findings["total"], 1);
    Conflict {
        conflict_id: findings["items"][0]["conflict_id"].as_str().unwrap().into(),
    }
}

fn preview(session: &mut Session) -> Value {
    let finding = conflict(session);
    session.preview_fix(finding).unwrap()
}

#[test]
fn read_only_and_escrowed_repairs_never_authorize_a_write() {
    let (_dir, file, mut session) = fixture(false);
    let review = preview(&mut session);
    assert_eq!(review["changes"][0]["old"], "70000");
    assert!(review["preview_id"].is_null());
    assert!(
        session
            .apply_fix("missing", 1, |_| panic!("disabled"))
            .is_err()
    );
    session.config.allow_fixes = true;
    fs::write(file.with_file_name(".fxap"), b"").unwrap();
    session.scan().unwrap();
    let locked = preview(&mut session);
    assert_eq!(locked["changes"], json!([]));
    assert!(!locked["blocked"].as_array().unwrap().is_empty());
    assert!(locked["preview_id"].is_null());
    assert_eq!(fs::read_to_string(file).unwrap(), COLUMNS);
}

#[test]
fn refusing_the_dialog_or_rescanning_invalidates_approval() {
    let (_dir, file, mut session) = fixture(true);
    let review = preview(&mut session);
    let id = review["preview_id"].as_str().unwrap();
    let denied = session.apply_fix(id, 1, |message| {
        assert!(message.contains("coupe") && message.contains("carcols.meta"));
        assert!(message.contains(review["changes"][0]["preview"].as_str().unwrap()));
        false
    });
    assert!(denied.unwrap_err().contains("declined"));
    assert!(
        session
            .apply_fix(id, 1, |_| panic!("already consumed"))
            .is_err()
    );
    let stale = preview(&mut session);
    let finding = conflict(&mut session);
    session.scan().unwrap();
    assert!(session.preview_fix(finding).is_err());
    assert!(
        session
            .apply_fix(stale["preview_id"].as_str().unwrap(), 1, |_| panic!(
                "rescanned"
            ))
            .is_err()
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), COLUMNS);
    assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 2);
}

#[test]
fn a_change_during_confirmation_is_preserved_and_requires_a_new_review() {
    let (_dir, file, mut session) = fixture(true);
    let review = preview(&mut session);
    let other = COLUMNS.replace("17", "19");
    let response = session.apply_fix(review["preview_id"].as_str().unwrap(), 1, |_| {
        fs::write(&file, &other).unwrap();
        true
    });
    assert!(response.unwrap_err().contains("resources changed"));
    assert_eq!(fs::read_to_string(&file).unwrap(), other);
    assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 2);
}

#[test]
fn approval_writes_only_the_previewed_edit_and_returns_a_restorable_backup() {
    let (_dir, file, mut session) = fixture(true);
    let review = preview(&mut session);
    let id = review["preview_id"].as_str().unwrap();
    let choice = &review["changes"][0];
    let receipt = session.apply_fix(id, 1, |_| true).unwrap();
    assert_eq!(receipt["resource"], "coupe");
    assert_eq!(receipt["old"], "70000");
    assert_eq!(receipt["new"], choice["new"]);
    let backup = receipt["backups"][0].as_str().unwrap();
    assert!(backup.starts_with("coupe/"));
    assert_eq!(
        fs::read_to_string(session.config.root.join(backup)).unwrap(),
        COLUMNS
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        COLUMNS.replace("70000", choice["new"].as_str().unwrap())
    );
    assert!(
        session
            .apply_fix(id, 1, |_| panic!("already applied"))
            .is_err()
    );
    assert_eq!(session.scan().unwrap()["conflicts"]["errors"], 0);
}
