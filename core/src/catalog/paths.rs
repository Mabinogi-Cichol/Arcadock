use std::fs;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::util::hex_encode;

pub fn normalize_path(path: &Path) -> String {
    normalize_existing_path(path).unwrap_or_else(|| {
        let mut normalized = PathBuf::new();
        for component in path.components() {
            match component {
                Component::CurDir => {}
                Component::ParentDir => match normalized.components().next_back() {
                    Some(Component::Normal(_)) => {
                        normalized.pop();
                    }
                    Some(Component::RootDir) => {}
                    _ => normalized.push(component),
                },
                _ => normalized.push(component),
            }
        }
        if normalized.as_os_str().is_empty() {
            normalized.push(".");
        }
        normalized_path_string(&normalized)
    })
}

pub(super) fn normalize_existing_path(path: &Path) -> Option<String> {
    fs::canonicalize(path)
        .ok()
        .map(|path| normalized_path_string(&path))
}

fn normalized_path_string(path: &Path) -> String {
    let normalized = path.to_string_lossy();
    #[cfg(windows)]
    {
        let mut normalized = normalized.replace('\\', "/");
        if normalized.starts_with("//?/UNC/") {
            normalized.replace_range(..8, "//");
        } else if normalized.starts_with("//?/") {
            normalized.drain(..4);
        }
        let drive = normalized.as_bytes().get(1..3) == Some(b":/")
            && normalized.as_bytes()[0].is_ascii_alphabetic();
        if drive {
            normalized[..1].make_ascii_uppercase();
        }
        let trimmed = normalized.trim_end_matches('/');
        let root_len = if drive { 3 } else { 1 };
        normalized.truncate(trimmed.len().max(root_len));
        normalized
    }
    #[cfg(not(windows))]
    {
        normalized.into_owned()
    }
}

pub fn compute_item_id(library_id: &str, game_dir: &Path) -> String {
    compute_item_id_from_normalized(library_id, &normalize_path(game_dir))
}

pub(super) fn join_normalized_path(canonical_parent: &str, name: &str) -> String {
    if canonical_parent.ends_with('/') {
        format!("{canonical_parent}{name}")
    } else {
        format!("{canonical_parent}/{name}")
    }
}

pub(super) fn compute_item_id_from_normalized(library_id: &str, normalized_path: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(library_id);
    digest.update(b"\0");
    digest.update(normalized_path);
    short_hex(&digest.finalize())
}

pub(super) fn short_hex(digest: &[u8]) -> String {
    hex_encode(&digest[..8])
}

pub(crate) fn hash_name(name: &str) -> bool {
    matches!(name.len(), 32 | 40 | 64) && name.bytes().all(|byte| byte.is_ascii_hexdigit())
}
