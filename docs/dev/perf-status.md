# Performance work: status (paused 2026-11-11)

Goal: make GarageKit load as fast as possible. The measured baseline and the plan are in the
research report. Data used: a real server folder (read-only): 325 resources, 34,578 files,
652 cars, 2,942 unique livery .yft.

## Done (Phase A), each commit tested and guarded

Guard after every step: a full scanner dump (every file with its escrow flag, every meta
entry with line, span, repairs and errors, every label, car and issue) and the `cars` /
`res_issues` examples. All were byte-identical to the baseline, cached and uncached.
`cargo test -p garagekit-meta -p garagekit-core` passed (debug).

| Step | Commit | Result |
|---|---|---|
| #1 core: `Resource::system_only_from_file` | 854869b | Livery texture lists: 19,189 ms (serial full Load, what `list_cars` does today) → 207 ms serial / 34 ms parallel; identical for 2,942/2,942 files |
| #2 scan cache (`garagekit-meta/src/cache.rs`, `ResFile.mtime/created`, `load_all_cached`, `Workspace::load_cached`) | 972f3e4 | `Workspace::load` 533–555 ms → 342–368 ms with a warm cache; cache file 5.3 MB, loads in 31–33 ms |
| #3 parse each meta once (`xml::decode_text`, `metas::read` falls back to `xml::load` only on failure) | bfd1901 | `metas::read` serial 788–803 → 465–501 ms; meta phase in `load_all` 198 → 136 ms |
| #4 parallel head checks, meta parses and lua label scan (order kept) | fe84568 | `Workspace::load` uncached 452–464 → 360–406 ms; warm cache 244–276 ms |

How the cache behaves:
- File: `<dir>/<fnv64 of lowercase root>.<kind>.bin`. `cache::default_dir()` is `%LOCALAPPDATA%\GarageKit\cache`; the directory is always passed in, and tests use tempdirs.
- An entry is used only while the file's size, modified time and created time all match.
- A file with bad magic or version, a wrong checksum or length, a size over 64 MB, or a different root is treated as an empty cache.
- A cache over 64 MB is not written. Writes go to a temp file and are then renamed.
- Only the 8 most recently saved roots are kept, and only files named like ours are ever deleted.

## Done (Phase B), 2026-11-11

| Step | Commit | Result |
|---|---|---|
| B1 livery `list_cars_cached` (system-only reads, rayon, `liveries.bin`) | 23c9325 | 291 cars / 2,942 livery files: ~20 s -> 177 ms cold, 13 ms warm; `garagekit-livery/examples/livery_cache_check.rs` compares with full reads: 3,417 liveries, 0 mismatches |
| B2 GUI loader on `Workspace::load_cached` + `LiveryCache`, parallel checks, conflicts once | 77a2a06 | real folder in the GUI smoke test: 275 ms warm (was 0.9-1.1 s); Liveries page ready ~25-50 ms after opening (was 26-33 s) |
| B3 `Arc` livery cars, per-resource counts in `Loaded`, resource table via `show_rows` | 77a2a06 | no per-frame clone of the car list |

The engine-sound index (`SoundIndex::build`, ~2 s on the real folder, it fingerprints every audio file) runs after
the folder is shown and fills `Loaded::sounds` (a `OnceLock`). Caching it is a possible next step.

## Scratch tools (outside the repo)
In a local scratch folder of the dev machine (not in the repo; may no longer exist):
- `guard.sh <label>`: builds `guard/` (the full dump) and the examples into `target-repo`, and writes `guard-out/<label>.*`. Diff each against `guard-out/base.*`. Set `GK_CACHE_DIR=<scratch dir>` to exercise the cached path; never point it at the real cache directory.
- `perf-repo/`: the timing harness built against the repo crates. Modes: `real`, `phases`, `livery`, `metacheck`, `cache`, `fast`, `egui`. Its `fast` mode still uses the prototype pipeline, so after B1/B2 switch it to `Workspace::load_cached` + `list_cars_cached`.
