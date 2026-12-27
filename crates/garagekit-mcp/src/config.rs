use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

const HELP: &str = "GarageKit MCP server (stdio)

garagekit-mcp --root <resources folder> [--output <separate folder>] [--allow-fixes]

Use existing absolute folder paths. Without the optional flags all tools are read-only.
--output       Allow building new packs only under this separate output folder.
--allow-fixes  Allow one previewed conflict repair after local confirmation.
--version      Print the version and exit.
--help         Print this help and exit.";

#[derive(Clone, Debug)]
pub(crate) struct Config {
    pub root: PathBuf,
    pub output: Option<PathBuf>,
    pub allow_fixes: bool,
}

fn folder(path: &Path, flag: &str) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err(format!("{flag} needs an absolute folder path."));
    }
    let canonical =
        fs::canonicalize(path).map_err(|e| format!("Cannot open {flag} folder. {e}"))?;
    fs::read_dir(&canonical).map_err(|e| format!("Cannot read {flag} folder. {e}"))?;
    Ok(canonical)
}

fn within(child: &Path, parent: &Path) -> bool {
    #[cfg(windows)]
    {
        let child = child.to_string_lossy().to_lowercase();
        let parent = parent.to_string_lossy().to_lowercase();
        Path::new(&child).starts_with(parent)
    }
    #[cfg(not(windows))]
    child.starts_with(parent)
}

impl Config {
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Option<Self>, String> {
        let mut args = args.into_iter();
        let (mut root, mut output, mut allow_fixes) = (None, None, false);
        while let Some(flag) = args.next() {
            match flag.to_str() {
                Some("--help" | "-h") => {
                    println!("{HELP}");
                    return Ok(None);
                }
                Some("--version" | "-V") => {
                    println!("GarageKit MCP {}", env!("CARGO_PKG_VERSION"));
                    return Ok(None);
                }
                Some("--root") if root.is_none() => {
                    root = Some(PathBuf::from(args.next().ok_or("Missing --root value.")?));
                }
                Some("--output") if output.is_none() => {
                    output = Some(PathBuf::from(args.next().ok_or("Missing --output value.")?));
                }
                Some("--allow-fixes") if !allow_fixes => allow_fixes = true,
                _ => {
                    return Err(
                        "Unknown or duplicate option. Use --help for the available options.".into(),
                    );
                }
            }
        }
        let root = folder(
            root.as_deref()
                .ok_or("Choose a resources folder with --root. See --help.")?,
            "--root",
        )?;
        let output = output.map(|p| folder(&p, "--output")).transpose()?;
        if let Some(out) = &output
            && (within(out, &root) || within(&root, out))
        {
            return Err("Choose a separate output folder outside the resources folder. Neither folder may contain the other.".into());
        }
        Ok(Some(Self {
            root,
            output,
            allow_fixes,
        }))
    }

    // Re-check the configured destinations on use, including after a preview.
    pub fn check_root(&self) -> Result<(), String> {
        if folder(&self.root, "--root")? != self.root {
            return Err("The resources folder changed. Restart the MCP connection.".into());
        }
        Ok(())
    }

    pub fn checked_output(&self) -> Result<&Path, String> {
        let out = self
            .output
            .as_deref()
            .ok_or("Pack building is disabled for this connection.")?;
        if folder(out, "--output")? != out {
            return Err("The output folder changed. Restart the MCP connection.".into());
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_an_explicit_existing_root_and_separate_output() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("resources");
        let child = root.join("subfolder");
        fs::create_dir_all(&child).unwrap();
        assert!(Config::parse([]).is_err());
        assert!(Config::parse(["--root".into(), ".".into()]).is_err());
        assert!(Config::parse(["--root".into(), root.join("missing").into()]).is_err());
        assert!(
            Config::parse([
                "--root".into(),
                root.clone().into(),
                "--allow-fixes".into(),
                "--allow-fixes".into()
            ])
            .is_err()
        );
        for out in [dir.path(), root.as_path(), child.as_path()] {
            assert!(
                Config::parse([
                    "--root".into(),
                    root.clone().into(),
                    "--output".into(),
                    out.into()
                ])
                .is_err()
            );
        }
        let config = Config::parse(["--root".into(), root.into()])
            .unwrap()
            .unwrap();
        assert!(config.output.is_none() && !config.allow_fixes);
        assert!(config.checked_output().is_err());
    }
}
