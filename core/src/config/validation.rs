use std::collections::HashSet;
use std::path::Path;

use super::language::{normalize_fallback_language, normalize_language};
use super::{ConfigError, LibraryConfig, LibraryContentType, ScanConfig, ScanMode, ScraperConfig};

pub(super) fn path_is_blank(path: &Path) -> bool {
    path.as_os_str()
        .to_str()
        .is_some_and(|s| s.trim().is_empty())
}

pub(crate) fn valid_config_id(value: &str) -> bool {
    let mut bytes = value.bytes();
    let alphanumeric = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    bytes.next().is_some_and(alphanumeric)
        && bytes.all(|b| alphanumeric(b) || matches!(b, b'_' | b'-'))
}

pub fn generate_library_slug(name: &str, id: &str, reserved: &HashSet<String>) -> String {
    let mut base = String::new();
    let mut separator = false;
    for ch in name.chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() {
            if separator && !base.is_empty() {
                base.push('-');
            }
            base.push(ch);
            separator = false;
        } else {
            separator = true;
        }
    }
    if base.is_empty() {
        return id.to_owned();
    }
    if !crate::api::reserved_library_slug(&base) && (base == id || !reserved.contains(&base)) {
        return base;
    }
    (2..)
        .map(|suffix| format!("{base}-{suffix}"))
        .find(|slug| slug == id || !reserved.contains(slug))
        .expect("finite set of reserved library keys")
}

pub fn assign_library_slugs(libraries: &mut [LibraryConfig]) -> Result<(), ConfigError> {
    let mut reserved: HashSet<_> = libraries.iter().map(|library| library.id.clone()).collect();
    for library in libraries.iter() {
        if let Some(slug) = library.slug.as_deref() {
            if (crate::api::reserved_library_slug(slug) && slug != library.id)
                || !slug.starts_with(char::is_alphanumeric)
                || !slug
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_'))
                || (slug != library.id && !reserved.insert(slug.to_owned()))
            {
                return Err(ConfigError::InvalidLibrarySlug(slug.to_owned()));
            }
        }
    }
    for library in libraries
        .iter_mut()
        .filter(|library| library.slug.is_none())
    {
        let slug = generate_library_slug(&library.name, &library.id, &reserved);
        reserved.insert(slug.clone());
        library.slug = Some(slug);
    }
    Ok(())
}

pub(super) fn validate_libraries(libraries: &mut [LibraryConfig]) -> Result<(), ConfigError> {
    if libraries.is_empty() {
        return Err(ConfigError::MissingLibraries);
    }
    let mut ids = HashSet::new();
    for library in libraries {
        if !valid_config_id(&library.id) {
            return Err(ConfigError::InvalidLibraryId(library.id.clone()));
        }
        if !ids.insert(&library.id) {
            return Err(ConfigError::DuplicateLibraryId(library.id.clone()));
        }
        if library.name.trim().is_empty() {
            return Err(ConfigError::EmptyLibraryName(library.id.clone()));
        }
        if library.paths.is_empty() {
            return Err(ConfigError::EmptyLibraryPaths(library.id.clone()));
        }
        if library.paths.iter().any(|path| path_is_blank(path)) {
            return Err(ConfigError::BlankLibraryPath(library.id.clone()));
        }
        normalize_library_platform(
            &library.id,
            &mut library.content_type,
            &mut library.platform,
        )?;
        validate_scan_config(&library.id, &mut library.scan)?;
        validate_scraper_config(&library.id, &mut library.scraper)?;
    }
    Ok(())
}

pub(crate) fn normalize_library_platform(
    library_id: &str,
    content_type: &mut LibraryContentType,
    platform: &mut Option<String>,
) -> Result<(), ConfigError> {
    *platform = platform
        .take()
        .map(|platform| platform.trim().to_ascii_lowercase())
        .filter(|platform| !platform.is_empty());
    match platform.as_deref() {
        Some("pc") => {
            *content_type = LibraryContentType::Pc;
            *platform = None;
        }
        Some(platform) if crate::catalog::valid_platform_id(platform) => {
            *content_type = LibraryContentType::Rom;
        }
        Some(platform) => {
            return Err(ConfigError::InvalidLibraryPlatform(
                library_id.into(),
                platform.into(),
            ));
        }
        None => {}
    }
    Ok(())
}

pub(crate) fn validate_scraper_config(
    library_id: &str,
    scraper: &mut ScraperConfig,
) -> Result<(), ConfigError> {
    let invalid = |message| {
        ConfigError::InvalidScraperConfig(format!("library {library_id:?} scraper: {message}"))
    };
    if scraper.providers.is_empty() {
        return Err(invalid("providers must not be empty".into()));
    }
    if let Some(id) = scraper.providers.iter().find(|id| !valid_config_id(id)) {
        return Err(invalid(format!("invalid provider ID {id:?}")));
    }
    if let Some(language) = &mut scraper.language {
        let value = language.trim();
        if value.is_empty() {
            return Err(invalid("language must not be blank".into()));
        }
        *language = normalize_language(value).unwrap_or(value).into();
    }
    if let Some(fallback) = &mut scraper.fallback_language {
        *fallback = normalize_fallback_language(fallback.trim())
            .ok_or_else(|| invalid("unsupported fallback_language".into()))?
            .into();
    }
    let mut seen = HashSet::new();
    scraper.providers.retain(|id| seen.insert(id.clone()));
    Ok(())
}

pub fn validate_scan_config(library_id: &str, scan: &mut ScanConfig) -> Result<(), ConfigError> {
    let invalid =
        |message| ConfigError::InvalidScanConfig(format!("library {library_id:?} scan: {message}"));
    if !(1..=10).contains(&scan.max_depth) {
        return Err(invalid("max_depth must be between 1 and 10".into()));
    }
    if scan.mode == ScanMode::FixedDepth
        && !scan.depth.is_some_and(|depth| (1..=10).contains(&depth))
    {
        return Err(invalid(
            "fixed_depth mode requires depth between 1 and 10".into(),
        ));
    }

    for (field, paths) in [
        ("force_game_paths", &mut scan.force_game_paths),
        ("force_category_paths", &mut scan.force_category_paths),
    ] {
        for path in paths.iter_mut() {
            let normalized = path.trim().replace('\\', "/");
            let has_drive_prefix = matches!(
                normalized.as_bytes(),
                [letter, b':', ..] if letter.is_ascii_alphabetic()
            );
            if normalized.is_empty()
                || normalized.starts_with('/')
                || has_drive_prefix
                || normalized.split('/').any(|part| part == "..")
            {
                return Err(invalid(format!(
                    "{field} entry {path:?} must be a nonempty relative path without '..' segments"
                )));
            }
            *path = normalized.trim_end_matches('/').into();
        }
        let mut seen = HashSet::new();
        paths.retain(|path| seen.insert(path.to_lowercase()));
    }

    for entries in [&mut scan.exclude_patterns, &mut scan.component_subdirs] {
        let mut seen = HashSet::new();
        entries.retain_mut(|entry| {
            let trimmed = entry.trim();
            if trimmed.is_empty() || !seen.insert(trimmed.to_lowercase()) {
                return false;
            }
            if trimmed.len() != entry.len() {
                *entry = trimmed.into();
            }
            true
        });
    }
    Ok(())
}
