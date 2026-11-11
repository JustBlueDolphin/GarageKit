//! GarageKit core: binary formats for GTA V / FiveM vehicle resources.

pub mod formats;

pub use formats::{AssetKind, AssetStats, read_stats, stats_from_bytes};
