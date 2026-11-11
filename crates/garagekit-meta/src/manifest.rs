//! Reads `fxmanifest.lua` / `__resource.lua` without running Lua.
//!
//! Manifests are Lua, but in practice every directive is `name <args>` where each arg is a
//! string literal or a table of string literals: `data_file 'CARCOLS_FILE' 'data/carcols.meta'`,
//! `files { 'data/*.meta' }`, `client_script('a.lua')`. We tokenize the Lua (strings, long
//! strings, comments, identifiers, braces) and collect those call chains. Anything we can't
//! understand is skipped, never fatal.

use serde::Serialize;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Manifest {
    /// `fxmanifest.lua` or `__resource.lua`.
    pub file_name: String,
    /// Set when the manifest exists but couldn't be opened (locked, no permission).
    pub unreadable: Option<String>,
    pub fx_version: Option<String>,
    pub games: Vec<String>,
    /// `(type, path or glob)`, e.g. `("VEHICLE_METADATA_FILE", "data/vehicles.meta")`.
    pub data_files: Vec<DataFile>,
    pub files: Vec<String>,
    pub client_scripts: Vec<String>,
    pub server_scripts: Vec<String>,
    pub shared_scripts: Vec<String>,
    pub escrow_ignore: Vec<String>,
    pub dependencies: Vec<String>,
    pub lua54: bool,
    /// Every directive in order, for the advanced view.
    pub directives: Vec<Directive>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DataFile {
    pub kind: String,
    pub path: String,
    /// 1-based line in the manifest.
    pub line: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Directive {
    pub name: String,
    pub args: Vec<String>,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Str(String),
    Open,
    Close,
    Other,
}

fn tokenize(src: &str) -> Vec<(Tok, usize)> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut line = 1;
    while i < b.len() {
        let c = b[i];
        match c {
            b'\n' => {
                line += 1;
                i += 1;
            }
            b' ' | b'\t' | b'\r' | b',' | b';' | b'(' | b')' => i += 1,
            b'-' if b.get(i + 1) == Some(&b'-') => {
                i += 2;
                if let Some(level) = long_bracket_level(b, i) {
                    let (end, lines) = skip_long(b, i, level);
                    line += lines;
                    i = end;
                } else {
                    while i < b.len() && b[i] != b'\n' {
                        i += 1;
                    }
                }
            }
            b'[' if long_bracket_level(b, i).is_some() => {
                let level = long_bracket_level(b, i).unwrap_or(0);
                let start_line = line;
                let content_start = i + level + 2;
                let (end, lines) = skip_long(b, i, level);
                line += lines;
                let content_end = end.saturating_sub(level + 2).max(content_start);
                let mut s = String::from_utf8_lossy(&b[content_start.min(b.len())..content_end.min(b.len())]).into_owned();
                if s.starts_with('\n') {
                    s.remove(0);
                }
                out.push((Tok::Str(s), start_line));
                i = end;
            }
            b'\'' | b'"' => {
                let quote = c;
                let start_line = line;
                i += 1;
                let mut s = Vec::new();
                while i < b.len() && b[i] != quote {
                    if b[i] == b'\\' && i + 1 < b.len() {
                        i += 1;
                        // A backslash before a line break continues the string on the next line.
                        if b[i] == b'\r' && b.get(i + 1) == Some(&b'\n') {
                            i += 1;
                        }
                        if b[i] == b'\n' {
                            line += 1;
                        }
                        s.push(match b[i] {
                            b'n' => b'\n',
                            b't' => b'\t',
                            b'r' => b'\r',
                            other => other,
                        });
                    } else if b[i] == b'\n' {
                        break; // unterminated string: stop at end of line
                    } else {
                        s.push(b[i]);
                    }
                    i += 1;
                }
                // Past the closing quote, but never past the newline of an unterminated string:
                // the main loop has to see it to keep counting lines.
                if i < b.len() && b[i] == quote {
                    i += 1;
                }
                out.push((Tok::Str(String::from_utf8_lossy(&s).into_owned()), start_line));
            }
            b'{' => {
                out.push((Tok::Open, line));
                i += 1;
            }
            b'}' => {
                out.push((Tok::Close, line));
                i += 1;
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'.') {
                    i += 1;
                }
                out.push((Tok::Ident(src[start..i].to_string()), line));
            }
            _ => {
                out.push((Tok::Other, line));
                i += 1;
            }
        }
    }
    out
}

/// `[[` is level 0, `[==[` is level 2. `i` points at the first `[`.
fn long_bracket_level(b: &[u8], i: usize) -> Option<usize> {
    if b.get(i) != Some(&b'[') {
        return None;
    }
    let mut j = i + 1;
    while b.get(j) == Some(&b'=') {
        j += 1;
    }
    (b.get(j) == Some(&b'[')).then_some(j - i - 1)
}

/// Returns (index after the closing bracket, newlines skipped).
fn skip_long(b: &[u8], i: usize, level: usize) -> (usize, usize) {
    let mut j = i + level + 2;
    let mut lines = 0;
    while j < b.len() {
        if b[j] == b'\n' {
            lines += 1;
        }
        if b[j] == b']' && b[j + 1..].iter().take(level).all(|&c| c == b'=') && b.get(j + 1 + level) == Some(&b']') {
            return (j + level + 2, lines);
        }
        j += 1;
    }
    (b.len(), lines)
}

pub fn parse(file_name: &str, src: &str) -> Manifest {
    let toks = tokenize(src.trim_start_matches('\u{feff}'));
    let mut m = Manifest { file_name: file_name.to_string(), ..Default::default() };
    let mut i = 0;
    while i < toks.len() {
        let (Tok::Ident(name), line) = &toks[i] else {
            i += 1;
            continue;
        };
        let line = *line;
        let name = name.clone();
        i += 1;
        let mut args = Vec::new();
        // Collect consecutive string / table-of-string args.
        loop {
            match toks.get(i) {
                Some((Tok::Str(s), _)) => {
                    args.push(s.clone());
                    i += 1;
                }
                Some((Tok::Open, _)) => {
                    i += 1;
                    let mut depth = 1;
                    while i < toks.len() && depth > 0 {
                        match &toks[i].0 {
                            Tok::Open => depth += 1,
                            Tok::Close => depth -= 1,
                            Tok::Str(s) if depth == 1 => args.push(s.clone()),
                            _ => {}
                        }
                        i += 1;
                    }
                }
                _ => break,
            }
        }
        if args.is_empty() && !matches!(name.as_str(), "lua54") {
            continue;
        }
        apply(&mut m, &name, &args, line);
        m.directives.push(Directive { name, args, line });
    }
    m
}

fn apply(m: &mut Manifest, name: &str, args: &[String], line: usize) {
    match name {
        "fx_version" | "resource_manifest_version" => m.fx_version = args.first().cloned(),
        "game" | "games" => m.games.extend(args.iter().cloned()),
        "data_file" => {
            if let [kind, path, ..] = args {
                m.data_files.push(DataFile { kind: kind.clone(), path: normalize_rel(path), line });
            }
        }
        "file" | "files" => m.files.extend(args.iter().map(|a| normalize_rel(a))),
        "client_script" | "client_scripts" => m.client_scripts.extend(args.iter().cloned()),
        "server_script" | "server_scripts" => m.server_scripts.extend(args.iter().cloned()),
        "shared_script" | "shared_scripts" => m.shared_scripts.extend(args.iter().cloned()),
        "escrow_ignore" => m.escrow_ignore.extend(args.iter().cloned()),
        "dependency" | "dependencies" => m.dependencies.extend(args.iter().cloned()),
        "lua54" => m.lua54 = args.first().is_none_or(|a| a == "yes"),
        _ => {}
    }
}

/// Forward slashes, no leading `./` or `/` (however many, in any order).
pub fn normalize_rel(p: &str) -> String {
    let p = p.trim().replace('\\', "/");
    let mut rest = p.as_str();
    loop {
        let next = rest.trim_start_matches(|c: char| c == '/' || c.is_whitespace());
        let next = next.strip_prefix("./").unwrap_or(next);
        if next.len() == rest.len() {
            return next.to_string();
        }
        rest = next;
    }
}

/// Every vehicle-related `data_file` type FiveM understands, with a plain-English name.
pub fn data_file_label(kind: &str) -> &'static str {
    match kind {
        "VEHICLE_METADATA_FILE" => "Vehicle info (vehicles.meta)",
        "CARCOLS_FILE" => "Mod kits, liveries & sirens (carcols.meta)",
        "VEHICLE_VARIATION_FILE" => "Colours & kits per car (carvariations.meta)",
        "HANDLING_FILE" => "Handling (handling.meta)",
        "VEHICLE_LAYOUTS_FILE" => "Seats & animations (vehiclelayouts.meta)",
        "DLCTEXT_FILE" => "Names (dlctext.meta)",
        "CONTENT_UNLOCKING_META_FILE" => "Unlocks (contentunlocks.meta)",
        "CARCONTENTUNLOCKS_FILE" => "Car unlocks",
        "VEHICLE_SHOP_DLC_FILE" => "Vehicle shop data",
        "AUDIO_GAMEDATA" => "Engine sound game data",
        "AUDIO_SOUNDDATA" => "Engine sound data",
        "AUDIO_SYNTHDATA" => "Engine sound synth data",
        "AUDIO_WAVEPACK" => "Engine sound wave pack",
        "PTFXASSETINFO_FILE" => "Particle effects",
        "WEAPONINFO_FILE" => "Vehicle weapons",
        "EXPLOSION_INFO_FILE" => "Explosions",
        "HANDLING_FILE_EXTRA" | "VFXVEHICLEINFO_FILE" => "Vehicle effects",
        _ => "Other data file",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typical_vehicle_manifest() {
        let src = "\u{feff}fx_version 'cerulean'\ngame \"gta5\"\n-- data_file 'IGNORED' 'x'\n--[[ data_file 'ALSO' 'ignored' ]]\nfiles {\n  'data/**/*.meta',\n  \"data/vehicles.meta\",\n}\ndata_file 'VEHICLE_METADATA_FILE' 'data/vehicles.meta'\ndata_file('CARCOLS_FILE')('data\\\\carcols.meta')\nclient_script 'vehicle_names.lua'\nlua54 'yes'\nescrow_ignore { 'stream/*.ytd' }\n";
        let m = parse("fxmanifest.lua", src);
        assert_eq!(m.fx_version.as_deref(), Some("cerulean"));
        assert_eq!(m.games, vec!["gta5"]);
        assert_eq!(m.files, vec!["data/**/*.meta", "data/vehicles.meta"]);
        assert_eq!(
            m.data_files,
            vec![
                DataFile { kind: "VEHICLE_METADATA_FILE".into(), path: "data/vehicles.meta".into(), line: 9 },
                DataFile { kind: "CARCOLS_FILE".into(), path: "data/carcols.meta".into(), line: 10 },
            ]
        );
        assert_eq!(m.client_scripts, vec!["vehicle_names.lua"]);
        assert!(m.lua54);
        assert_eq!(m.escrow_ignore, vec!["stream/*.ytd"]);
    }

    #[test]
    fn garbage_does_not_panic() {
        for src in ["data_file '", "[[", "--[==[", "files { { 'a' ", "'\\", "data_file [=[A]=] [[b]]"] {
            let _ = parse("x", src);
        }
        let m = parse("x", "data_file [=[A]=] [[b]]");
        assert_eq!(m.data_files[0].kind, "A");
        assert_eq!(m.data_files[0].path, "b");
    }
}
