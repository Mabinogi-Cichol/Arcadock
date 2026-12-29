mod classification;
mod discovery;
mod index;
pub(crate) mod meta_io;
mod model;
mod paths;
pub mod platform;
mod rom;
mod scanner;
mod storage;

pub(crate) use self::classification::archive_name;
pub(crate) use self::paths::hash_name;
pub(crate) use self::scanner::{scan_single_library_with_options, ReusableMeasurement};
pub use self::{
    index::Catalog,
    meta_io::{read_game_meta, read_library_cover},
    model::*,
    paths::{compute_item_id, normalize_path},
    platform::{
        find_platform, infer_platform_from_dir, infer_platform_from_ext, platforms,
        valid_platform_id,
    },
    scanner::{inspect_scan, preview_library_scan, scan_single_library_with_progress},
    storage::from_storage,
};
#[cfg(test)]
pub(crate) use self::{
    scanner::scan_single_library,
    tests::{empty_from_config, scan},
};
pub(crate) use crate::util::format_utc;

#[cfg(test)]
mod tests;
