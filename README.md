# GarageKit

Everything about the cars on your FiveM server, in one Windows app.

Point GarageKit at your server's resources folder (or a car pack, or a single car) and it finds every
car and tells you, in plain English, what's wrong, why, and what that means in game.

## What it does

- **Health check for every car.** Missing models, textures or handling; metas the fxmanifest never
  loads (or doesn't package in `files {}`); mod kits and parts that don't exist; duplicate spawn
  names; escrow-locked files.
- **Server-wide conflicts.** Mod kit IDs, siren and light setting IDs, kit names, handling names,
  stream files and mod parts that clash between resources, with every place each one comes from.
- **Engine sounds.** Which sound each car really uses, including sound packs that link by name, and
  sound names that don't exist on your server. It also counts your add-on audio files: FiveM only
  loads about 175 of each kind, and past that engine sounds go silent or play the wrong sound.
- **Models and textures.** Detail levels, vertices and triangles, breakable parts (fragment count),
  bones, glass, lights, and every texture with a thumbnail, size, format, mipmaps and memory use.
  Oversized assets are flagged.
- **Pack manager.** Pack your car and sound resources into a few tidy ones, laid out like the big
  vehicle packs: one `[car]` folder per car (`data/[car]/` for its metas, `stream/[car]/model`,
  `liveries` and `modparts`), split into as many packs as you like (`mypack_a_to_m`,
  `mypack_n_to_z`), and every engine sound in one `mypack_audio`. The sounds' audio data is merged,
  so 50 engine sounds take 1 of FiveM's audio slots instead of 50. Conflicts are checked before
  anything is written, and fixed in the pack with one click: a clashing mod kit, siren, light or
  handling gets a free ID or name in the packed copy (its cars follow it), or you leave a resource
  out or keep the first copy. Your original files are never changed.
- **Livery maker.** Pick a car, drop in your artwork (PNG, PSD, TGA, JPG, BMP, TIFF or DDS) and get
  livery `.yft` files, the `carcols.meta` entries and the mod shop names, in a new folder or straight
  into the resource.
- **Oversized liveries, fixed.** A 4096 px livery needs 32 MiB of memory and a 6000 px one 64 MiB,
  so FiveM warns "Oversized assets can and WILL lead to streaming issues". GarageKit flags them on
  each car, and **Optimize liveries** shrinks them to fit under 16 MiB (most become 2048 px, using
  the livery's own smaller version, so nothing is re-compressed). Originals are backed up first.
- **Fixes you approve one by one.** Fix buttons on a car and on the Conflicts page open a list of
  every change GarageKit would make, with the exact lines it would write. Untick what you don't
  want, then Apply. It shrinks oversized liveries, sets an engine sound, adds missing metas to the
  fxmanifest (or creates one), gives clashing mod kits, sirens and lights free IDs, renames shared
  handling and kit names (the resource's cars follow), and can stop counting a resource that is
  only a copy of another (that one changes no files).
- **Beginner friendly, with an Advanced mode** for raw meta XML, handling values, file versions and
  memory segments. Dark and light themes.

## Your files are safe

GarageKit only reads your files unless you press a button that writes. Writing into a resource
backs up every file it changes first and rolls back if anything fails. Packs and "new folder"
liveries are written to a new folder, never over your resources.

## Getting it

**[Download it from Releases](https://github.com/JustBlueDolphin/GarageKit/releases)**: get
`GarageKit-vX.Y.Z-windows.zip`, unzip it anywhere and run `GarageKit.exe`. There's nothing to install;
it runs on Windows 10 and 11.

The program isn't code-signed, so Windows may say "Windows protected your PC" the first time. Click
**More info**, then **Run anyway**.

Or build it from source:

1. Install Rust from https://rustup.rs (on Windows, the default MSVC setup is fine).
2. `git clone https://github.com/JustBlueDolphin/GarageKit` and `cd GarageKit`
3. `cargo build --release -p garagekit`
4. Run `target\release\garagekit.exe`.

## Using it

1. Click **Open folder…** and pick your `resources` folder, a car pack or one car.
2. The overview lists **Next steps**, most urgent first. The one orange button is always the next
   thing to do (for example **Show the 12 cars** with errors).
3. Pick a car on the left. Its health check is at the top, with **Fix N problems…** where GarageKit
   can fix them: you see each change and tick the ones you want. The tabs show the model, textures, mod parts and files. The **errors**, **warnings** and
   **locked** chips above the list filter it.
4. **Packs** merges resources and **Liveries** is the livery maker; both walk you through numbered
   steps. **Conflicts** lists everything that clashes between resources across the whole server, and
   **Fix N clashes…** fixes the ones GarageKit can.
5. **Advanced** (top right) turns the accent violet and adds raw files, IDs, paths and the meta XML.

GarageKit keeps a small cache in `%LOCALAPPDATA%\GarageKit\cache` so a folder opens faster the next
time; delete it any time.

## Status

Early and in active development. It's tested against a real 325-resource server: the `.yft`/`.ytd`
reader matches CodeWalker on 29,039 files, and the livery maker and pack manager are verified by
re-scanning their output and opening it in CodeWalker. In game (FiveM, game build 3889), liveries
it made show up in the mod list and on the car, and a pack it merged loads every car with its
handling, tuning parts and liveries, and an engine sound fix changes how the car sounds. Please open an issue if something looks wrong, with the message
GarageKit showed you.

Liveries are made at the size and format of the car's own livery. A few templates have unusual
texture sizes (2056, 4000 or 6000 px) whose mipmaps don't line up; for those the livery is made a
little smaller (2048, 3840 or 5632 px) so it fits exactly in the template's place, and GarageKit
tells you when it does.

## For developers

A Cargo workspace:

| Crate | What it is |
|---|---|
| `garagekit-core` | Native `.yft`/`.ytd` (RSC7) reader, texture decode/encode, in-place texture writer |
| `garagekit-meta` | Resource scanner, fxmanifest and meta parsers, health checks, conflicts, engine sounds, pack manager, cache |
| `garagekit-livery` | The livery engine |
| `garagekit` | The app (egui) |

`cargo test --workspace` runs everything that doesn't need game files. Tests and examples that use
real data are skipped unless you point them at it:

- `GARAGEKIT_TEST_SERVER`: a FiveM resources folder (only ever read)
- `GARAGEKIT_TEST_LIVERY_CAR`: one car resource that has YFT liveries
- `GARAGEKIT_CODEWALKER_ORACLE`: a CodeWalker-based checker used by the mass tests

Developer notes are in [docs/dev](docs/dev).

## License and credits

MIT, see [LICENSE](LICENSE). The game file layouts come from [CodeWalker](https://github.com/dexyfex/CodeWalker)
by dexyfex; see [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md). Not affiliated with Rockstar Games
or Cfx.re.

Made with AI.
