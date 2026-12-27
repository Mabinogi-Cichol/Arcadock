use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::config::{LibraryContentType, ScanConfig, ScanMode};

use super::{
    archive_name, classification::*, model::*, paths::*, platform::infer_platform_from_dir, rom,
    scanner::*,
};

pub(super) struct DiscoveredGame {
    pub(super) id: String,
    pub(super) item: ScanPreviewItem,
    pub(super) archive: Option<ArchiveGroup>,
    pub(super) rom_files: Vec<(PathBuf, &'static str)>,
}

pub(super) struct Discovery<'a> {
    scan: &'a ScanConfig,
    library_id: &'a str,
    content_type: LibraryContentType,
    library_platform: Option<&'a str>,
    pub(super) seen_ids: HashSet<String>,
    pub(super) ignored_count: usize,
    pub(super) errors: Vec<ScanError>,
}

#[derive(Default)]
pub(super) struct DirectoryContents {
    pub(super) directories: Vec<PathBuf>,
    pub(super) files: Vec<String>,
    rom_files: Vec<PathBuf>,
    pub(super) archives: Vec<ArchiveGroup>,
    pub(super) ignored: bool,
    pub(super) forced_game: bool,
}

pub(super) enum DirectoryMatch {
    Ignore,
    Game(String),
    Archive,
    Category { allow_wrapper: bool },
}

pub(super) fn discover_games<'a>(
    paths: &[PathBuf],
    scan: &'a ScanConfig,
    library_id: &'a str,
    content_type: LibraryContentType,
    library_platform: Option<&'a str>,
    mut emit: impl FnMut(DiscoveredGame),
) -> Discovery<'a> {
    let mut discovery = Discovery {
        scan,
        library_id,
        content_type,
        library_platform,
        seen_ids: HashSet::new(),
        ignored_count: 0,
        errors: Vec::new(),
    };
    let mut category = Vec::new();
    for source in paths {
        if let Some(contents) = discovery.inspect(source, "", 0) {
            if content_type == LibraryContentType::Rom {
                discovery.visit_rom(source, source, contents, &mut category, &mut emit);
                continue;
            }
            for path in contents.directories {
                discovery.visit(path, &mut category, None, &mut emit);
            }
            discovery.emit_archives(contents.archives, &category, Some("pc"), &mut emit);
        }
    }
    discovery
}

impl Discovery<'_> {
    fn inspect(&mut self, path: &Path, relative: &str, depth: usize) -> Option<DirectoryContents> {
        let mut contents = DirectoryContents::default();
        let mut archives = ArchiveGroups::default();
        let candidate = depth != 0;
        let rom = self.content_type == LibraryContentType::Rom;
        let collect_rom = rom
            && match self.scan.mode {
                ScanMode::Flat => depth <= 1,
                ScanMode::FixedDepth => {
                    depth + 1 == usize::from(self.scan.depth.expect("validated fixed_depth"))
                }
                ScanMode::Auto => true,
            };
        let collect_payloads = self.scan.mode == ScanMode::Auto;
        let collect_archives = self.scan.include_archives
            && match self.scan.mode {
                ScanMode::Flat => !candidate,
                ScanMode::FixedDepth => {
                    depth + 1 == usize::from(self.scan.depth.expect("validated fixed_depth"))
                }
                ScanMode::Auto => true,
            };
        let collect_archives = if rom {
            collect_rom && self.scan.include_archives
        } else {
            collect_archives
        };
        let entries = match fs::read_dir(path) {
            Ok(entries) => entries,
            Err(error) => {
                self.errors
                    .push(scan_error(self.library_id, None, path, error));
                return None;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    self.errors
                        .push(scan_error(self.library_id, None, path, error));
                    continue;
                }
            };
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => contents.directories.push(entry.path()),
                Ok(kind) if candidate || collect_archives || collect_rom => {
                    let name = entry.file_name();
                    let name = name.to_string_lossy();
                    let marker = matches!(name.as_ref(), ".arcadock-ignore" | ".arcadock-game");
                    if candidate
                        && marker
                        && (kind.is_file() || (kind.is_symlink() && entry.path().is_file()))
                    {
                        contents.ignored |= name == ".arcadock-ignore";
                        contents.forced_game |= name == ".arcadock-game";
                    } else if kind.is_file() {
                        let archive = collect_archives
                            .then_some(&name)
                            .and_then(|name| archive_name(name));
                        if let Some(archive) = archive {
                            let name = name.to_lowercase();
                            let relative = if candidate {
                                format!("{relative}/{name}")
                            } else {
                                name.clone()
                            };
                            if self.is_excluded(&name, &relative) {
                                self.ignored_count += 1;
                            } else {
                                archives.insert(archive, entry.path());
                            }
                        } else if collect_rom && archive_name(&name).is_none() {
                            let name = name.to_lowercase();
                            let relative = if candidate {
                                format!("{relative}/{name}")
                            } else {
                                name.clone()
                            };
                            if self.is_excluded(&name, &relative) {
                                self.ignored_count += 1;
                            } else {
                                contents.rom_files.push(entry.path());
                            }
                        } else if !rom && candidate && collect_payloads {
                            contents.files.push(name.to_lowercase());
                        }
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    self.errors
                        .push(scan_error(self.library_id, None, &entry.path(), error))
                }
            }
        }
        contents.directories.sort_unstable();
        contents.files.sort_unstable();
        contents.archives = archives.into_groups();
        if collect_rom {
            contents.archives.retain(|archive| {
                let path = &archive.files[0];
                let name = directory_name(path).to_lowercase();
                if !archive.is_volume && matches!(extension(&name), "zip" | "7z") {
                    contents.rom_files.push(path.clone());
                    false
                } else {
                    true
                }
            });
            contents.rom_files.sort_unstable();
        }
        Some(contents)
    }

    fn visit(
        &mut self,
        path: PathBuf,
        category: &mut Vec<String>,
        inspected: Option<DirectoryContents>,
        emit: &mut impl FnMut(DiscoveredGame),
    ) {
        let folder_name = directory_name(&path);
        let relative_path = relative_name(category, &folder_name);
        let name = folder_name.to_lowercase();
        let relative = relative_path.to_lowercase();
        if self.is_excluded(&name, &relative) {
            self.ignored_count += 1;
            return;
        }
        let depth = category.len() + 1;
        let Some(mut contents) = inspected.or_else(|| self.inspect(&path, &relative, depth)) else {
            return;
        };
        let mut decision = classify_directory(self.scan, &relative, depth, &contents);
        let mut probed = None;
        if matches!(
            decision,
            DirectoryMatch::Category {
                allow_wrapper: true
            }
        ) && !contents.files.iter().any(|file| is_payload(file))
        {
            let children = contents.directories.iter().filter(|child| {
                let name = directory_name(child).to_lowercase();
                !self.is_excluded(&name, &format!("{relative}/{name}"))
            });
            if children
                .clone()
                .any(|child| same_game_name(&name, &directory_name(child).to_lowercase()))
            {
                let mut children = children.peekable();
                let first = children.next().expect("matching child exists");
                // Probe only the possible wrapper child. Sibling markers need no directory listing.
                let child = if children.peek().is_none() {
                    Some(first)
                } else {
                    let mut visible = std::iter::once(first)
                        .chain(children)
                        .filter(|child| !child.join(".arcadock-ignore").is_file());
                    visible.next().filter(|_| visible.next().is_none())
                };
                if let Some(child) = child {
                    let child_name = directory_name(child).to_lowercase();
                    if same_game_name(&name, &child_name) {
                        let child_relative = format!("{relative}/{child_name}");
                        let child_contents = self.inspect(child, &child_relative, depth + 1);
                        if child_contents.as_ref().is_some_and(|contents| {
                            matches!(
                                classify_directory(self.scan, &child_relative, depth + 1, contents),
                                DirectoryMatch::Game(_)
                            )
                        }) {
                            decision = DirectoryMatch::Game("wrapped_same_name".into());
                        }
                        probed = Some((child.clone(), child_contents));
                    }
                }
            }
        }

        let (source_kind, matched_by, archive) = match decision {
            DirectoryMatch::Ignore => {
                self.ignored_count += 1;
                return;
            }
            DirectoryMatch::Game(reason) => (SourceKind::Directory, reason, None),
            DirectoryMatch::Archive => {
                let archive = contents.archives.pop().expect("wrapper has one archive");
                let reason = if archive.is_volume {
                    "wrapped_archive_volume"
                } else {
                    "wrapped_archive"
                };
                (SourceKind::Archive, reason.into(), Some(archive))
            }
            DirectoryMatch::Category { .. } => {
                category.push(folder_name);
                if self.scan.mode != ScanMode::Auto || depth < usize::from(self.scan.max_depth) {
                    for child in contents.directories {
                        if probed.as_ref().is_some_and(|(path, _)| *path == child) {
                            if let Some((_, Some(child_contents))) = probed.take() {
                                self.visit(child, category, Some(child_contents), emit);
                            }
                        } else {
                            self.visit(child, category, None, emit);
                        }
                    }
                }
                self.emit_archives(contents.archives, category, Some("pc"), emit);
                category.pop();
                return;
            }
        };
        self.emit_game(
            ScanPreviewItem {
                source_kind,
                platform: Some("pc".into()),
                root_path: path,
                relative_path,
                folder_name,
                category_path: category.clone(),
                matched_by,
            },
            archive,
            Vec::new(),
            emit,
        );
    }

    fn visit_rom(
        &mut self,
        source: &Path,
        path: &Path,
        mut contents: DirectoryContents,
        category: &mut Vec<String>,
        emit: &mut impl FnMut(DiscoveredGame),
    ) {
        let at_source = source == path;
        let depth = category.len() + usize::from(!at_source);
        let folder_name = if at_source {
            String::new()
        } else {
            directory_name(path)
        };
        let relative_path = relative_name(category, &folder_name);
        let relative = relative_path.to_lowercase();
        if contents.ignored {
            self.ignored_count += 1;
            return;
        }
        let platform = self
            .library_platform
            .or_else(|| rom::directory_platform(category, source));
        let explicit_game =
            contents.forced_game || anchored(&self.scan.force_game_paths, &relative);
        let platform_category = self.scan.mode == ScanMode::Auto
            && !explicit_game
            && infer_platform_from_dir(&folder_name)
                .is_some_and(|dir_platform| platform.is_none() || platform == Some(dir_platform));
        let force_category = (self.scan.mode == ScanMode::Auto
            && anchored(&self.scan.force_category_paths, &relative))
            || platform_category;
        let has_subdir = |name: &str| {
            contents
                .directories
                .iter()
                .any(|dir| directory_name(dir).eq_ignore_ascii_case(name))
        };
        let ps3 = has_subdir("ps3_game");
        let unpacked_wiiu = ["code", "content", "meta"].into_iter().all(has_subdir);
        let (mut groups, other_payload) = rom::group_files(std::mem::take(&mut contents.rom_files));
        if !at_source && !force_category {
            let leaf = contents.directories.is_empty();
            if leaf
                && !other_payload
                && contents.archives.is_empty()
                && self.scan.mode != ScanMode::FixedDepth
            {
                let package = (self.scan.mode == ScanMode::Auto)
                    .then(|| rom::package_group(&folder_name, &mut groups))
                    .flatten();
                if let Some(group) =
                    package.or_else(|| (groups.len() == 1).then(|| groups.pop().unwrap()))
                {
                    self.emit_rom(group, Some(path), category, platform, emit);
                    return;
                }
            }
            let fixed = self.scan.depth.map(usize::from);
            let directory_reason = match self.scan.mode {
                ScanMode::Flat => Some("flat".to_owned()),
                ScanMode::FixedDepth if fixed == Some(depth) => {
                    Some(format!("fixed_depth:{depth}"))
                }
                ScanMode::Auto if ps3 => Some("engine_dir:ps3_game".into()),
                ScanMode::Auto if unpacked_wiiu => Some("engine_dir:wiiu".into()),
                ScanMode::Auto if anchored(&self.scan.force_game_paths, &relative) => {
                    Some("force_game_path".into())
                }
                ScanMode::Auto if contents.forced_game => Some("marker_file".into()),
                _ => None,
            };
            if let Some(matched_by) = directory_reason {
                self.emit_game(
                    ScanPreviewItem {
                        source_kind: SourceKind::Directory,
                        platform: platform
                            .or(ps3.then_some("ps3"))
                            .or(unpacked_wiiu.then_some("wiiu"))
                            .map(str::to_owned),
                        root_path: path.to_path_buf(),
                        relative_path,
                        folder_name,
                        category_path: category.clone(),
                        matched_by,
                    },
                    None,
                    Vec::new(),
                    emit,
                );
                return;
            }
            if self.scan.mode == ScanMode::Auto
                && leaf
                && !other_payload
                && groups.is_empty()
                && contents.archives.len() == 1
            {
                let archive = contents.archives.pop().unwrap();
                let matched_by = if archive.is_volume {
                    "wrapped_archive_volume"
                } else {
                    "wrapped_archive"
                };
                self.emit_game(
                    ScanPreviewItem {
                        source_kind: SourceKind::Archive,
                        platform: platform.map(str::to_owned),
                        root_path: path.to_path_buf(),
                        relative_path,
                        folder_name,
                        category_path: category.clone(),
                        matched_by: matched_by.into(),
                    },
                    Some(archive),
                    Vec::new(),
                    emit,
                );
                return;
            }
        }

        if !at_source {
            category.push(folder_name);
        }
        let descend = match self.scan.mode {
            ScanMode::Auto => depth < usize::from(self.scan.max_depth),
            ScanMode::Flat => at_source,
            ScanMode::FixedDepth => {
                depth < usize::from(self.scan.depth.expect("validated fixed_depth"))
            }
        };
        if descend {
            for child in contents.directories {
                let name = directory_name(&child).to_lowercase();
                let relative = relative_name(category, &name).to_lowercase();
                if self.is_excluded(&name, &relative) {
                    self.ignored_count += 1;
                } else if let Some(contents) = self.inspect(&child, &relative, depth + 1) {
                    self.visit_rom(source, &child, contents, category, emit);
                }
            }
        }
        let platform = self
            .library_platform
            .or_else(|| rom::directory_platform(category, source));
        for group in groups {
            self.emit_rom(group, None, category, platform, emit);
        }
        self.emit_archives(contents.archives, category, platform, emit);
        if !at_source {
            category.pop();
        }
    }

    fn emit_rom(
        &mut self,
        mut group: rom::RomGroup,
        wrapper: Option<&Path>,
        category: &[String],
        platform: Option<&str>,
        emit: &mut impl FnMut(DiscoveredGame),
    ) {
        let platform = platform.or_else(|| group.platform()).map(str::to_owned);
        let (root_path, folder_name, matched_by) = if let Some(path) = wrapper {
            let reason = match group.reason {
                "rom_package_group" => group.reason,
                "rom_multidisc" => "wrapped_rom_multidisc",
                _ => "wrapped_rom",
            };
            if group.files.len() == 1 {
                group.files[0].1 = "rom";
            }
            (path.to_path_buf(), directory_name(path), reason)
        } else {
            (group.files[0].0.clone(), group.name, group.reason)
        };
        self.emit_game(
            ScanPreviewItem {
                source_kind: SourceKind::Rom,
                platform,
                relative_path: relative_name(category, &directory_name(&root_path)),
                root_path,
                folder_name,
                category_path: category.to_vec(),
                matched_by: matched_by.into(),
            },
            None,
            group.files,
            emit,
        );
    }

    fn emit_archives(
        &mut self,
        archives: Vec<ArchiveGroup>,
        category: &[String],
        platform: Option<&str>,
        emit: &mut impl FnMut(DiscoveredGame),
    ) {
        for archive in archives {
            let root_path = archive.files[0].clone();
            let matched_by = if archive.is_volume {
                "archive_volume"
            } else {
                "archive_file"
            };
            self.emit_game(
                ScanPreviewItem {
                    source_kind: SourceKind::Archive,
                    platform: platform.map(str::to_owned),
                    relative_path: relative_name(category, &directory_name(&root_path)),
                    root_path,
                    folder_name: archive.name.clone(),
                    category_path: category.to_vec(),
                    matched_by: matched_by.into(),
                },
                Some(archive),
                Vec::new(),
                emit,
            );
        }
    }

    fn emit_game(
        &mut self,
        item: ScanPreviewItem,
        archive: Option<ArchiveGroup>,
        rom_files: Vec<(PathBuf, &'static str)>,
        emit: &mut impl FnMut(DiscoveredGame),
    ) {
        let id = compute_item_id(self.library_id, &item.root_path);
        if self.seen_ids.insert(id.clone()) {
            emit(DiscoveredGame {
                id,
                item,
                archive,
                rom_files,
            });
        } else {
            tracing::warn!(library_id = self.library_id, item_id = %id, path = %item.root_path.display(), "duplicate game source");
        }
    }

    fn is_excluded(&self, name: &str, relative: &str) -> bool {
        name.starts_with('.')
            || matches!(
                name,
                "@eadir" | "#recycle" | "$recycle.bin" | "system volume information" | "__macosx"
            )
            || self.scan.exclude_patterns.iter().any(|pattern| {
                let pattern = pattern.replace('\\', "/").to_lowercase();
                glob_matches(&pattern, name) || glob_matches(&pattern, relative)
            })
    }
}
