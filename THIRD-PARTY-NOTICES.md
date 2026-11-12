# Third-party notices

GarageKit's own code is under the MIT licence in [LICENSE](LICENSE). The work below keeps its own terms.

## CodeWalker (https://github.com/dexyfex/CodeWalker)

GarageKit does not include CodeWalker's code or binaries. Its native `.yft`/`.ytd` reader and
texture writer were written in Rust from the resource layouts documented by CodeWalker's source
(`CodeWalker.Core/GameFiles/Resources`), and its results were checked against CodeWalker.

    Copyright(c) 2017-2019 dexyfex

CodeWalker does not publish a licence for dexyfex's own code. It is credited here as the source of
the format knowledge; if you are dexyfex and want this handled differently, please open an issue.

## YFT Livery Maker

The livery engine (`crates/garagekit-livery`) is a Rust port of YFT Livery Maker by the same
author, under the same MIT licence.

## Material Symbols

The app's icons are Google's Material Symbols font, included in the program through the
`egui_material_icons` crate (MIT). The font is under the Apache License 2.0
(https://www.apache.org/licenses/LICENSE-2.0).

    Copyright 2022 Google LLC

## Rust crates

GarageKit is built with crates from crates.io (among them eframe/egui, image, psd, texpresso,
bcdec_rs, flate2, roxmltree, rayon, rfd, walkdir, regex, serde). Each is used under its own
licence (MIT, Apache-2.0, or both, as listed in its crates.io page and `Cargo.lock`).

## Not affiliated

GarageKit is a fan-made tool. It is not affiliated with or endorsed by Rockstar Games, Take-Two
Interactive or Cfx.re. Grand Theft Auto and FiveM are trademarks of their owners.
