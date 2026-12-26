use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::config::{ScanConfig, ScanMode};

use super::{classification::*, model::*, paths::*, scanner::*};

pub(super) struct DiscoveredGame {
    pub(super) id: String,
    pub(super) item: ScanPreviewItem,
}

pub(super) struct Discovery<'a> {
    scan: &'a ScanConfig,
    library_id: &'a str,
    pub(super) seen_ids: HashSet<String>,
    pub(super) ignored_count: usize,
    pub(super) errors: Vec<ScanError>,
}

#[derive(Default)]
pub(super) struct DirectoryContents {
    pub(super) directories: Vec<PathBuf>,
    pub(super) files: Vec<String>,
    pub(super) ignored: bool,
    pub(super) forced_game: bool,
}

pub(super) enum DirectoryMatch {
    Ignore,
    Game(String),
    Category { allow_wrapper: bool },
}

pub(super) fn discover_games<'a>(
    paths: &[PathBuf],
    scan: &'a ScanConfig,
    library_id: &'a str,
    mut emit: impl FnMut(DiscoveredGame),
) -> Discovery<'a> {
    let mut discovery = Discovery {
        scan,
        library_id,
        seen_ids: HashSet::new(),
        ignored_count: 0,
        errors: Vec::new(),
    };
    let mut category = Vec::new();
    for source in paths {
        if let Some(contents) = discovery.inspect(source, false) {
            for path in contents.directories {
                discovery.visit(path, &mut category, None, &mut emit);
            }
        }
    }
    discovery
}

impl Discovery<'_> {
    fn inspect(&mut self, path: &Path, candidate: bool) -> Option<DirectoryContents> {
        let mut contents = DirectoryContents::default();
        let collect_payloads = self.scan.mode == ScanMode::Auto;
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
                Ok(kind) if candidate => {
                    let name = entry.file_name();
                    let name = name.to_string_lossy();
                    let marker = matches!(name.as_ref(), ".arcadock-ignore" | ".arcadock-game");
                    if marker && (kind.is_file() || (kind.is_symlink() && entry.path().is_file())) {
                        contents.ignored |= name == ".arcadock-ignore";
                        contents.forced_game |= name == ".arcadock-game";
                    } else if collect_payloads && kind.is_file() {
                        contents.files.push(name.to_lowercase());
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
        let Some(contents) = inspected.or_else(|| self.inspect(&path, true)) else {
            return;
        };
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
                        let child_contents = self.inspect(child, true);
                        if child_contents.as_ref().is_some_and(|contents| {
                            matches!(
                                classify_directory(
                                    self.scan,
                                    &format!("{relative}/{child_name}"),
                                    depth + 1,
                                    contents
                                ),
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

        match decision {
            DirectoryMatch::Ignore => self.ignored_count += 1,
            DirectoryMatch::Game(matched_by) => {
                let id = compute_item_id(self.library_id, &path);
                if self.seen_ids.insert(id.clone()) {
                    emit(DiscoveredGame {
                        id,
                        item: ScanPreviewItem {
                            source_kind: SourceKind::Directory,
                            root_path: path,
                            relative_path,
                            folder_name,
                            category_path: category.clone(),
                            matched_by,
                        },
                    });
                } else {
                    tracing::warn!(library_id = self.library_id, item_id = %id, path = %path.display(), "duplicate game directory");
                }
            }
            DirectoryMatch::Category { .. } => {
                category.push(folder_name);
                for child in contents.directories {
                    if probed.as_ref().is_some_and(|(path, _)| *path == child) {
                        if let Some((_, Some(child_contents))) = probed.take() {
                            self.visit(child, category, Some(child_contents), emit);
                        }
                    } else {
                        self.visit(child, category, None, emit);
                    }
                }
                category.pop();
            }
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
