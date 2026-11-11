# garagekit-livery

The YFT Livery Maker engine port for GarageKit, using Rust edition 2024.

## GUI API

- `list_cars(&Workspace) -> Vec<Car>` returns one selection per car/mod kit with `VMT_LIVERY_MOD` parts. Each `Car` carries its Workspace car index and kit reference; each `Livery` exposes model name, label, resolved shop name, file reference, escrow status, embedded `TextureInfo` candidates and a readable loading issue. Candidates are ordered by name/area heuristics; the first is a suggestion. Shader-slot scoring is not available in the current core metadata.
- `Job<'a>` borrows the Workspace and owns the selected `Car`. Choose `template_livery` by index and `template_texture` by embedded texture name. Each `Item` has an artwork path, `SaveAs::New { model_name }` or `SaveAs::Replace { existing_livery }`, shop name and optional label. An empty new model name uses the next free number; empty shop names keep the replacement's name or use the artwork filename; `None` labels follow the car's naming convention. Replacement indices refer to `Car::liveries`.
- `check(&Job) -> Check` reads files but never writes. Inspect `is_ok()`, job `issues`, and the parallel `items` statuses. Batch conflicts are job issues. Status model names are suggestions, not reservations.
- `make(&Job, &mut dyn FnMut(f32, &str)) -> Result<Report>` rechecks, builds outputs, writes backups first for installation, and reports written files, backup paths, notes, and instructions/change-log paths. Progress ranges from 0 to 1. Run it off the GUI thread.
- `naming::Naming::for_car` supplies model/label defaults; `imaging` exposes loading, resizing and transparent fill separately.

## Behavior and scope

Loads PNG, JPEG, BMP, TGA, TIFF, DDS (DXT1/3/5, BC7/DX10 and masked RGB/RGBA), and flattened PSD artwork into RGBA8. The resize ports the C# separable Catmull-Rom filter with widened downsampling support, clamped taps and premultiplied alpha. The push-pull transparent fill preserves all alpha and visible pixels.

Each new YFT copies the selected template; each replacement copies its own original YFT. The embedded texture keeps its own dimensions, format and mip count. Core performs encoding, resource rewriting and optional in-place internal renames. If renaming fails, the engine retries with the original internal names and records this in WHAT_CHANGED.txt. Other output texture sizes/formats are outside this version's scope.

Metadata patches use garagekit-meta's kit byte spans and copy visibleMods items, changing only modelName and modShopLabel. Existing names scripts are updated in place; additions stay next to their existing registrations. If no readable names script is available, plain labels avoid adding an unregistered script. The library does not create new mod kits.

`NewFolder` requires a nonexistent output path and exports complete copies of the involved resource inventories, preserving their layout. Split resources get resource-name subfolders. The report also contains HOW_TO_INSTALL.txt, WHAT_CHANGED.txt, and optional DDS exports. `IntoResource` changes only planned YFT/metadata/names files. Its reports, DDS files and backups go under `.garagekit-livery/<run>/` in the car resource. Backup names append `.bak` so Workspace will not mistake them for active metadata. Remove `.bak` when restoring. Every existing changed file is backed up before the first change is written. Unexpected existing output files and symbolic-link output paths are refused. A filesystem failure can leave a partial installation; the completed backups support recovery. Simultaneous external modifications during writing are not supported.

Ported from the original YFT Livery Maker engine's naming, imaging, patching and orchestration behavior. GarageKit's existing meta and core readers supply resource discovery, labels and binary formats. Original project and third-party credits remain with their respective projects. No WinForms, CLI, MCP server or AI-app integration is included.

## Verification

`cargo test -p garagekit-livery`

`cargo run -p garagekit-livery --example livery_e2e -- "<car resource with YFT liveries>"`

The example takes the car resource as its argument (or `GARAGEKIT_TEST_LIVERY_CAR`), reads the source only, and copies it into a tempfile. It generates PNG artwork, adds one new livery and replaces one, runs both output modes and re-scans each result. It checks streamed files, mod entries, resolved labels, decoded artwork, backups and no new vehicle health issues. Tempfiles are deleted on completion. A local real resource is required only for this example; unit tests are portable.
