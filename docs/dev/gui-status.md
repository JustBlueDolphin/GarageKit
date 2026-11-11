# GUI status (crates/garagekit)

Last updated 2026-11-11. The tree builds; `cargo test -p garagekit` gives 27 passed, 1 ignored, on HEAD `fe84568`.

## Done

| Commit | What |
|---|---|
| `fded238` | Headless GUI tests (`src/gui_tests.rs`, egui_kittest 0.37 running the real `App`) and 9 GUI fixes (list below) |
| `f637a7c` | Car-list fix (rows end in "…" and the list stays inside the window) and its test. Another agent's commit ("Add fuzz, chaos, regression and mass livery test harnesses") swept these files in; the content is mine and complete. |

Fixes:
1. Dropping an image onto one of the car's liveries also added it as a new livery (two rows).
2. "Make liveries" could be enabled from the previous check while the new one ran.
3. Clicking a toggle's label didn't count as a change, so ".dds" didn't re-check the job.
4. "＋" and "ⓘ" had no font on Windows (drawn as boxes). They are now "+" and "📄", and a test checks every UI symbol.
5. Livery rows table: file name and size wrapped one letter per line, and the ✖ button sat under the side panel. The table now scrolls sideways.
6. At 800×500: the overview's error and warning tiles fell off screen; the pack check column was outside the window; the livery steps ran under the side panel. Now: tiles in rows, the pack list capped at half the width, and the livery page goes to one column below 640px.
7. Duplicate resources looked identical in the pack list; the folder is now shown when names clash.
8. The car list couldn't reach its last cars when folder paths are long, or in a short window.

Test helpers for state-driven flows: page fields are `pub(crate)`, and `PackPage::build_into(parent, ctx)` runs a build without the folder dialog.

## How to run

```sh
# set GARAGEKIT_TEST_LIVERY_CAR / GARAGEKIT_TEST_SERVER for the real-data parts
cargo test -p garagekit                                               # ~30s; livery flows copy from GARAGEKIT_TEST_LIVERY_CAR (skipped if unset)
cargo test -p garagekit --release -- --ignored real_folder_smoke --nocapture   # a real server folder (GARAGEKIT_TEST_SERVER)
```

The PNG snapshots go to `target/gui-snapshots/`.

## Review fixes done (77a2a06)
- Pack Build is disabled while the plan has errors ("Fix the errors above first"); `pack::apply` refuses them anyway.
- A dropped worker no longer leaves a spinner: folder load shows "Couldn't read this folder (internal error)" with Retry;
  a pack build shows "The build stopped unexpectedly"; livery scan/check/make run inside `catch_unwind` and report the panic.
- Tests: `a_crashed_folder_scan_shows_an_error_with_retry`, `a_crashed_pack_build_stops_the_spinner`,
  `engine_sound_linked_by_name_is_shown_as_fine`; the escrow pack test checks Build is disabled.
- Minimum window is 800x600; the folder card is one row; the page switcher is in the header.

## Remaining
- `theme::toggle` has no accessible name (accesskit node `Unknown`, no label). Add a `widget_info` with the label text.
- The real-folder snapshots after the first time out in wgpu (`PollError`) with many thumbnails loaded. This happens only in the test environment; the app is fine.
- Clippy isn't installed for the gnu toolchain (`rustup component add clippy`).
