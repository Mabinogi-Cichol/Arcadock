use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::config::{ScanConfig, ScanMode};

use super::discovery::*;

pub(super) fn directory_name(path: &Path) -> String {
    path.file_name()
        .expect("directory entry has a name")
        .to_string_lossy()
        .into_owned()
}

pub(super) fn relative_name(category: &[String], name: &str) -> String {
    if category.is_empty() {
        name.to_owned()
    } else {
        format!("{}/{name}", category.join("/"))
    }
}

pub(super) fn anchored(paths: &[String], relative: &str) -> bool {
    paths.iter().any(|path| {
        path.trim()
            .replace('\\', "/")
            .to_lowercase()
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .eq(relative.split('/'))
    })
}

pub(super) fn glob_matches(pattern: &str, value: &str) -> bool {
    let mut pattern = pattern.chars();
    let mut value = value.chars();
    let mut star = None;
    while !value.as_str().is_empty() {
        let next = value.clone().next();
        match pattern.next() {
            Some('*') => star = Some((pattern.clone(), value.clone())),
            Some(ch) if ch == '?' || Some(ch) == next => {
                value.next();
            }
            _ => {
                let Some((restart, skipped)) = &mut star else {
                    return false;
                };
                skipped.next();
                pattern = restart.clone();
                value = skipped.clone();
            }
        }
    }
    pattern.all(|ch| ch == '*')
}

pub(super) fn same_game_name(parent: &str, child: &str) -> bool {
    fn normalize(name: &str) -> String {
        name.chars().filter(|ch| ch.is_alphanumeric()).collect()
    }
    let parent = normalize(parent);
    let child = normalize(child);
    let (shorter, longer) = if parent.len() <= child.len() {
        (&parent, &child)
    } else {
        (&child, &parent)
    };
    let min_prefix_length = if shorter.is_ascii() { 4 } else { 3 };
    !shorter.is_empty()
        && (parent == child
            || (shorter.chars().take(min_prefix_length).count() == min_prefix_length
                && longer.starts_with(shorter.as_str())))
}

pub(super) fn classify_directory(
    scan: &ScanConfig,
    relative: &str,
    depth: usize,
    contents: &DirectoryContents,
) -> DirectoryMatch {
    use DirectoryMatch::{Archive, Category, Game, Ignore};

    if contents.ignored {
        return Ignore;
    }
    match scan.mode {
        ScanMode::Flat => return Game("flat".into()),
        ScanMode::FixedDepth => {
            let fixed = scan.depth.expect("validated fixed_depth");
            return if depth == usize::from(fixed) {
                Game(format!("fixed_depth:{fixed}"))
            } else {
                Category {
                    allow_wrapper: false,
                }
            };
        }
        ScanMode::Auto => {}
    }
    let at_max_depth = depth == usize::from(scan.max_depth);
    let force_category = anchored(&scan.force_category_paths, relative);
    let has_archives = !contents.archives.is_empty();
    let payloads = || contents.files.iter().filter(|file| is_payload(file));
    if !force_category || !has_archives {
        if contents.archives.len() == 1
            && contents.directories.is_empty()
            && payloads().next().is_none()
        {
            return Archive;
        }
        if anchored(&scan.force_game_paths, relative) {
            return Game("force_game_path".into());
        }
        if contents.forced_game {
            return Game("marker_file".into());
        }
    }
    if force_category {
        return if at_max_depth && !has_archives {
            Ignore
        } else {
            Category {
                allow_wrapper: false,
            }
        };
    }

    let names: Vec<_> = contents
        .directories
        .iter()
        .map(|path| directory_name(path).to_lowercase())
        .collect();
    let has_dir = |name: &str| names.iter().any(|dir| dir == name);
    let engine = if let Some(name) = names
        .iter()
        .find(|name| name.len() > 5 && name.ends_with("_data"))
    {
        Some(name.as_str())
    } else if has_dir("engine") && has_dir("binaries") {
        Some("engine")
    } else if has_dir("ps3_game") {
        Some("ps3_game")
    } else if has_dir("www")
        && (names.len() == 1 || payloads().any(|file| extension(file) == "exe"))
    {
        Some("www")
    } else if ["content", "data", "engine", "archive", "assets"]
        .into_iter()
        .any(has_dir)
    {
        ["bin", "binaries", "x64", "x86", "win64", "win32"]
            .into_iter()
            .find(|name| has_dir(name))
    } else {
        None
    };
    if let Some(name) = engine {
        return Game(format!("engine_dir:{name}"));
    }
    if let Some(name) = names
        .iter()
        .find(|name| component_kind(scan, name).is_some())
    {
        return Game(format!("component_dir:{name}"));
    }
    if let Some(ext) = payloads().map(|file| extension(file)).find(|ext| {
        // An archive at a category level may be a tool shared by its children.
        if !names.is_empty() && matches!(*ext, "7z" | "zip") {
            return false;
        }
        matches!(
            *ext,
            "exe"
                | "bat"
                | "cmd"
                | "sh"
                | "appimage"
                | "iso"
                | "mdf"
                | "mds"
                | "cue"
                | "chd"
                | "rvz"
                | "rar"
                | "7z"
                | "zip"
                | "nsp"
                | "xci"
                | "nsz"
                | "cia"
                | "3ds"
                | "nds"
                | "gba"
                | "sfc"
                | "smc"
                | "nes"
                | "pbp"
                | "wbfs"
                | "pak"
                | "pck"
                | "xp3"
                | "arc"
                | "ald"
                | "ain"
                | "rpa"
                | "rgss3a"
        )
    }) {
        return Game(format!("file_ext:{ext}"));
    }
    if has_archives {
        return if payloads().next().is_some() {
            Game("archive_with_payload".into())
        } else {
            Category {
                allow_wrapper: false,
            }
        };
    }
    if names.is_empty() {
        return if payloads().next().is_some() {
            Game("leaf_dir".into())
        } else {
            Ignore
        };
    }
    if at_max_depth {
        return Game("max_depth".into());
    }
    Category {
        allow_wrapper: true,
    }
}

pub(super) fn standard_component_kind(name: &str) -> Option<&'static str> {
    const STANDARD: &[&str] = &[
        "base",
        "dlc",
        "patch",
        "update",
        "translation",
        "mod",
        "hack",
        "archive",
        "extras",
        "manual",
        "soundtrack",
        "ost",
    ];
    STANDARD.iter().copied().find(|slot| *slot == name)
}

pub(super) fn component_kind(scan: &ScanConfig, name: &str) -> Option<Option<&'static str>> {
    if scan.use_standard_package_layout {
        if let Some(slot) = standard_component_kind(name) {
            return Some(Some(slot));
        }
    }
    scan.component_subdirs
        .iter()
        .any(|alias| alias.to_lowercase() == name)
        .then_some(None)
}

pub(super) fn extension(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(_, ext)| ext)
}

pub(crate) struct ArchiveName<'a> {
    stem: &'a str,
    format: &'static str,
    numbered: bool,
    volume: Option<String>,
}

pub(crate) fn archive_name(name: &str) -> Option<ArchiveName<'_>> {
    const FORMATS: &[&str] = &[
        "tar.gz", "tar.xz", "tar.zst", "tar.bz2", "zip", "7z", "rar", "tar", "tgz", "txz", "tzst",
        "tbz2",
    ];
    let lower = name.to_ascii_lowercase();
    let (base, suffix) = lower.rsplit_once('.')?;
    let digits = |value: &str| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit());
    let part_rar = base.rsplit_once('.').and_then(|(stem, part)| {
        let number = part.strip_prefix("part")?;
        (suffix == "rar" && digits(number)).then_some((stem, number))
    });
    let (stem, format, numbered, volume) = if let Some((stem, number)) = part_rar {
        (stem, "rar", true, Some(number))
    } else if digits(suffix) {
        let (stem, format) = base.rsplit_once('.')?;
        let format = match format {
            "7z" => "7z",
            "zip" => "zip",
            _ => return None,
        };
        (stem, format, true, Some(suffix))
    } else if let Some(number) = suffix
        .strip_prefix(['r', 'z'])
        .filter(|number| number.len() == 2 && digits(number))
    {
        let format = if suffix.starts_with('r') {
            "rar"
        } else {
            "zip"
        };
        (base, format, false, Some(number))
    } else {
        let (stem, format) = FORMATS.iter().find_map(|&format| {
            let stem = lower.strip_suffix(format)?.strip_suffix('.')?;
            Some((stem, format))
        })?;
        (stem, format, false, None)
    };
    if stem.is_empty() {
        return None;
    }
    Some(ArchiveName {
        stem: &name[..stem.len()],
        format,
        numbered,
        volume: volume.map(|number| number.trim_start_matches('0').to_owned()),
    })
}

impl ArchiveName<'_> {
    pub(crate) fn format(&self) -> &'static str {
        self.format
    }
}

pub(super) struct ArchiveGroup {
    pub(super) name: String,
    pub(super) files: Vec<PathBuf>,
    pub(super) is_volume: bool,
}

#[derive(Default)]
pub(super) struct ArchiveGroups {
    groups: BTreeMap<(String, &'static str, bool), Vec<ArchivePart>>,
}

struct ArchivePart {
    volume: Option<String>,
    stem: String,
    path: PathBuf,
}

impl ArchiveGroups {
    pub(super) fn insert(&mut self, archive: ArchiveName<'_>, path: PathBuf) {
        self.groups
            // Legacy extensions share a family with the corresponding plain archive.
            .entry((
                archive.stem.to_lowercase(),
                archive.format(),
                archive.numbered,
            ))
            .or_default()
            .push(ArchivePart {
                volume: archive.volume,
                stem: archive.stem.to_owned(),
                path,
            });
    }

    pub(super) fn into_groups(self) -> Vec<ArchiveGroup> {
        let mut groups = Vec::new();
        for mut files in self.groups.into_values() {
            // Compare significant digit counts first to sort even numbers larger than u64.
            files.sort_unstable_by(|a, b| {
                a.volume
                    .as_ref()
                    .map(String::len)
                    .cmp(&b.volume.as_ref().map(String::len))
                    .then_with(|| a.volume.cmp(&b.volume))
                    .then_with(|| a.path.cmp(&b.path))
            });
            if files
                .last()
                .expect("archive group has files")
                .volume
                .is_some()
            {
                groups.push(ArchiveGroup {
                    name: files[0].stem.clone(),
                    files: files.into_iter().map(|file| file.path).collect(),
                    is_volume: true,
                });
            } else {
                groups.extend(files.into_iter().map(|file| ArchiveGroup {
                    name: file.stem,
                    files: vec![file.path],
                    is_volume: false,
                }));
            }
        }
        groups
    }
}

pub(super) fn is_payload(name: &str) -> bool {
    !name.starts_with('.')
        && name != "thumbs.db"
        && !matches!(
            extension(name),
            "txt" | "md" | "url" | "nfo" | "ini" | "jpg" | "jpeg" | "png" | "webp" | "bmp" | "gif"
        )
}
