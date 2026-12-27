//! Shared file operations for packs, repairs and livery exports.
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

/// Scratch files left by an interrupted write must never enter a new export.
pub fn is_backup_or_staged(name_lower: &str) -> bool {
    name_lower.ends_with(".bak")
        || name_lower.starts_with(".gk-stage-")
        || name_lower.starts_with(".gk-old-")
}

/// Compare files in bounded memory. A read failure is never proof of equality.
pub fn same_file_contents(a: &Path, b: &Path) -> io::Result<bool> {
    let (mut a, mut b) = (File::open(a)?, File::open(b)?);
    let mut left = a.metadata()?.len();
    if b.metadata()?.len() != left {
        return Ok(false);
    }
    let (mut x, mut y) = (vec![0; 65536], vec![0; 65536]);
    while left > 0 {
        let n = left.min(x.len() as u64) as usize;
        a.read_exact(&mut x[..n])?;
        b.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] {
            return Ok(false);
        }
        left -= n as u64;
    }
    Ok(a.read(&mut x)? == 0 && b.read(&mut y)? == 0)
}

/// An export may only take the place of an empty ordinary directory or a missing path.
pub fn check_output(path: &Path) -> io::Result<()> {
    check_path(path)?;
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() || !m.is_dir() => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} isn't an ordinary directory", path.display()),
        )),
        Ok(_) if fs::read_dir(path)?.next().is_some() => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} is not empty. Choose an empty folder.", path.display()),
        )),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Publish a fully prepared folder. Never remove a non-empty output on error.
pub fn publish_folder(stage: &Path, out: &Path) -> io::Result<()> {
    check_output(out)?;
    let was_empty = out.try_exists()?;
    if was_empty {
        fs::remove_dir(out)?;
    }
    if let Err(err) = fs::rename(stage, out) {
        if was_empty {
            let _ = fs::create_dir(out);
        }
        return Err(err);
    }
    Ok(())
}

/// Reject junctions, links and paths containing parent traversal, including
/// in an output's already existing ancestors.
pub fn check_path(path: &Path) -> io::Result<()> {
    if path
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(invalid(format!(
            "Refusing parent traversal in {}",
            path.display()
        )));
    }
    for part in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        match fs::symlink_metadata(part) {
            Ok(m) if m.file_type().is_symlink() || (!m.is_file() && !m.is_dir()) => {
                return Err(invalid(format!(
                    "Refusing a linked or special path at {}",
                    part.display()
                )));
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn invalid(reason: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn matches_bytes(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    let mut f = File::open(path)?;
    if f.metadata()?.len() != bytes.len() as u64 {
        return Ok(false);
    }
    let mut buf = vec![0; 65536];
    for chunk in bytes.chunks(buf.len()) {
        f.read_exact(&mut buf[..chunk.len()])?;
        if &buf[..chunk.len()] != chunk {
            return Ok(false);
        }
    }
    Ok(f.read(&mut buf)? == 0)
}

fn write_new(path: &Path, bytes: &[u8]) -> io::Result<File> {
    check_path(path)?;
    fs::create_dir_all(
        path.parent()
            .ok_or_else(|| invalid("Missing parent folder".into()))?,
    )?;
    let mut f = File::create_new(path)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(f)
}

fn stage(path: &Path, bytes: &[u8]) -> io::Result<tempfile::NamedTempFile> {
    check_path(path)?;
    let parent = path
        .parent()
        .ok_or_else(|| invalid("Missing output folder".into()))?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::Builder::new()
        .prefix(".gk-stage-")
        .tempfile_in(parent)?;
    temp.write_all(bytes)?;
    if let Ok(meta) = fs::metadata(path) {
        temp.as_file().set_permissions(meta.permissions())?;
    }
    temp.as_file().sync_all()?;
    Ok(temp)
}

struct Change {
    path: PathBuf,
    original: Option<Vec<u8>>,
    bytes: Vec<u8>,
    backup: Option<PathBuf>,
}

impl Change {
    fn verify(&self) -> io::Result<()> {
        let path = &self.path;
        check_path(path)?;
        if let Some(original) = &self.original {
            if fs::metadata(path)?.permissions().readonly() {
                return Err(invalid(format!("{} is read-only", path.display())));
            }
            if !matches_bytes(path, original)? {
                return Err(invalid(format!(
                    "{} changed since review. Reload and try again.",
                    path.display()
                )));
            }
        } else if path.try_exists()? {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} already exists", path.display()),
            ));
        }
        Ok(())
    }

    fn undo(&self) -> io::Result<()> {
        check_path(&self.path)?;
        let staged = self
            .original
            .as_ref()
            .map(|b| stage(&self.path, b))
            .transpose()?;
        if !matches_bytes(&self.path, &self.bytes)? {
            return Err(invalid("a later edit was preserved".to_owned()));
        }
        if let Some(temp) = staged {
            temp.persist(&self.path).map_err(|e| e.error)?;
        } else {
            fs::remove_file(&self.path)?;
        }
        Ok(())
    }
}

/// A single reviewed operation. No destination is changed until all stages,
/// original bytes, backups and the human-readable recovery list are ready.
pub struct WriteBatch {
    changes: Vec<Change>,
    pub directory: PathBuf,
}

impl WriteBatch {
    /// Reserve a unique name without writing during planning.
    pub fn new(parent: &Path) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let no = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let directory = parent.join(format!("{time}-{}-{no}", std::process::id()));
        Self {
            changes: Vec::new(),
            directory,
        }
    }

    pub fn receipt(&self) -> PathBuf {
        self.directory.join("RESTORE.txt")
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// Back up metadata next to its source. Stream assets instead supply a
    /// backup destination outside stream/ so the server cannot load a backup.
    pub fn add(
        &mut self,
        path: PathBuf,
        original: Option<Vec<u8>>,
        bytes: Vec<u8>,
        backup: Option<PathBuf>,
    ) -> io::Result<Option<PathBuf>> {
        if self.changes.iter().any(|c| {
            c.path == path
                || c.path
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&path.to_string_lossy())
        }) {
            return Err(invalid(format!(
                "Two changes target {}. Review them separately.",
                path.display()
            )));
        }
        let backup = original.as_ref().map(|_| {
            backup.unwrap_or_else(|| {
                let mut name = path.as_os_str().to_owned();
                name.push(".");
                name.push(self.directory.file_name().expect("generated run directory"));
                name.push(".bak");
                PathBuf::from(name)
            })
        });
        self.changes.push(Change {
            path,
            original,
            bytes,
            backup: backup.clone(),
        });
        Ok(backup)
    }

    pub fn commit(&self) -> io::Result<()> {
        self.commit_with(|| Ok(()))
    }

    fn commit_with(&self, mut before_write: impl FnMut() -> io::Result<()>) -> io::Result<()> {
        if self.is_empty() {
            return Ok(());
        }
        for c in &self.changes {
            c.verify()?;
        }
        check_path(&self.directory)?;
        fs::create_dir_all(self.directory.parent().unwrap())?;
        fs::create_dir(&self.directory)?;
        let staged = self
            .changes
            .iter()
            .map(|c| stage(&c.path, &c.bytes))
            .collect::<io::Result<Vec<_>>>()?;
        let mut guide = String::from(
            "GarageKit recovery instructions\r\n\r\nStop the affected resources before restoring. Save a copy of any later edits. Compare the current file with the installed SHA-256 below (PowerShell: Get-FileHash -LiteralPath 'full path'). If the hash is different, leave that file alone and review the write log and any later edits. Verify each backup against its original SHA-256 before copying it back. Only remove files created by this run.\r\n\r\n",
        );
        for (c, temp) in self.changes.iter().zip(&staged) {
            if let (Some(bytes), Some(backup)) = (&c.original, &c.backup) {
                write_new(backup, bytes)?;
                guide.push_str(&format!(
                    "RESTORE {}\r\n   FROM {}\r\n   Original SHA-256: {:X}\r\n",
                    c.path.display(),
                    backup.display(),
                    Sha256::digest(bytes)
                ));
            } else if !c.path.starts_with(&self.directory) {
                guide.push_str(&format!("REMOVE new file {}\r\n", c.path.display()));
            } else {
                continue;
            }
            guide.push_str(&format!(
                "   Installed SHA-256: {:X}\r\n   Temporary copy if interrupted: {}\r\n\r\n",
                Sha256::digest(&c.bytes),
                temp.path().display()
            ));
        }
        guide.push_str("\r\nRestart the resource after restoring. Keep this folder until you have verified the result.\r\n\r\nWrite log\r\n");
        let mut log = write_new(&self.receipt(), guide.as_bytes())?;
        let mut count = 0;
        let result = (|| -> io::Result<()> {
            for c in &self.changes {
                c.verify()?;
            }
            for (c, temp) in self.changes.iter().zip(staged) {
                before_write()?;
                c.verify()?;
                if c.original.is_some() {
                    temp.persist(&c.path).map_err(|e| e.error)?;
                } else {
                    temp.persist_noclobber(&c.path).map_err(|e| e.error)?;
                }
                count += 1;
                writeln!(log, "Saved {}", c.path.display())?;
                log.sync_all()?;
            }
            writeln!(log, "Completed. All {count} files were saved.")?;
            log.sync_all()
        })();
        if let Err(e) = result {
            let mut failed = Vec::new();
            for c in self.changes[..count].iter().rev() {
                if let Err(error) = c.undo() {
                    failed.push(format!("{} ({error})", c.path.display()));
                }
            }
            let status = if failed.is_empty() {
                "Rolled back. No GarageKit changes remain in the selected files.".to_owned()
            } else {
                format!("Recovery needed for {}.", failed.join(", "))
            };
            let _ = writeln!(log, "Stopped after {count} files. {e}. {status}");
            let _ = log.sync_all();
            return Err(io::Error::new(
                e.kind(),
                format!(
                    "{e}. {status} Recovery instructions in {}",
                    self.receipt().display()
                ),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exit without unwinding between two real file replacements. Only the
    /// subprocess exits early, and only inside a new directory owned by this test.
    #[test]
    fn interrupted_commit_leaves_an_actionable_recovery_log() {
        const CHILD: &str = "GARAGEKIT_TEST_INTERRUPTED_BATCH";
        if let Some(parent) = std::env::var_os(CHILD) {
            let dir = PathBuf::from(parent).join("interrupted");
            fs::create_dir(&dir).unwrap();
            let mut batch = WriteBatch::new(&dir.join(".garagekit-recovery"));
            for name in ["first", "second"] {
                let path = dir.join(name);
                fs::write(&path, name).unwrap();
                batch
                    .add(
                        path,
                        Some(name.as_bytes().to_vec()),
                        b"installed".to_vec(),
                        None,
                    )
                    .unwrap();
            }
            let mut n = 0;
            batch
                .commit_with(|| {
                    n += 1;
                    if n == 2 {
                        std::process::exit(47);
                    }
                    Ok(())
                })
                .unwrap();
            panic!("test interruption did not run");
        }
        let root = tempfile::tempdir().unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "storage::tests::interrupted_commit_leaves_an_actionable_recovery_log",
            ])
            .env(CHILD, root.path())
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(47), "{result:?}");
        let dir = root.path().join("interrupted");
        let first = dir.join("first");
        let second = dir.join("second");
        assert_eq!(fs::read(&first).unwrap(), b"installed");
        assert_eq!(fs::read(&second).unwrap(), b"second");
        let run = fs::read_dir(dir.join(".garagekit-recovery"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let guide = fs::read_to_string(run.join("RESTORE.txt")).unwrap();
        assert!(guide.contains(&format!("Saved {}", first.display())));
        assert!(!guide.contains(&format!("Saved {}", second.display())));
        assert!(!guide.contains("Completed."));
        for (path, name) in [(&first, "first"), (&second, "second")] {
            let backup = dir.join(format!(
                "{name}.{}.bak",
                run.file_name().unwrap().to_string_lossy()
            ));
            assert_eq!(fs::read_to_string(&backup).unwrap(), name);
            assert!(guide.contains(&format!("RESTORE {}", path.display())));
            assert!(guide.contains(&format!("FROM {}", backup.display())));
            if fs::read(path).unwrap() == b"installed" {
                fs::copy(backup, path).unwrap();
            }
            assert_eq!(fs::read_to_string(path).unwrap(), name);
        }
        for f in fs::read_dir(&dir).unwrap().flatten() {
            if f.file_name().to_string_lossy().starts_with(".gk-stage-") {
                assert!(guide.contains(&f.path().display().to_string()));
            }
        }
    }

    #[test]
    fn all_backups_and_the_guide_precede_every_possible_failure() {
        for fail_at in 0..4 {
            let t = tempfile::tempdir().unwrap();
            let root = t
                .path()
                .join("[long path with spaces]".repeat(4))
                .join("parts".repeat(19))
                .join("models".repeat(10));
            fs::create_dir_all(&root).unwrap();
            let mut batch = WriteBatch::new(&t.path().join(".garagekit-recovery"));
            let mut backups = vec![];
            let paths = ["one", "new", "two", "last"].map(|s| root.join(s));
            for (i, path) in paths.iter().enumerate() {
                let original = (i != 1).then(|| vec![i as u8; 40]);
                if let Some(bytes) = &original {
                    fs::write(path, bytes).unwrap();
                }
                if let Some(backup) = batch
                    .add(path.clone(), original, vec![99; 40], None)
                    .unwrap()
                {
                    backups.push(backup);
                }
            }
            let mut attempt = 0;
            let result = batch.commit_with(|| {
                assert!(batch.receipt().is_file());
                assert_eq!(backups.len(), 3);
                assert!(backups.iter().all(|p| p.is_file()));
                if attempt == fail_at {
                    return Err(io::Error::other("simulated write failure"));
                }
                attempt += 1;
                Ok(())
            });
            assert!(result.unwrap_err().to_string().contains("Rolled back"));
            for (i, path) in paths.iter().enumerate() {
                if i == 1 {
                    assert!(!path.exists());
                } else {
                    assert_eq!(fs::read(path).unwrap(), vec![i as u8; 40]);
                }
            }
        }
    }

    #[test]
    fn rollback_restores_replacements_and_removes_creations() {
        for external_edit in [false, true] {
            let t = tempfile::tempdir().unwrap();
            let a = t.path().join("replace");
            let b = t.path().join("new");
            let c = t.path().join("last");
            fs::write(&a, b"old").unwrap();
            fs::write(&c, b"last").unwrap();
            let mut batch = WriteBatch::new(&t.path().join(".garagekit-recovery"));
            let backup = batch
                .add(a.clone(), Some(b"old".to_vec()), b"edited".to_vec(), None)
                .unwrap()
                .unwrap();
            batch.add(b.clone(), None, b"added".to_vec(), None).unwrap();
            batch
                .add(c.clone(), Some(b"last".to_vec()), b"final".to_vec(), None)
                .unwrap();
            let mut n = 0;
            let err = batch
                .commit_with(|| {
                    n += 1;
                    if n == 3 {
                        if external_edit {
                            fs::write(&a, b"external edit")?;
                            fs::write(&c, b"newer")?;
                        } else {
                            return Err(io::Error::other("simulated disk failure"));
                        }
                    }
                    Ok(())
                })
                .unwrap_err();
            assert_eq!(fs::read(&backup).unwrap(), b"old");
            assert!(!b.exists());
            assert!(
                !fs::read_dir(t.path())
                    .unwrap()
                    .flatten()
                    .any(|p| p.file_name().to_string_lossy().starts_with(".gk-"))
            );
            let guide = fs::read_to_string(batch.receipt()).unwrap();
            for bytes in ["old", "edited", "added", "last", "final"] {
                assert!(guide.contains(&format!("{:X}", Sha256::digest(bytes))));
            }
            assert!(
                guide.contains("REMOVE new file") && guide.contains(&backup.display().to_string())
            );
            if external_edit {
                assert!(
                    err.to_string().contains("changed since") && guide.contains("Recovery needed")
                );
                assert_eq!(fs::read(a).unwrap(), b"external edit");
                assert_eq!(fs::read(c).unwrap(), b"newer");
            } else {
                assert!(guide.contains("Rolled back"));
                assert_eq!(fs::read(a).unwrap(), b"old");
                assert_eq!(fs::read(c).unwrap(), b"last");
            }
        }
    }

    #[test]
    fn preflight_rejects_stale_and_readonly_targets_before_any_writes() {
        let t = tempfile::tempdir().unwrap();
        let a = t.path().join("new");
        let b = t.path().join("old");
        fs::write(&b, b"old").unwrap();
        let mut batch = WriteBatch::new(t.path());
        batch.add(a.clone(), None, b"new".to_vec(), None).unwrap();
        batch
            .add(b.clone(), Some(b"old".to_vec()), b"changed".to_vec(), None)
            .unwrap();
        let original = fs::metadata(&b).unwrap().permissions();
        let mut ro = original.clone();
        ro.set_readonly(true);
        fs::set_permissions(&b, ro).unwrap();
        assert!(batch.commit().is_err());
        fs::set_permissions(&b, original).unwrap();
        fs::write(&b, b"other").unwrap();
        assert!(batch.commit().is_err());
        assert!(!a.exists());
        assert_eq!(fs::read_dir(t.path()).unwrap().count(), 1);
    }

    #[test]
    fn new_file_created_during_commit_is_never_overwritten() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("new");
        let mut batch = WriteBatch::new(t.path());
        batch
            .add(path.clone(), None, b"ours".to_vec(), None)
            .unwrap();
        assert!(batch.commit_with(|| fs::write(&path, b"theirs")).is_err());
        assert_eq!(fs::read(path).unwrap(), b"theirs");
    }
}
