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

## Model Context Protocol Rust SDK

The optional GarageKit MCP executable uses the [official Rust SDK](https://github.com/modelcontextprotocol/rust-sdk)
(`rmcp` and its macros). Its [original license and notices](MCP-SDK-LICENSE.txt) are included with GarageKit.

## Rust crates

GarageKit is built with crates from crates.io (among them eframe/egui, image, psd, texpresso,
bcdec_rs, flate2, roxmltree, rayon, rfd, walkdir, regex, serde, serde_json, sha2, tempfile, tokio and uuid).
Each keeps its own licence. See the package's crates.io page and the version in `Cargo.lock`.

## Not affiliated

GarageKit is a fan-made tool. It is not affiliated with or endorsed by Rockstar Games, Take-Two
Interactive or Cfx.re. Grand Theft Auto and FiveM are trademarks of their owners.
