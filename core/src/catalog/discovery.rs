use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::config::{LibraryContentType, ScanConfig, ScanMode};

use super::{
    archive_name, classification::*, model::*, paths::*, platform::infer_platform_from_dir, rom,
    scanner::*,
};

pub(super) struct DiscoveredGame {
    pub(super) id: String,
    pub(super) item: ScanPreviewItem,
    pub(super) files: Vec<DiscoveredFile>,
    pub(super) root_mtime: Option<SystemTime>,
}

pub(super) struct DiscoveredFile {
    pub(super) path: PathBuf,
    pub(super) kind: Option<&'static str>,
    pub(super) size: Option<u64>,
}

struct Discovery<'a> {
    scan: &'a ScanConfig,
    library_id: &'a str,
    library_platform: Option<&'a str>,
    requests: mpsc::Sender<InspectRequest>,
    cancelled: &'a AtomicBool,
    on_progress: &'a mut dyn FnMut(ScanProgress),
    last_progress: Instant,
    result: DiscoveryResult,
}

#[derive(Default)]
pub(super) struct DiscoveryResult {
    pub(super) scanned_dirs: usize,
    pub(super) seen_ids: HashSet<String>,
    pub(super) ignored_count: usize,
    pub(super) errors: Vec<ScanError>,
}

const DISCOVERY_WORKERS: usize = 4;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(120);

struct InspectRequest {
    path: PathBuf,
    root: DirectoryRoot,
    relative: String,
    depth: usize,
    reply: mpsc::SyncSender<Inspection>,
}

#[derive(Default)]
struct Inspection {
    contents: Option<DirectoryContents>,
    ignored_count: usize,
    errors: Vec<ScanError>,
}

#[derive(Default)]
pub(super) struct DirectoryContents {
    pub(super) directories: Vec<PathBuf>,
    pub(super) files: Vec<String>,
    rom_payload: (Vec<rom::RomGroup>, bool),
    pub(super) archives: Vec<ArchiveGroup>,
    pub(super) ignored: bool,
    pub(super) forced_game: bool,
    metadata: DirectoryMetadata,
}

#[derive(Clone, Default)]
struct DirectoryRoot {
    normalized_path: Option<String>,
    mtime: Option<SystemTime>,
}

#[derive(Default)]
struct DirectoryMetadata {
    root: DirectoryRoot,
    children: HashMap<PathBuf, DirectoryRoot>,
    files: HashMap<PathBuf, FileEntry>,
}

struct FileEntry {
    size: Option<u64>,
    can_join_path: bool,
}

fn can_join_entry_path(_metadata: Option<&fs::Metadata>) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        // Windows junctions and other reparse points can change the canonical path.
        _metadata
            .is_some_and(|metadata| metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)
    }
    #[cfg(not(windows))]
    {
        true
    }
}

pub(super) enum DirectoryMatch {
    Ignore,
    Game(String),
    Archive,
    Category { allow_wrapper: bool },
}

pub(super) fn discover_games(
    paths: &[PathBuf],
    scan: &ScanConfig,
    library_id: &str,
    content_type: LibraryContentType,
    library_platform: Option<&str>,
    emit: impl FnMut(DiscoveredGame),
) -> DiscoveryResult {
    discover_games_with_options(
        paths,
        scan,
        (library_id, content_type, library_platform),
        &AtomicBool::new(false),
        |_| {},
        emit,
    )
    .expect("preview discovery cannot be cancelled")
}

pub(super) fn discover_games_with_options(
    paths: &[PathBuf],
    scan: &ScanConfig,
    (library_id, content_type, library_platform): (&str, LibraryContentType, Option<&str>),
    cancelled: &AtomicBool,
    mut on_progress: impl FnMut(ScanProgress),
    mut emit: impl FnMut(DiscoveredGame),
) -> Option<DiscoveryResult> {
    on_progress(ScanProgress::default());
    if cancelled.load(Ordering::Relaxed) {
        return None;
    }
    let (requests, pending) = mpsc::channel::<InspectRequest>();
    let pending = &Mutex::new(pending);
    thread::scope(|scope| {
        for _ in 0..DISCOVERY_WORKERS {
            scope.spawn(move || loop {
                let request = pending.lock().unwrap().recv();
                let Ok(request) = request else { break };
                let mut result = Inspection::default();
                result.contents = inspect_directory(
                    &request,
                    (scan, library_id, content_type),
                    cancelled,
                    &mut result,
                );
                let _ = request.reply.send(result);
            });
        }
        let mut discovery = Discovery {
            scan,
            library_id,
            library_platform,
            requests,
            cancelled,
            on_progress: &mut on_progress,
            last_progress: Instant::now(),
            result: DiscoveryResult::default(),
        };
        let mut category = Vec::new();
        for source in paths {
            if cancelled.load(Ordering::Relaxed) {
                return None;
            }
            if let Some(contents) = discovery.inspect(source, "", 0, DirectoryRoot::default()) {
                discovery.report(
                    source
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned()),
                );
                if content_type == LibraryContentType::Rom {
                    discovery.visit_rom(source, source, contents, &mut category, &mut emit);
                    continue;
                }
                discovery.visit_children(
                    contents.directories,
                    &contents.metadata.children,
                    &mut category,
                    None,
                    |this, child, contents, category| {
                        this.visit(child, category, contents, &mut emit);
                    },
                );
                discovery.emit_archives(
                    contents.archives,
                    &contents.metadata,
                    &category,
                    Some("pc"),
                    &mut emit,
                );
            }
        }
        if cancelled.load(Ordering::Relaxed) {
            return None;
        }
        discovery.report(None);
        (!cancelled.load(Ordering::Relaxed)).then_some(discovery.result)
    })
}

fn inspect_directory(
    request: &InspectRequest,
    (scan, library_id, content_type): (&ScanConfig, &str, LibraryContentType),
    cancelled: &AtomicBool,
    result: &mut Inspection,
) -> Option<DirectoryContents> {
    if cancelled.load(Ordering::Relaxed) {
        return None;
    }
    let InspectRequest {
        path,
        root,
        relative,
        depth,
        ..
    } = request;
    let (path, depth) = (path.as_path(), *depth);
    let Inspection {
        ignored_count,
        errors,
        ..
    } = result;
    let mut contents = DirectoryContents::default();
    let mut archives = ArchiveGroups::default();
    let mut rom_files = Vec::new();
    let candidate = depth != 0;
    let rom = content_type == LibraryContentType::Rom;
    let collect_rom = rom
        && match scan.mode {
            ScanMode::Flat => depth <= 1,
            ScanMode::FixedDepth => {
                depth + 1 == usize::from(scan.depth.expect("validated fixed_depth"))
            }
            ScanMode::Auto => true,
        };
    let collect_payloads = scan.mode == ScanMode::Auto;
    let collect_archives = scan.include_archives
        && match scan.mode {
            ScanMode::Flat => !candidate,
            ScanMode::FixedDepth => {
                depth + 1 == usize::from(scan.depth.expect("validated fixed_depth"))
            }
            ScanMode::Auto => true,
        };
    let collect_archives = if rom {
        collect_rom && scan.include_archives
    } else {
        collect_archives
    };
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) => {
            errors.push(scan_error(library_id, None, path, error));
            return None;
        }
    };
    contents.metadata.root = if candidate {
        root.clone()
    } else {
        DirectoryRoot {
            // A lexical fallback does not establish a canonical parent for its children.
            normalized_path: normalize_existing_path(path),
            mtime: None,
        }
    };
    let canonical_parent = contents.metadata.root.normalized_path.as_deref();
    for (index, entry) in entries.enumerate() {
        if index % 256 == 0 && cancelled.load(Ordering::Relaxed) {
            return None;
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                errors.push(scan_error(library_id, None, path, error));
                continue;
            }
        };
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => {
                let path = entry.path();
                let metadata = (!kind.is_symlink())
                    .then(|| entry.metadata().ok())
                    .flatten();
                let normalized_path = canonical_parent
                    .filter(|_| !kind.is_symlink() && can_join_entry_path(metadata.as_ref()))
                    .map(|parent| {
                        join_normalized_path(parent, &entry.file_name().to_string_lossy())
                    });
                contents.metadata.children.insert(
                    path.clone(),
                    DirectoryRoot {
                        normalized_path,
                        mtime: metadata
                            .filter(fs::Metadata::is_dir)
                            .and_then(|metadata| metadata.modified().ok()),
                    },
                );
                contents.directories.push(path);
            }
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
                } else if kind.is_file() && !kind.is_symlink() {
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
                        if is_excluded(scan, &name, &relative) {
                            *ignored_count += 1;
                        } else {
                            archives
                                .insert(archive, record_file(&entry, &mut contents.metadata.files));
                        }
                    } else if collect_rom && archive_name(&name).is_none() {
                        let name = name.to_lowercase();
                        let relative = if candidate {
                            format!("{relative}/{name}")
                        } else {
                            name.clone()
                        };
                        if is_excluded(scan, &name, &relative) {
                            *ignored_count += 1;
                        } else {
                            rom_files.push(record_file(&entry, &mut contents.metadata.files));
                        }
                    } else if !rom && candidate && collect_payloads {
                        contents.files.push(name.to_lowercase());
                    }
                }
            }
            Ok(_) => {}
            Err(error) => errors.push(scan_error(library_id, None, &entry.path(), error)),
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
                rom_files.push(path.clone());
                false
            } else {
                true
            }
        });
        if !contents.ignored {
            rom_files.sort_unstable();
            contents.rom_payload = rom::group_files(rom_files, cancelled)?;
        }
    }
    Some(contents)
}

fn record_file(entry: &fs::DirEntry, files: &mut HashMap<PathBuf, FileEntry>) -> PathBuf {
    let path = entry.path();
    let metadata = entry.metadata().ok().filter(fs::Metadata::is_file);
    files.insert(
        path.clone(),
        FileEntry {
            can_join_path: can_join_entry_path(metadata.as_ref()),
            size: metadata.map(|metadata| metadata.len()),
        },
    );
    path
}

impl Discovery<'_> {
    fn report(&mut self, current_item: Option<String>) {
        (self.on_progress)(ScanProgress {
            scanned_dirs: self.result.scanned_dirs,
            discovered_games: self.result.seen_ids.len(),
            current_item,
            ..ScanProgress::default()
        });
        self.last_progress = Instant::now();
    }

    fn schedule(
        &self,
        path: &Path,
        relative: String,
        depth: usize,
        root: DirectoryRoot,
    ) -> mpsc::Receiver<Inspection> {
        let (reply, result) = mpsc::sync_channel(1);
        self.requests
            .send(InspectRequest {
                path: path.to_owned(),
                root,
                relative,
                depth,
                reply,
            })
            .expect("discovery workers are running");
        result
    }

    fn collect(
        &mut self,
        path: &Path,
        result: mpsc::Receiver<Inspection>,
    ) -> Option<DirectoryContents> {
        loop {
            if self.cancelled.load(Ordering::Relaxed) {
                return None;
            }
            if self.last_progress.elapsed() >= PROGRESS_INTERVAL {
                self.report(
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned()),
                );
            }
            match result
                .recv_timeout(PROGRESS_INTERVAL.saturating_sub(self.last_progress.elapsed()))
            {
                Ok(inspection) => {
                    if self.cancelled.load(Ordering::Relaxed) {
                        return None;
                    }
                    self.result.scanned_dirs += 1;
                    self.result.ignored_count += inspection.ignored_count;
                    self.result.errors.extend(inspection.errors);
                    return inspection.contents;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    panic!("directory inspection worker stopped")
                }
            }
        }
    }

    fn inspect(
        &mut self,
        path: &Path,
        relative: &str,
        depth: usize,
        root: DirectoryRoot,
    ) -> Option<DirectoryContents> {
        let result = self.schedule(path, relative.to_owned(), depth, root);
        self.collect(path, result)
    }

    fn visit_children(
        &mut self,
        children: Vec<PathBuf>,
        child_roots: &HashMap<PathBuf, DirectoryRoot>,
        category: &mut Vec<String>,
        mut probed: Option<(PathBuf, Option<DirectoryContents>)>,
        mut visit: impl FnMut(&mut Self, PathBuf, DirectoryContents, &mut Vec<String>),
    ) {
        let depth = category.len() + 1;
        let mut children = children.into_iter();
        loop {
            if self.cancelled.load(Ordering::Relaxed) {
                return;
            }
            let batch: Vec<_> = children
                .by_ref()
                .take(DISCOVERY_WORKERS)
                .map(|child| {
                    let name = directory_name(&child).to_lowercase();
                    let relative = relative_name(category, &name).to_lowercase();
                    let pending = if probed.as_ref().is_some_and(|(path, _)| *path == child) {
                        None
                    } else if is_excluded(self.scan, &name, &relative) {
                        self.result.ignored_count += 1;
                        None
                    } else {
                        Some(self.schedule(&child, relative, depth, child_roots[&child].clone()))
                    };
                    (child, pending)
                })
                .collect();
            if batch.is_empty() {
                break;
            }
            // Read siblings in parallel and consume results in the original depth-first order.
            for (child, pending) in batch {
                let contents = if let Some(pending) = pending {
                    self.collect(&child, pending)
                } else if probed.as_ref().is_some_and(|(path, _)| *path == child) {
                    probed.take().and_then(|(_, contents)| contents)
                } else {
                    None
                };
                if self.cancelled.load(Ordering::Relaxed) {
                    return;
                }
                if let Some(contents) = contents {
                    visit(self, child, contents, category);
                }
            }
        }
    }

    fn visit(
        &mut self,
        path: PathBuf,
        category: &mut Vec<String>,
        mut contents: DirectoryContents,
        emit: &mut impl FnMut(DiscoveredGame),
    ) {
        let folder_name = directory_name(&path);
        let relative_path = relative_name(category, &folder_name);
        let name = folder_name.to_lowercase();
        let relative = relative_path.to_lowercase();
        let depth = category.len() + 1;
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
                !is_excluded(self.scan, &name, &format!("{relative}/{name}"))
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
                        .take_while(|_| !self.cancelled.load(Ordering::Relaxed))
                        .filter(|child| !child.join(".arcadock-ignore").is_file());
                    visible.next().filter(|_| visible.next().is_none())
                };
                if let Some(child) = child {
                    let child_name = directory_name(child).to_lowercase();
                    if same_game_name(&name, &child_name) {
                        let child_relative = format!("{relative}/{child_name}");
                        let child_contents = self.inspect(
                            child,
                            &child_relative,
                            depth + 1,
                            contents.metadata.children[child].clone(),
                        );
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
                self.result.ignored_count += 1;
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
                    self.visit_children(
                        contents.directories,
                        &contents.metadata.children,
                        category,
                        probed,
                        |this, child, contents, category| {
                            this.visit(child, category, contents, emit);
                        },
                    );
                }
                self.emit_archives(
                    contents.archives,
                    &contents.metadata,
                    category,
                    Some("pc"),
                    emit,
                );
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
            &contents.metadata,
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
            self.result.ignored_count += 1;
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
        let (mut groups, other_payload) = std::mem::take(&mut contents.rom_payload);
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
                    self.emit_rom(
                        group,
                        Some(path),
                        &contents.metadata,
                        category,
                        platform,
                        emit,
                    );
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
                    &contents.metadata,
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
                    &contents.metadata,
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
            self.visit_children(
                contents.directories,
                &contents.metadata.children,
                category,
                None,
                |this, child, contents, category| {
                    this.visit_rom(source, &child, contents, category, emit);
                },
            );
        }
        let platform = self
            .library_platform
            .or_else(|| rom::directory_platform(category, source));
        for group in groups {
            if self.cancelled.load(Ordering::Relaxed) {
                break;
            }
            self.emit_rom(group, None, &contents.metadata, category, platform, emit);
        }
        self.emit_archives(
            contents.archives,
            &contents.metadata,
            category,
            platform,
            emit,
        );
        if !at_source {
            category.pop();
        }
    }

    fn emit_rom(
        &mut self,
        mut group: rom::RomGroup,
        wrapper: Option<&Path>,
        metadata: &DirectoryMetadata,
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
            metadata,
            emit,
        );
    }

    fn emit_archives(
        &mut self,
        archives: Vec<ArchiveGroup>,
        metadata: &DirectoryMetadata,
        category: &[String],
        platform: Option<&str>,
        emit: &mut impl FnMut(DiscoveredGame),
    ) {
        for archive in archives {
            if self.cancelled.load(Ordering::Relaxed) {
                break;
            }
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
                metadata,
                emit,
            );
        }
    }

    fn emit_game(
        &mut self,
        item: ScanPreviewItem,
        archive: Option<ArchiveGroup>,
        rom_files: Vec<(PathBuf, &'static str)>,
        metadata: &DirectoryMetadata,
        emit: &mut impl FnMut(DiscoveredGame),
    ) {
        if self.cancelled.load(Ordering::Relaxed) {
            return;
        }
        let normalized_path = metadata.root.normalized_path.as_deref();
        let id = match metadata.files.get(&item.root_path) {
            Some(file) => normalized_path
                .filter(|_| file.can_join_path)
                .map(|parent| {
                    compute_item_id_from_normalized(
                        self.library_id,
                        &join_normalized_path(parent, &directory_name(&item.root_path)),
                    )
                }),
            None => {
                normalized_path.map(|path| compute_item_id_from_normalized(self.library_id, path))
            }
        }
        .unwrap_or_else(|| compute_item_id(self.library_id, &item.root_path));
        if self.result.seen_ids.insert(id.clone()) {
            if self.last_progress.elapsed() >= PROGRESS_INTERVAL {
                self.report(Some(item.folder_name.clone()));
            }
            let files = if let Some(archive) = archive {
                archive
                    .files
                    .into_iter()
                    .map(|path| {
                        let kind = if archive.is_volume {
                            Some("volume")
                        } else {
                            (path != item.root_path).then_some("archive")
                        };
                        DiscoveredFile {
                            size: metadata.files[&path].size,
                            path,
                            kind,
                        }
                    })
                    .collect()
            } else {
                let multiple = rom_files.len() > 1;
                rom_files
                    .into_iter()
                    .map(|(path, kind)| {
                        let kind = (multiple || path != item.root_path).then_some(kind);
                        DiscoveredFile {
                            size: metadata.files[&path].size,
                            path,
                            kind,
                        }
                    })
                    .collect()
            };
            emit(DiscoveredGame {
                id,
                item,
                files,
                root_mtime: metadata.root.mtime,
            });
        } else {
            tracing::warn!(library_id = self.library_id, item_id = %id, path = %item.root_path.display(), "duplicate game source");
        }
    }
}
fn is_excluded(scan: &ScanConfig, name: &str, relative: &str) -> bool {
    name.starts_with('.')
        || matches!(
            name,
            "@eadir" | "#recycle" | "$recycle.bin" | "system volume information" | "__macosx"
        )
        || scan.exclude_patterns.iter().any(|pattern| {
            let pattern = pattern.replace('\\', "/").to_lowercase();
            glob_matches(&pattern, name) || glob_matches(&pattern, relative)
        })
}
