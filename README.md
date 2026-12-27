# GarageKit

Everything about the cars on your FiveM server, in one Windows app.

**Made with AI** · GarageKit is an independent project. See [credits and third-party notices](THIRD-PARTY-NOTICES.md).

**Windows beta · 0.1.6-beta.1** · Test on an offline copy of your resources and keep a separate
backup. Start with the [beta checklist and recovery guide](BETA-TESTING.md).

Point GarageKit at your server's resources folder (or a car pack, or a single car) and it finds every
car and tells you, in plain English, what's wrong, why, and what that means in game.

## What it does

- **Health check for every car.** Missing models, textures or handling; metas the fxmanifest never
  loads (or doesn't package in `files {}`); mod kits and parts that don't exist; duplicate spawn
  names; escrow-locked files.
- **Server-wide conflicts.** Mod kit IDs, siren and light setting IDs, kit names, handling names,
  stream files and mod parts that clash between resources, with every place each one comes from.
- **Engine sounds.** Which sound each car really uses, including sound packs that link by name, and
  sound names that don't exist on your server. It also counts your add-on audio files and warns
  when a high file count may cause silent or incorrect engine sounds.
- **Models and textures.** Detail levels, vertices and triangles, breakable parts (fragment count),
  bones, glass, lights, and every texture with a thumbnail, size, format, mipmaps and memory use.
  Oversized assets are flagged.
- **Pack manager.** Combine cars, split packs by name and group engine sounds in a separate
  `mypack_audio` resource. GarageKit merges compatible audio data. It offers ID and name changes
  in the packed copy when it can identify the matching references. Leave out a resource if its
  metadata conflicts cannot be resolved. Check warnings before choosing which streams to keep.
  The pack check also flags unsupported kit, light and siren IDs. GarageKit verifies the staged
  files before publishing the set and leaves the originals alone.
- **Ignore escrowed resources.** This checkbox starts on in **Packs**. It skips the whole resource
  if GarageKit finds a `.fxap` key or a protected file, including in sound packs. Turning it off
  shows locked resources for review. Selecting one blocks the build until you leave it out.
  Keep its original `ensure` line in `server.cfg`.
- **Optional AI connection.** Open a folder and click **MCP…** in the status bar to copy the
  configuration for a local AI client. Scans and previews are read-only by default. You choose
  whether to allow new packs or individually confirmed repairs. [Set up GarageKit MCP](MCP.md).
- **Livery maker.** Pick a car, drop in your artwork (PNG, PSD, TGA, JPG, BMP, TIFF or DDS) and get
  livery `.yft` files, the `carcols.meta` entries and the mod shop names, in a new folder or straight
  into the resource. Review the affected resources and paths first. Shared kits and ambiguous
  replacements require manual review. Optional DDS export starts off in Advanced mode.
- **Oversized liveries, fixed.** A 4096 px livery needs 32 MiB of memory and a 6000 px one 64 MiB,
  so FiveM warns "Oversized assets can and WILL lead to streaming issues". GarageKit flags them on
  each car, and **Optimize liveries** shrinks them to fit under 16 MiB (most become 2048 px, using
  the livery's own smaller version, so nothing is re-compressed). Originals are backed up first.
- **Fixes you approve one by one.** Fix buttons on a car and on the Conflicts page open a list of
  every change GarageKit would make, with the exact lines it would write. Untick what you don't
  want, then Apply. It shrinks oversized liveries, sets an engine sound, adds missing metas to the
  fxmanifest (or creates one), gives clashing mod kits, sirens and lights free IDs, renames shared
  handling and kit names (the resource's cars follow), and can hide a duplicate from desktop scans.
  Hiding is always opt-in. A byte comparison distinguishes identical copies from suggestions.
- **Beginner friendly, with an Advanced mode** for raw meta XML, handling values, file versions and
  memory segments. Dark and light themes.

## Before you write files

Close other editors and stop any process that writes to the test copy. Review the selected files
before applying changes. GarageKit checks the inputs, stages the group and backs up originals before
replacing them. If a write fails, it attempts to undo its own changes and reports anything that
needs manual recovery. Keep the app open until the result appears.

For repairs, find `.garagekit-recovery\<run>\RESTORE.txt` under the folder you opened. For
**Into resource** liveries, look under `.garagekit-livery\<run>` in the vehicle resource. The guide
lists original files, backups, new files to remove and checksums. Keep your own independent backup.

Write packs and new-folder liveries to a separate, empty location. When a manifest exists,
GarageKit skips inactive metadata and only carries over registered client label scripts. Review
these scripts in full. Other custom logic may need separate installation. Rescan the output before
using it. If only some split folders were published, set those aside and rebuild the whole set in a
new location. See the [testing guide](BETA-TESTING.md) for the full procedure.

## Getting it

If you have [Releases access](https://github.com/JustBlueDolphin/GarageKit/releases), download the
Windows ZIP for your version. Extract it into a new folder and run `GarageKit.exe`. Keep the bundled
`garagekit-mcp.exe` beside it if you want AI access. The desktop app works on its own on Windows 10 and 11.

The beta executables are unsigned. Check the ZIP's SHA-256 against a trusted copy of the checksum
before running either program.

You can also build from source.

1. Install Rust from https://rustup.rs (on Windows, the default MSVC setup is fine).
2. `git clone https://github.com/JustBlueDolphin/GarageKit` and `cd GarageKit`
3. `cargo build --locked --release -p garagekit -p garagekit-mcp`
4. Run `target\release\garagekit.exe`.

To build a portable ZIP with both programs, the setup guide and notices, run
`.\scripts\package-windows.ps1` in PowerShell from the repository root. It writes a versioned folder
and ZIP with a SHA-256 checksum under `dist`. Use `-Destination` to choose a different output directory.

## Using it

1. Click **Open folder…** and pick your `resources` folder, a car pack or one car.
2. The overview lists **Next steps**, most urgent first. The one orange button is always the next
   thing to do (for example **Show the 12 cars** with errors).
3. Pick a car on the left. Its health check is at the top, with **Fix N problems…** where GarageKit
   can help. Tick the changes you want. The tabs show the model, textures, mod parts and files. The **errors**, **warnings** and
   **locked** chips above the list filter it.
4. **Packs** and **Liveries** walk you through numbered
   steps. **Conflicts** lists everything that clashes between resources across the whole server, and
   **Fix N clashes…** fixes the ones GarageKit can.
5. **Advanced** (top right) turns the accent violet and adds raw files, IDs, paths and the meta XML.

GarageKit keeps a small cache in `%LOCALAPPDATA%\GarageKit\cache` so a folder opens faster the next
time. You can delete the cache with GarageKit closed.

## Status

The beta is intended for testing on copies. This build still needs in-game checks for vehicle
handling, tuning parts, sirens, lights, liveries and merged engine audio. Report problems with the
version, the steps you took and the exact message after removing private paths and identifiers.

Earlier builds were checked against a 325-resource server. The `.yft`/`.ytd` reader matched
CodeWalker on 29,039 files. Prior FiveM tests on game build 3889 covered livery display, pack
loading, handling, tuning parts and an engine sound change.

Liveries are made at the size and format of the car's own livery. A few templates have unusual
texture sizes (2056, 4000 or 6000 px) whose mipmaps don't line up; for those the livery is made a
little smaller (2048, 3840 or 5632 px) so it fits exactly in the template's place, and GarageKit
tells you when it does.

## For developers

The Cargo workspace contains five crates.

| Crate | What it is |
|---|---|
| `garagekit-core` | Native `.yft`/`.ytd` (RSC7) reader, texture decode/encode, in-place texture writer |
| `garagekit-meta` | Resource scanner, fxmanifest and meta parsers, health checks, conflicts, engine sounds, pack manager, cache |
| `garagekit-livery` | The livery engine |
| `garagekit` | The app (egui) |
| `garagekit-mcp` | Local MCP server for scans, previews and optional writes over standard input and output |

`cargo test --locked --workspace` runs the default suite. Some tests and examples use extra
fixtures. The developer notes in the source repository cover how to run those separately.

- `GARAGEKIT_TEST_SERVER` points to a FiveM resources folder for read-only checks.
- `GARAGEKIT_TEST_LIVERY_CAR` points to one unlocked car resource with YFT liveries.
- `GARAGEKIT_CODEWALKER_ORACLE` points to a CodeWalker-based checker used by the mass tests.

## License and credits

MIT, see [LICENSE](LICENSE). The game file layouts come from [CodeWalker](https://github.com/dexyfex/CodeWalker)
by dexyfex. See [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md). Not affiliated with Rockstar Games
or Cfx.re.
