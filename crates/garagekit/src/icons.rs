//! The app's icons, by what they mean. They come from Google's Material Symbols (Rounded,
//! outlined; Apache-2.0) through `egui_material_icons`. Each one is a single character in a
//! private-use code point, so it goes straight into any label: `format!("{OPEN_FOLDER} Open folder…")`.
//! `theme::install` adds the font to every family the UI uses.

use egui_material_icons::icons::*;

macro_rules! icons {
    ($($name:ident = $icon:ident),* $(,)?) => {
        $(pub const $name: &str = $icon.codepoint;)*
        /// Every icon the app uses (the glyph test renders them all).
        #[cfg_attr(not(test), allow(dead_code))]
        pub const ALL: &[&str] = &[$($name),*];
    };
}

icons! {
    // Folders and files
    OPEN_FOLDER = ICON_FOLDER_OPEN,
    FOLDER = ICON_FOLDER,
    RELOAD = ICON_REFRESH,
    REVEAL = ICON_OPEN_IN_NEW,
    COPY = ICON_CONTENT_COPY,
    FILE = ICON_DESCRIPTION,
    // Status
    ERROR = ICON_ERROR,
    WARNING = ICON_WARNING,
    INFO = ICON_INFO,
    OK = ICON_CHECK_CIRCLE,
    LOCKED = ICON_LOCK,
    // Pages
    NAV_CARS = ICON_DIRECTIONS_CAR,
    NAV_PACKS = ICON_PACKAGE_2,
    NAV_LIVERIES = ICON_PALETTE,
    NAV_CONFLICTS = ICON_SWORDS,
    // Header
    DARK = ICON_DARK_MODE,
    LIGHT = ICON_LIGHT_MODE,
    ADVANCED = ICON_TERMINAL,
    SIMPLE = ICON_TUNE,
    // Actions
    SEARCH = ICON_SEARCH,
    CHECK = ICON_FACT_CHECK,
    FIX = ICON_AUTO_FIX_HIGH,
    SHRINK = ICON_COMPRESS,
    RUN = ICON_PLAY_ARROW,
    ADD_IMAGE = ICON_ADD_PHOTO_ALTERNATE,
    REMOVE = ICON_CLOSE,
    REPLACE = ICON_SWAP_HORIZ,
    CLEAR = ICON_CLEAR_ALL,
    SELECT_ALL = ICON_SELECT_ALL,
    BACK = ICON_ARROW_BACK,
    NEXT = ICON_CHEVRON_RIGHT,
    ADD = ICON_ADD,
    MINUS = ICON_REMOVE,
    UNDO = ICON_UNDO,
    // Things
    SOUND = ICON_VOLUME_UP,
    MODEL = ICON_VIEW_IN_AR,
    TEXTURE = ICON_TEXTURE,
    MODS = ICON_BUILD,
    SUMMARY = ICON_LIST_ALT,
    CODE = ICON_DATA_OBJECT,
    SPLIT = ICON_CALL_SPLIT,
    HEALTH = ICON_HEALTH_AND_SAFETY,
}

/// `"{icon} {text}"`, the usual icon-then-words label.
pub fn label(icon: &str, text: &str) -> String {
    format!("{icon} {text}")
}

#[cfg_attr(not(test), allow(dead_code))]
/// Whether a character is one of these icons (Material Symbols live in the private-use area).
pub fn is_icon(c: char) -> bool {
    ('\u{E000}'..='\u{F8FF}').contains(&c)
}
