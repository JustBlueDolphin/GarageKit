//! Shared helpers for the robustness tests: a seeded RNG and the real-data corpus loader.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::time::Duration;

/// xorshift64*: deterministic, no dependency.
pub struct Rng(pub u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 { 0 } else { (self.next() >> 11) as usize % n }
    }
    pub fn chance(&mut self, pct: usize) -> bool {
        self.below(100) < pct
    }
    pub fn pick<'a, T>(&mut self, s: &'a [T]) -> &'a T {
        &s[self.below(s.len())]
    }
}

pub fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

pub fn seed() -> u64 {
    env_usize("GK_FUZZ_SEED", 0xC0FFEE) as u64
}

/// The per-file time budget. Debug builds run the crate itself unoptimised, so they get slack.
pub fn limit() -> Duration {
    if cfg!(debug_assertions) { Duration::from_secs(4) } else { Duration::from_secs(1) }
}

#[derive(Default)]
pub struct Corpus {
    pub metas: Vec<(String, Vec<u8>)>,
    pub manifests: Vec<(String, Vec<u8>)>,
    pub lua: Vec<(String, Vec<u8>)>,
}

/// Real files from `GK_FUZZ_CORPUS` or `GARAGEKIT_TEST_SERVER` (if set), picked by a fixed stride so the
/// selection is stable. Always includes a few embedded samples so the tests mean something
/// on a machine without the data.
pub fn corpus(max_each: usize, max_bytes: u64) -> Corpus {
    let mut c = Corpus::default();
    c.metas.push(("embedded:vehicles".into(), br#"<?xml version="1.0" encoding="UTF-8"?>
<CVehicleModelInfo__InitDataList>
  <residentTxd>vehshare</residentTxd>
  <InitDatas>
    <Item>
      <modelName>mycar</modelName><txdName>mycar</txdName><handlingId>MYCAR</handlingId>
      <gameName>MYCAR</gameName><vehicleMakeName>OBEY</vehicleMakeName><flags>FLAG_A FLAG_B</flags>
    </Item>
  </InitDatas>
  <txdRelationships><Item><parent>vehshare</parent><child>mycar</child></Item></txdRelationships>
</CVehicleModelInfo__InitDataList>"#.to_vec()));
    c.metas.push(("embedded:carcols".into(), br#"<CVehicleModelInfoVarGlobal><Kits><Item><kitName>1_mycar_modkit</kitName><id value="1"/><kitType>MKT_STANDARD</kitType>
<visibleMods><Item><modelName>mycar_bumf</modelName><modShopLabel>X</modShopLabel><type>VMT_BUMPER_F</type><bone>chassis</bone><linkedModels><Item>a</Item></linkedModels></Item></visibleMods>
<statMods><Item/></statMods></Item></Kits><Sirens><Item><id value="1"/><name>s</name></Item></Sirens><Lights><Item><id value="2"/></Item></Lights></CVehicleModelInfoVarGlobal>"#.to_vec()));
    c.metas.push(("embedded:variations".into(), br#"<CVehicleModelInfoVariation><variationData><Item><modelName>mycar</modelName><colors><Item><indices/></Item></colors><kits><Item>1_mycar_modkit</Item></kits><lightSettings value="1"/><sirenSettings value="0"/></Item></variationData></CVehicleModelInfoVariation>"#.to_vec()));
    c.metas.push(("embedded:handling".into(), br#"<CHandlingDataMgr><HandlingData><Item type="CHandlingData"><handlingName>MYCAR</handlingName><fMass value="1400.0"/><vecCentreOfMassOffset x="0" y="0.1" z="0"/><strModelFlags>440010</strModelFlags><SubHandlingData><Item type="CCarHandlingData"/><Item type="NULL"/></SubHandlingData></Item></HandlingData></CHandlingDataMgr>"#.to_vec()));
    c.manifests.push(("embedded:fx".into(), b"fx_version 'cerulean'\ngame 'gta5'\nfiles {\n  'data/**/*.meta', \"data/vehicles.meta\",\n}\ndata_file 'VEHICLE_METADATA_FILE' 'data/vehicles.meta'\ndata_file('CARCOLS_FILE')('data\\carcols.meta')\nclient_script 'names.lua'\nlua54 'yes'\nescrow_ignore { 'stream/*.ytd' }\n--[[ data_file 'X' 'y' ]]\n".to_vec()));
    c.lua.push(("embedded:labels".into(), b"AddTextEntry('MYCAR', 'My Car')\nAddTextEntryByHash(GetHashKey('x'), \"X \\\"Y\\\"\")\nAddTextEntry(`b`, 'B')\n-- AddTextEntry('C','c')\n".to_vec()));

    // Real files are optional: set GK_FUZZ_CORPUS (or GARAGEKIT_TEST_SERVER) to add them to the embedded corpus.
    let root = std::env::var("GK_FUZZ_CORPUS").or_else(|_| std::env::var("GARAGEKIT_TEST_SERVER")).map(PathBuf::from).unwrap_or_default();
    if root.is_dir() {
        let (mut metas, mut manifests, mut lua) = (Vec::new(), Vec::new(), Vec::new());
        for e in walkdir::WalkDir::new(&root).follow_links(false).sort_by_file_name().into_iter().flatten() {
            if !e.file_type().is_file() || e.metadata().map(|m| m.len()).unwrap_or(u64::MAX) > max_bytes {
                continue;
            }
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            let p = e.path().to_path_buf();
            if name.ends_with(".meta") {
                metas.push(p);
            } else if name == "fxmanifest.lua" || name == "__resource.lua" {
                manifests.push(p);
            } else if name.ends_with(".lua") {
                lua.push(p);
            }
        }
        let load = |paths: Vec<PathBuf>, keep: &dyn Fn(&[u8]) -> bool, out: &mut Vec<(String, Vec<u8>)>| {
            let step = (paths.len() / max_each.max(1)).max(1);
            for p in paths.into_iter().step_by(step) {
                if let Ok(b) = std::fs::read(&p)
                    && keep(&b)
                {
                    out.push((rel(&root, &p), b));
                }
            }
        };
        load(metas, &|_| true, &mut c.metas);
        load(manifests, &|_| true, &mut c.manifests);
        // Only Lua that actually registers labels is interesting for the label scanner.
        load(lua, &|b| b.windows(12).any(|w| w == b"AddTextEntry"), &mut c.lua);
    }
    c
}

fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

pub fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join("gk-meta-tests").join(name);
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Kills the process (after saving the input) when one fuzz case runs past `secs`: a hang can't be
/// caught by the per-case time check, which only fires after the case returns.
pub struct Watchdog(std::sync::Arc<std::sync::Mutex<(std::time::Instant, String, Vec<u8>, bool)>>);

impl Watchdog {
    pub fn start(tag: &str, secs: u64) -> Watchdog {
        let state = std::sync::Arc::new(std::sync::Mutex::new((std::time::Instant::now(), String::new(), Vec::new(), false)));
        let (s2, dir, tag) = (state.clone(), scratch("fuzz-hang"), tag.to_string());
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(500));
            let g = s2.lock().unwrap();
            if g.3 && g.0.elapsed().as_secs() >= secs {
                let f = dir.join(format!("{tag}-hang.bin"));
                let _ = std::fs::write(&f, &g.2);
                eprintln!("HANG: {tag} {} ran > {secs}s, input ({} bytes) saved to {}", g.1, g.2.len(), f.display());
                std::process::exit(3);
            }
        });
        Watchdog(state)
    }
    pub fn arm(&self, what: String, input: &[u8]) {
        *self.0.lock().unwrap() = (std::time::Instant::now(), what, input.to_vec(), true);
    }
    pub fn disarm(&self) {
        self.0.lock().unwrap().3 = false;
    }
}
