# UI and flow plan (2026-11-12)

Merged from three independent plans, one each from Opus, Sonnet and Fable. Each one read the code and the GUI snapshots. The goal is to make GarageKit as easy as possible for server owners who aren't technical, to use a free icon library, and to make the Advanced switch change the look so you can always tell which mode you're in.

## Icons: Material Symbols (`egui_material_icons` 0.9, outlined)
- The crate is MIT and the font is Google's Material Symbols Rounded, Apache-2.0. It's about 1.2 MB, and it's the only icon crate built for egui 0.37. egui-phosphor needs 0.36. egui-lucide is SVG, so it can't sit inside text, segmented labels, hint text or the car-row `LayoutJob`.
- A font glyph takes the text colour. The old emoji didn't: the purple ✖ and the blue ℹ box ignored the level colour.
- `theme::install` adds the font to Proportional, Monospace, the named `material-icons` family, and also the custom `semibold` family. Button labels use semibold, so without it they'd show boxes.
- `icons.rs` gives the icons semantic names (`icons::OPEN_FOLDER` ...), and `icons::ALL` feeds the glyph test. Tests name widgets by their words, and `find`/`has` strip the icon characters.

## Flow
1. **Start.** "Open your server's resources folder", one button, a hint ("usually `server-data\resources`"), dropping a folder onto the window, the last five folders, and three icon lines saying what you get.
2. **Loading.** A spinner, the folder name, "Finding your cars…", and that later opens are cached.
3. **Overview = "what to do next".**
   - The tiles are buttons. Errors and warnings open the Problems filter, Locked opens the Locked filter, and Conflicts opens the Conflicts page.
   - A Next steps card has one row per open item, each with a button:
     - cars that won't work → Show them;
     - clashes between resources → Review;
     - the add-on audio count → Details;
     - Tidy into packs.
   - With nothing open, it says "Everything looks good".
4. **Car.**
   - A "back" link returns to the overview, or to the Conflicts page when the car was opened from there.
   - An action row: Copy spawn name, Show folder, Make liveries (greyed with a reason when the car has no livery slots), Add to a pack.
   - Every Health line that has a fix gets its button on that line. The fix kinds are Optimize liveries, Use <sound> and See conflict. They come from a typed `Issue::fix`, not from text matching.
   - Notes (Info) fold into "N notes".
5. **Conflicts.**
   - Rows open the exact car (this already works).
   - The audio group leads with a meter: "X of about 175 add-on sound files".
   - When there's nothing to show, the page says "No clashes between your resources".
6. **Packs.**
   - The check runs by itself shortly after the ticks, name or split change; stale results are dropped.
   - Build shows the state next to it: Checking…, Ready, or Fix N problems first.
   - The ensure lines get a Copy button.
7. **Liveries.**
   - Steps: 1 Pick the car, 2 Add your images, 3 Make. The Texture (DDS) step is Advanced only.
   - After making liveries, a "Reload now" button.
8. **Empty states.**
   - No cars in the folder: "Pick the folder that holds your car resources" plus Open folder.
   - Search or filter finds nothing: "No cars match" plus Clear.
   - Nothing ticked in Packs: "Tick resources on the left".

## Layout
- **Header.** Logo, wordmark (hidden under 950 px), tabs (Overview · Conflicts with a count bubble · Packs · Liveries), the Advanced switch, and one light/dark icon button.
- **Status bar** (new, bottom, every page). It holds:
  - the folder name (full path in Advanced), Reload and Open folder…;
  - chips for background work: Checking engine sounds…, Finding liveries…, Optimizing liveries…, Writing pack…;
  - the mode label.
- **Car list only on Overview and car pages.** Packs, Liveries and Conflicts get the full width, so at 800 px Packs drops from three columns to two.
- **One `Page` enum** (Overview, Car, Conflicts, Packs, Liveries) replaces the three page booleans. It also fixes the wrong car staying highlighted on Liveries.

## Advanced mode looks different
- **Colour.** The accent turns violet (dark `#8B7CF6`, light `#6D4AE0`) everywhere: tabs, the switch, step circles, primary buttons, the selected row and the selection tint. Simple mode stays orange.
- **Header.** A 3 px violet strip under the header, a tinted header fill, and an "ADVANCED" badge next to the wordmark. The window title gains "(Advanced)". The status bar shows "Advanced: raw files, IDs and paths" with a violet edge.
- **Density.** Tighter spacing ((8,6) → (6,3)), 24 px controls instead of 28, smaller corner radii (10/7 → 5/4), and car rows 2.0 lines high instead of 2.4.
- **Monospace** for spawn names, paths, file:line, kit/siren/light IDs, handling IDs, audio hashes and texture formats (`theme::mono`).
- **Advanced-only blocks** sit in `theme::adv_card`, with a violet outline and an "ADVANCED" caption, so people learn what's extra. These blocks are:
  - the Meta XML tab;
  - the technical Summary rows (layout, txdName, gameName, flags);
  - the RSC7 and fragment rows;
  - the pack Details card;
  - the livery Texture (DDS) step;
  - raw conflict file:line rows;
  - the Overview Folder column;
  - car-list category paths.
- **Simple mode** shows none of these. It uses plain words: "Locked" (escrow is explained on hover) and "liveries" rather than "YFT liveries".

## Work order
Each step builds and passes the GUI tests.
1. Icon font, `icons.rs`, glyph test, icon-aware test helpers. **(done)**
2. Theme: `use_advanced`, violet palettes, density, `mono`, `adv_card`, `icon_button`.
3. Shell: the `Page` enum, header, status bar, sidebar only where it helps, every emoji in `main.rs` swapped for an icon.
4. Overview Next steps, clickable tiles, empty states, start screen (recent folders, drop).
5. Car page: action row, back link, typed `Issue::fix` (garagekit-meta), folded notes.
6. Pages, run in parallel by separate agents in their own worktrees, each with its own tests:
   - Packs: auto-check, Copy ensure, icons, Advanced.
   - Liveries: steps, Advanced-only texture step, Reload now, icons.
   - Conflicts: `advanced`, audio meter, wording, empty state, icons.
7. Refresh the snapshots in both modes and at 800×600 in both modes, then update the README and STATUS.

## Redesign: "Pitlane, One Signal" (2026-11-12, done)
Chosen from four mockups drawn by different models (A Pitlane Studio, B Quiet Garage, C Pit Lane Slate, D Service Bay), as A's layout and warmth with B's rules:
- Warm graphite / ivory palette (`theme.rs`), coral accent, violet in Advanced with square corners and accent lines on the window's top and bottom edges.
- **One signal:** each screen has exactly one filled accent button, on the next thing to do. Selected tabs, chips, cars and rows are a grey fill, never coloured.
- Header: page tabs with an accent underline, a conflict count box, the Advanced switch and a theme icon button.
- Car list: a garage health bar, then **All / N errors / N warnings / N locked** chips that size to their text (Errors and Warnings are separate filters now).
- Overview: "Your garage, at a glance.", ranked Next steps (the first one gets the filled button; an add-on sound meter row), then Resources.
- Car page: name with a status pill, quiet action row, a Health check whose lines lead with a bold sentence (the first fix is the filled button), underline tabs, "In the garage" / "Ready for your server" summary cards.
- Conflicts (gpt-6.1-terra), Packs and Liveries (gpt-6-astra) follow the same rules; step 6's Conflicts part is done.

