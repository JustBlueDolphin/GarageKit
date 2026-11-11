# GarageKit status and next steps (handoff, 2026-11-11)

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
- Packs: 200 random sets; 122 built + rescanned clean, 78 correctly refused (real conflicts).
- GUI: 27 headless kittest tests; 10 GUI bugs fixed.

## Done on 2026-11-11 (second session)
- Perf Phase B: livery list from system-only reads + rayon + `liveries.bin` cache (291 cars: ~20 s -> 177 ms cold, 13 ms warm;
  `livery_cache_check` example: 3,417 liveries, 0 mismatches vs full reads); GUI loads/saves both caches (real folder warm: 275 ms);
  checks run in parallel; conflict scan once on the loader; resource table via `show_rows`; livery `cars` in an `Arc`.
- GUI: "⚔ Conflicts" page (`conflicts_page.rs`), page switcher moved to the header, Engine sound row from `SoundIndex`
  (filled ~2 s after load; name-linked .awc shown as fine) with "Use <sound>" fix only when suggested (asks, backs up, reloads),
  crash-safe workers (load/pack/livery scan/check/make), pack Build disabled while the plan has errors, min window 800x600,
  compact folder card, Textures tab shows real mip-chain memory. GUI tests use their own cache folder.

## Next steps (in order)
1. Act on the review of `2f8354d..HEAD` (if any findings remain open; see git log).
2. In-game test on the user's FiveM server (ask before launching anything): a made livery, a merged pack, a sound fix.
3. Offer to squash git history before making the repo public (force push; ask first); then a GitHub Release with the exe.
4. Known gaps: legacy sub-4x4 mip tails keep old bytes; kit IDs > 65535 flagged as errors (not verified in game);
   clippy isn't installed for the gnu toolchain; `theme::toggle` has no accessible name.
