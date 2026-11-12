//! Narrow, backed-up vehicle metadata edits. Reload the workspace after a successful edit.
use crate::{metas, workspace::Workspace, xml};
use serde::Serialize;
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
#[derive(Debug, Clone, Serialize)]
pub struct FixReport {
    pub file: PathBuf,
    pub backup: Option<PathBuf>,
    pub old_sound: Option<String>,
    pub new_sound: String,
    pub changed: bool,
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn unique_file(path: &Path, suffix: &str) -> io::Result<(PathBuf, fs::File)> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    for seq in 0..1000 {
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".{stamp}.{seq}.{suffix}"));
        let name = PathBuf::from(name);
        match OpenOptions::new().write(true).create_new(true).open(&name) {
            Ok(f) => return Ok((name, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not reserve a unique backup/temp name",
    ))
}
/// Change exactly one car's audioNameHash. Refuses stale workspaces, repaired/non-UTF8
/// XML, ambiguous fields, escrow, and linked paths. Backup is the exact original bytes.
/// Sound must be a plain name/hash token; this does not assert that the sound exists.
pub fn set_audio_name(ws: &Workspace, car: usize, sound: &str) -> io::Result<FixReport> {
    if sound.is_empty()
        || sound.len() > 256
        || !sound
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(invalid(
            "sound must be a nonempty name containing letters, digits or underscores",
        ));
    }
    let v = ws
        .vehicles
        .get(car)
        .ok_or_else(|| invalid("car index is out of range"))?;
    let r = ws
        .resources
        .get(v.entry.res)
        .ok_or_else(|| invalid("resource index is out of range"))?;
    let m = r
        .metas
        .get(v.entry.meta)
        .ok_or_else(|| invalid("meta index is out of range"))?;
    let entry = m
        .data
        .vehicles
        .get(v.entry.idx)
        .ok_or_else(|| invalid("vehicle entry is out of range"))?;
    if m.error.is_some() || !m.repairs.is_empty() {
        return Err(invalid(
            "refusing unreadable or repaired XML; reload a clean file first",
        ));
    }
    let path = r.root.join(&m.rel);
    let root = r.root.canonicalize()?;
    if !path.canonicalize()?.starts_with(&root) {
        return Err(invalid("meta path escapes the resource"));
    }
    let mut ancestor = path.as_path();
    while ancestor != r.root {
        if fs::symlink_metadata(ancestor)?.file_type().is_symlink() {
            return Err(invalid("refusing linked file or directory"));
        }
        ancestor = ancestor
            .parent()
            .ok_or_else(|| invalid("invalid resource path"))?;
    }
    if r.files.iter().any(|f| f.rel == m.rel && f.escrowed) {
        return Err(invalid("refusing escrowed metadata"));
    }
    let original = fs::read(&path)?;
    if original.starts_with(b"FXAP") {
        return Err(invalid("refusing escrowed metadata"));
    }
    if original != m.text.as_bytes() {
        return Err(invalid(
            "file changed since load, or its encoding was normalized; reload a clean UTF-8 file",
        ));
    }
    let text = std::str::from_utf8(&original).map_err(|_| invalid("metadata is not UTF-8"))?;
    let doc = xml::parse(text).ok_or_else(|| invalid("metadata cannot be parsed"))?;
    let node = doc
        .descendants()
        .find(|n| n.is_element() && n.range() == entry.span)
        .ok_or_else(|| invalid("vehicle span no longer matches"))?;
    let fields: Vec<_> = node
        .children()
        .filter(|n| n.has_tag_name("audioNameHash"))
        .collect();
    if fields.len() > 1 {
        return Err(invalid("multiple audioNameHash fields in this car"));
    }
    let old_sound = entry.audio_name.clone();
    let report = |backup, changed| FixReport {
        file: path.clone(),
        backup,
        old_sound: old_sound.clone(),
        new_sound: sound.into(),
        changed,
    };
    if fields.first().is_some_and(|n| n.text() == Some(sound)) {
        return Ok(report(None, false));
    }
    let element = format!("<audioNameHash>{sound}</audioNameHash>");
    let (range, replacement) = if let Some(field) = fields.first() {
        if field.children().any(|n| n.is_element()) || field.attributes().len() > 0 {
            return Err(invalid(
                "audioNameHash has unexpected attributes or child elements",
            ));
        }
        (field.range(), element)
    } else {
        let model = node
            .children()
            .find(|n| n.has_tag_name("modelName"))
            .ok_or_else(|| invalid("car has no modelName"))?;
        let at = model.range().end;
        let line_start = text[..model.range().start]
            .rfind('\n')
            .map(|p| p + 1)
            .unwrap_or(0);
        let indent = &text[line_start..model.range().start];
        let separator = if indent.chars().all(|c| c == ' ' || c == '\t') {
            format!(
                "{}{}",
                if text.contains("\r\n") { "\r\n" } else { "\n" },
                indent
            )
        } else {
            String::new()
        };
        (at..at, format!("{separator}{element}"))
    };
    let mut edited = text.to_owned();
    edited.replace_range(range.clone(), &replacement);
    // Exact prefix/suffix equality proves that no byte outside the one replacement changed.
    if edited[..range.start] != text[..range.start]
        || edited[range.start + replacement.len()..] != text[range.end..]
    {
        return Err(invalid("edit changed unrelated bytes"));
    }
    let parsed = metas::read(&m.rel, edited.as_bytes());
    if parsed.error.is_some()
        || !parsed.repairs.is_empty()
        || parsed.data.vehicles.len() != m.data.vehicles.len()
        || parsed
            .data
            .vehicles
            .get(v.entry.idx)
            .and_then(|e| e.audio_name.as_deref())
            != Some(sound)
    {
        return Err(invalid("edited metadata failed verification"));
    }
    let (backup, mut backup_file) = unique_file(&path, "bak")?;
    backup_file.write_all(&original)?;
    backup_file.sync_all()?;
    drop(backup_file);
    let (temp, mut temp_file) = unique_file(&path, "tmp")?;
    let result = (|| {
        temp_file.write_all(edited.as_bytes())?;
        temp_file.set_permissions(fs::metadata(&path)?.permissions())?;
        temp_file.sync_all()?;
        drop(temp_file);
        if fs::read(&path)? != original {
            return Err(invalid(
                "file changed during edit; original backup retained",
            ));
        }
        fs::rename(&temp, &path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result?;
    Ok(report(Some(backup), true))
}

/// One livery file to optimize: the file, its resource folder (backups go there, outside
/// `stream/`) and its path inside the resource.
#[derive(Debug, Clone)]
pub struct LiveryFile {
    pub path: PathBuf,
    pub resource_root: PathBuf,
    pub rel: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct OptimizeReport {
    /// (file, memory before, memory after)
    pub optimized: Vec<(PathBuf, u32, u32)>,
    /// (file, why it was left as it was)
    pub skipped: Vec<(PathBuf, String)>,
    pub backups: Vec<PathBuf>,
}

/// The car's oversized liveries as [`LiveryFile`]s, ready for [`optimize_liveries`] (which can run
/// on another thread).
pub fn livery_files(ws: &Workspace, car: usize) -> Vec<LiveryFile> {
    let Some(v) = ws.vehicles.get(car) else { return vec![] };
    crate::checks::oversized_liveries(ws, v)
        .into_iter()
        .map(|l| LiveryFile { path: l.path, resource_root: ws.resources[l.file.res].root.clone(), rel: ws.file(l.file).rel.clone() })
        .collect()
}

/// Shrink each livery so FiveM no longer calls it oversized (`formats::shrink`). The original is
/// copied to `<resource>/.garagekit-livery/<time>/backups/<path>.bak` first; the new file replaces it
/// only if it still has the bytes that were read. A file that can't be shrunk is left as it was.
pub fn optimize_liveries(files: &[LiveryFile]) -> OptimizeReport {
    use garagekit_core::formats::shrink::{FIVEM_LIMIT, shrink_textures};
    let run = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
    let mut report = OptimizeReport::default();
    for f in files {
        let result = (|| -> io::Result<(u32, u32, PathBuf)> {
            let original = fs::read(&f.path)?;
            let (shrunk, r) = shrink_textures(&original, FIVEM_LIMIT).map_err(|e| invalid(&e.to_string()))?;
            let backup = f.resource_root.join(".garagekit-livery").join(run.to_string()).join("backups").join(format!("{}.bak", f.rel));
            fs::create_dir_all(backup.parent().unwrap())?;
            if backup.exists() {
                return Err(invalid("a backup with this name already exists"));
            }
            fs::write(&backup, &original)?;
            let (temp, mut temp_file) = unique_file(&f.path, "tmp")?;
            let written = (|| {
                temp_file.write_all(&shrunk)?;
                temp_file.sync_all()?;
                drop(temp_file);
                if fs::read(&f.path)? != original {
                    return Err(invalid("the file changed while it was being optimized; it was left alone"));
                }
                fs::rename(&temp, &f.path)
            })();
            if written.is_err() {
                let _ = fs::remove_file(&temp);
            }
            written?;
            Ok((r.old_graphics, r.new_graphics, backup))
        })();
        match result {
            Ok((old, new, backup)) => {
                report.optimized.push((f.path.clone(), old, new));
                report.backups.push(backup);
            }
            Err(e) => report.skipped.push((f.path.clone(), e.to_string())),
        }
    }
    report
}
