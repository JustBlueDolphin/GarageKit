//! Stage and flush all bytes before replacing anything; retain originals until commit.
use crate::{Error, Result};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};
pub fn install(
    plan: &BTreeMap<PathBuf, Vec<u8>>,
    expected: &BTreeMap<PathBuf, Vec<u8>>,
) -> Result<(Vec<PathBuf>, Vec<String>)> {
    install_with(plan, expected, &mut || Ok(()))
}
fn install_with(
    plan: &BTreeMap<PathBuf, Vec<u8>>,
    expected: &BTreeMap<PathBuf, Vec<u8>>,
    hook: &mut dyn FnMut() -> std::io::Result<()>,
) -> Result<(Vec<PathBuf>, Vec<String>)> {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let mut staged: Vec<(PathBuf, PathBuf, PathBuf, bool, bool)> = Vec::new();
    let verify = |p: &Path| -> Result<()> {
        match expected.get(p) {
            Some(bytes) => {
                if fs::metadata(p)?.permissions().readonly() {
                    return Err(Error(format!(
                        "{} is read-only. Nothing was installed.",
                        p.display()
                    )));
                }
                if fs::read(p)? != *bytes {
                    return Err(Error(format!(
                        "{} changed since the scan. Scan again.",
                        p.display()
                    )));
                }
            }
            None => {
                if p.exists() {
                    return Err(Error(format!(
                        "{} already exists. Nothing was installed.",
                        p.display()
                    )));
                }
            }
        }
        Ok(())
    };
    let result = (|| -> Result<()> {
        for (i, (p, bytes)) in plan.iter().enumerate() {
            verify(p)?;
            fs::create_dir_all(p.parent().unwrap())?;
            let stage = p.with_file_name(format!(".gk-stage-{nonce}-{i}"));
            let old = p.with_file_name(format!(".gk-old-{nonce}-{i}"));
            if old.exists() {
                return Err(Error("A transaction journal already exists. Retry.".into()));
            }
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&stage)?;
            staged.push((p.clone(), stage.clone(), old, false, false));
            f.write_all(bytes)?;
            f.sync_all()?;
        }
        for (p, _, _, _, _) in &staged {
            verify(p)?;
        }
        for (p, stage, old, moved, installed) in &mut staged {
            hook()?;
            verify(p)?;
            if expected.contains_key(p) {
                fs::rename(&*p, &*old)?;
                *moved = true;
            }
            fs::rename(&*stage, &*p)?;
            *installed = true;
        }
        Ok(())
    })();
    if let Err(error) = result {
        let mut rollback = Vec::new();
        for (p, stage, old, moved, installed) in staged.iter().rev() {
            if *installed {
                if let Err(e) = fs::remove_file(p) {
                    rollback.push(format!("{}: {e}", p.display()));
                    continue;
                }
            }
            if *moved {
                if let Err(e) = fs::rename(old, p) {
                    rollback.push(format!(
                        "restore {} from {}: {e}",
                        p.display(),
                        old.display()
                    ));
                }
            }
            if stage.exists() {
                if let Err(e) = fs::remove_file(stage) {
                    rollback.push(e.to_string());
                }
            }
        }
        return if rollback.is_empty() {
            Err(error)
        } else {
            Err(Error(format!(
                "{error}\nRecovery required: {}",
                rollback.join("; ")
            )))
        };
    }
    let mut notes = Vec::new();
    for (_, _, old, moved, _) in &staged {
        if *moved {
            if let Err(e) = fs::remove_file(old) {
                notes.push(format!(
                    "Installed successfully; could not remove recovery copy {}: {e}",
                    old.display()
                ));
            }
        }
    }
    Ok((plan.keys().cloned().collect(), notes))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn change_during_commit_rolls_back_previous_swaps() {
        let t = tempfile::tempdir().unwrap();
        let a = t.path().join("a");
        let b = t.path().join("b");
        fs::write(&a, b"a").unwrap();
        fs::write(&b, b"b").unwrap();
        let expected = BTreeMap::from([(a.clone(), b"a".to_vec()), (b.clone(), b"b".to_vec())]);
        let plan = BTreeMap::from([(a.clone(), b"new".to_vec()), (b.clone(), b"new".to_vec())]);
        let mut n = 0;
        let error = install_with(&plan, &expected, &mut || {
            n += 1;
            if n == 2 {
                fs::write(&b, b"external edit")?;
            }
            Ok(())
        })
        .unwrap_err();
        assert!(error.to_string().contains("changed since"));
        assert_eq!(fs::read(a).unwrap(), b"a");
        assert_eq!(fs::read(b).unwrap(), b"external edit");
        assert_eq!(fs::read_dir(t.path()).unwrap().count(), 2);
    }
    #[test]
    fn rollback_after_installed_original_and_new_file() {
        let t = tempfile::tempdir().unwrap();
        let a = t.path().join("a");
        let b = t.path().join("b");
        let c = t.path().join("c");
        fs::write(&a, b"original").unwrap();
        fs::write(&c, b"last").unwrap();
        let expected = BTreeMap::from([
            (a.clone(), b"original".to_vec()),
            (c.clone(), b"last".to_vec()),
        ]);
        let plan = BTreeMap::from([
            (a.clone(), b"changed".to_vec()),
            (b.clone(), b"new".to_vec()),
            (c.clone(), b"changed".to_vec()),
        ]);
        let mut n = 0;
        assert!(
            install_with(&plan, &expected, &mut || {
                n += 1;
                if n == 3 {
                    Err(std::io::Error::other("simulated disk failure"))
                } else {
                    Ok(())
                }
            })
            .is_err()
        );
        assert_eq!(fs::read(a).unwrap(), b"original");
        assert!(!b.exists());
        assert_eq!(fs::read(c).unwrap(), b"last");
        assert_eq!(fs::read_dir(t.path()).unwrap().count(), 2);
    }
    #[test]
    fn readonly_and_stale_originals_never_change_other_files() {
        let t = tempfile::tempdir().unwrap();
        let a = t.path().join("a");
        let b = t.path().join("b");
        fs::write(&a, b"a").unwrap();
        fs::write(&b, b"b").unwrap();
        let expected = BTreeMap::from([(a.clone(), b"a".to_vec()), (b.clone(), b"b".to_vec())]);
        let plan = BTreeMap::from([(a.clone(), b"new".to_vec()), (b.clone(), b"new".to_vec())]);
        let mut perms = fs::metadata(&b).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&b, perms.clone()).unwrap();
        assert!(install(&plan, &expected).is_err());
        assert_eq!(fs::read(&a).unwrap(), b"a");
        perms.set_readonly(false);
        fs::set_permissions(&b, perms).unwrap();
        fs::write(&b, b"stale").unwrap();
        assert!(install(&plan, &expected).is_err());
        assert_eq!(fs::read(&a).unwrap(), b"a");
        assert_eq!(fs::read_dir(t.path()).unwrap().count(), 2);
    }
}
