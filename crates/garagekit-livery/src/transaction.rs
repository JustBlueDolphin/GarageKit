//! A new-folder export streams unchanged files into a private sibling.
//! In-place jobs use the shared, backed-up WriteBatch instead.
use crate::{Error, Result};
use garagekit_meta::storage::{check_output, check_path, publish_folder};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

pub fn export(
    root: &Path,
    copies: &[(PathBuf, PathBuf)],
    changed: BTreeMap<PathBuf, Vec<u8>>,
    verify: impl FnOnce() -> Result<()>,
) -> Result<Vec<PathBuf>> {
    if root.as_os_str().is_empty() {
        return Err(Error("Choose an output folder.".into()));
    }
    check_output(root)?;
    let parent = root
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let stage = tempfile::Builder::new()
        .prefix(".garagekit-export-")
        .tempdir_in(parent)?;
    let mut written = vec![];
    let mut names = HashSet::new();
    let mut prepare = |destination: &Path| -> Result<PathBuf> {
        let rel = destination
            .strip_prefix(root)
            .map_err(|_| Error("An export file is outside the chosen folder.".into()))?;
        if rel.as_os_str().is_empty()
            || !rel
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
            || !names.insert(rel.to_string_lossy().to_ascii_lowercase())
        {
            return Err(Error(format!(
                "Invalid or duplicate export path {}.",
                destination.display()
            )));
        }
        let path = stage.path().join(rel);
        fs::create_dir_all(path.parent().unwrap())?;
        written.push(destination.to_owned());
        Ok(path)
    };
    for (source, destination) in copies {
        check_path(source)?;
        let staged = prepare(destination)?;
        fs::copy(source, &staged)
            .map_err(|e| Error(format!("Couldn't copy {} ({e}).", source.display())))?;
    }
    for (destination, bytes) in changed {
        fs::write(prepare(&destination)?, bytes)?;
    }
    verify()?;
    publish_folder(stage.path(), root)?;
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_export_handles_empty_folders_and_never_replaces_an_unrelated_file() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        fs::write(&source, b"unchanged").unwrap();
        let out = temp.path().join("export");
        fs::create_dir(&out).unwrap();
        let copies = [(source, out.join("stream/model.yft"))];
        let files = BTreeMap::from([(out.join("carcols.meta"), b"updated".to_vec())]);
        let err = export(&out, &copies, files.clone(), || {
            Err(Error("stale snapshot".into()))
        })
        .unwrap_err();
        assert!(err.0.contains("stale"));
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
        assert!(
            export(&out, &copies, files.clone(), || {
                fs::write(out.join("mine"), b"external")?;
                Ok(())
            })
            .is_err()
        );
        assert_eq!(fs::read(out.join("mine")).unwrap(), b"external");
        assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
        let fresh = temp.path().join("fresh");
        fs::create_dir(&fresh).unwrap();
        let copied = [(copies[0].0.clone(), fresh.join("stream/model.yft"))];
        let written = export(&fresh, &copied, BTreeMap::new(), || Ok(())).unwrap();
        assert_eq!(written, [fresh.join("stream/model.yft")]);
        assert_eq!(fs::read(&written[0]).unwrap(), b"unchanged");
    }
}
