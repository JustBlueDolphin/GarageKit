# GarageKit developer status

**Made with AI** · Windows beta 0.1.6-beta.1 · 27 December 2026

## Current beta

The workspace version is shared by all five crates. The desktop app and optional stdio MCP
companion ship together. See the [beta test plan](../../BETA-TESTING.md) and [MCP setup](../../MCP.md).
This candidate targets opt-in testing on offline copies. Leave live server folders untouched.

- Packs check manifest activation, protected files, audio headers, kit names, IDs and references.
  The writer verifies the whole staged set before publishing folders. A late failure identifies
  any completed folders. It never recursively removes a previously published folder.
- Repair plans retain exact XML ranges and reviewed bytes. The shared write batch backs up
  originals, writes a recovery log with SHA-256 values, then commits staged files. Failure
  triggers reverse rollback with checks for intervening edits.
- Livery jobs validate kit, model and label ownership. A separate export streams unchanged
  files. In-place installation records backups across resources and removal steps for new files.
- Background workers prepare conflict reviews. Active writes block folder changes, reloads
  and window closing until the app has a result. The scan includes sound-only warnings.

## Verify a candidate

1. Run `cargo test --workspace --locked`. Add `GARAGEKIT_TEST_LIVERY_CAR` and repeat the suite
   with an unlocked, disposable fixture. Run `cargo run --locked -p garagekit-livery --example livery_e2e`
   to check both export modes, decoded textures and undo. Use a fixture you can test locally.
2. Run `cargo test --locked --release -p garagekit-meta --test checks_prop --test fuzz -- --ignored`.
   The separate ignored desktop tests use `GARAGEKIT_TEST_SERVER` for read-only scans.
   `GARAGEKIT_TEST_FIX_COPY` must point to a separate throwaway copy. The repair test edits it.
3. Run `.\scripts\package-windows.ps1` on Windows. The package script checks versions,
   attribution, the executable version reported by MCP and every ZIP entry. It remaps local
   Rust source locations and checks both executables for the profile, Cargo, project and
   target paths before packaging. Use a fresh destination for repeat builds. Windows CI
   runs the default tests and package step.
4. Extract the ZIP on a clean Windows machine. Check desktop startup, settings migration,
   scaling, graphics and file permissions. Exercise the MCP permissions if enabled. Test
   handling, tuning kits, liveries, sirens, lights and merged audio in FiveM before promoting
   a build beyond beta. Previous in-game results below describe older builds.

## Historical handoff from 11 November 2026

GarageKit: one Windows app (Rust, egui 0.37) for everything about the cars on a FiveM server:
health checks, model/texture stats, mods, conflicts, engine sounds, packs, and the YFT Livery
Maker built in. The original YFT Livery Maker (C#, WinForms) is the reference for the look and
for the Liveries page's behaviour.

## Crates
- `garagekit-core`: RSC7 `.yft`/`.ytd` reader (matches CodeWalker on 29,039 real files), texture decode,
  encode (BC1-5 via texpresso, BC7 port), in-place `replace_texture`, `dds_file`, system-segment-only read.
- `garagekit-meta`: resource discovery, fxmanifest, lenient XML, typed metas, `Workspace` joins,
  `checks` (plain-English health), `conflicts` (server-wide kit/siren/light/name/stream clashes),
  `sounds` (effective engine sound incl. name-linking to `.awc`), `fixes::set_audio_name`, `pack`,
  `cache` (persistent scan cache in `%LOCALAPPDATA%\GarageKit\cache`).
- `garagekit-livery`: livery engine (list_cars, Job, check, make; transactional IntoResource).
- `garagekit`: the GUI (`main.rs`, `theme.rs`, `pack_page.rs`, `livery_page.rs`, `gui_tests.rs` egui_kittest).

## Build / test
- Toolchain: stable Rust; builds with MSVC or x86_64-pc-windows-gnu (MinGW on PATH).
  Real-data tests read `GARAGEKIT_TEST_SERVER` (a resources folder, read-only), `GARAGEKIT_TEST_LIVERY_CAR` and `GARAGEKIT_CODEWALKER_ORACLE`.
- `cargo test --workspace` (debug). Real-data guards (the server folder is only ever read):
  `cargo run --release -p garagekit-meta --example cars -- "$GARAGEKIT_TEST_SERVER"` (and `res_issues`, `conflicts`, `sounds`),
  `cargo run --release -p garagekit-core --example oracle_diff -- <oracle.jsonl>` must stay 0 mismatches.
- CodeWalker oracle: a small CodeWalker-based C# tool (`oracle.exe <root> <out.jsonl>`) that writes the same stats JSONL; `GARAGEKIT_CODEWALKER_ORACLE` points at it.
- Mass tests: `garagekit-livery/examples/livery_mass.rs`, `garagekit-meta/examples/pack_mass.rs` (report of last run: `%TEMP%/gk_mass/report.txt`).
- The app remembers its folder and theme in `%APPDATA%\GarageKit\data\app.ron`.

## Verified so far
- Reader: 0 mismatches vs CodeWalker on 29,039 files. Fuzz: 120k mutated metas/manifests/labels, no panics/hangs.
- Livery: 3,171 of 3,219 unlocked livery files patched, all open in CodeWalker with identical structure;
  328 full jobs (both modes, dds on/off); 48 safe refusals (16 no texture, 32 odd layouts 2056/4000/6000 px).
- Odd legacy mip layouts (2056/4000/6000 px and a few small parts): written at `formats::writable_size`
  (largest exact chain inside the old pixel data; only width/height/stride/mip count change in the
  Texture struct). `livery_odd_sizes` example: 38 of 38 such textures on the real server rewritten and
  re-exported by CodeWalker (`oracle.exe --dds`) byte-identical; `livery_e2e` passes on 4000 and 6000 px cars.
- Packs (`pack::plan(ws, resources, name, split)` -> `PackSet`): Gabz-style layout, one `[car]` folder per
  input (`data/[car]/` metas kept verbatim + label Lua, `stream/[car]/{model,liveries,modparts}`), wildcard
  manifest, split into N contiguous packs by name and size (`name_a_to_m`, or `name_1..N` when ranges
  repeat), all sounds in `name_audio`. `apply` writes all packs or none. `pack_mass`: 200 random sets
  (every third split 2-3 ways), 0 failures, no new car issues.
- Oversized liveries: `checks::oversized_liveries` (header peek, > 16 MiB) gives a car health warning;
  `fixes::optimize_liveries` runs `formats::shrink::shrink_textures` (graphics segment rebuilt with
  CodeWalker's AssignPositions2 page layout; only texture pixels may live there, else refused; exact
  layouts keep their own lower mips byte for byte, odd ones are resampled + re-encoded), backups in
  `.garagekit-livery/<run>/backups/`. `shrink_check`: all 254 oversized liveries on the real server
  (241 x 32 MiB, 13 x 64 MiB) -> 8 MiB, CodeWalker DDS export identical. On a test server, the 22
  "uses 32/64 MiB of physical memory" warnings for gk_test_1 are gone after optimizing.
- Add-on audio limit: FiveM gives each AUDIO_GAMEDATA/SOUNDDATA/SYNTHDATA file one 8-bit slot per kind
  (256 incl. the base game; sounds break from ~175-190 add-on files, citizenfx/fivem#2515, PR #4264).
  `conflicts` reports the count (AudioLimit). Packs merge audio .rel files per kind (`formats::rel`):
  `rel::group` puts files that define an object differently into later files in load order, a file's own
  duplicate entries are kept as they are, and `.nametable` sidecars are joined. Escrowed resources (any
  `.fxap`, even audio-only ones like Gabz's, whose files escrow can't encrypt) are left as they are, by the
  user's choice; the AudioLimit finding names the biggest slot users ("gb_vehicles_audio 71").
  `rel_roundtrip`: 974 real .rel files byte-identical; `rel_merge_check` (both servers): every file merged
  per kind, CodeWalker (`oracle.exe --relitems`) reads every item identically. Gabz audio: 71+71 -> 2+2.
- GUI: 27 headless kittest tests; 10 GUI bugs fixed.

## Done on 2026-11-11 (second session)
- Perf Phase B: livery list from system-only reads + rayon + `liveries.bin` cache (291 cars: ~20 s -> 177 ms cold, 13 ms warm;
  `livery_cache_check` example: 3,417 liveries, 0 mismatches vs full reads); GUI loads/saves both caches (real folder warm: 275 ms);
  checks run in parallel; conflict scan once on the loader; resource table via `show_rows`; livery `cars` in an `Arc`.
- GUI: "⚔ Conflicts" page (`conflicts_page.rs`), page switcher moved to the header, Engine sound row from `SoundIndex`
  (filled ~2 s after load; name-linked .awc shown as fine) with "Use <sound>" fix only when suggested (asks, backs up, reloads),
  crash-safe workers (load/pack/livery scan/check/make), pack Build disabled while the plan has errors, min window 800x600,
  compact folder card, Textures tab shows real mip-chain memory. GUI tests use their own cache folder.

## Historical validation limits

Past in-game checks covered livery creation, merged and split packs, an engine sound fix
and optimized liveries. Playback of merged engine sounds still needs verification by ear.
Legacy mip tails below 4×4 retain their original bytes. The kit ID range check above 65535
still needs confirmation in game.
