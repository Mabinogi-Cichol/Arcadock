use super::{json_response, ApiError};

use std::fs;
use std::io::{self};
use std::path::Path as FsPath;

use axum::extract::Query;
use axum::response::Response;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::catalog::{self as game_catalog};

#[derive(Deserialize)]
pub(super) struct DirsQuery {
    path: Option<String>,
}

pub(super) async fn admin_dirs(Query(query): Query<DirsQuery>) -> Result<Response, ApiError> {
    tokio::task::spawn_blocking(move || browse_dirs(query.path.as_deref().unwrap_or_default()))
        .await
        .map_err(|_| ApiError::Internal)?
}

fn directory_entry(name: &str, path: &FsPath) -> Value {
    json!({
        "name": name,
        "path": path.to_string_lossy(),
        "readable": fs::read_dir(path).is_ok(),
    })
}

fn browse_dirs(path: &str) -> Result<Response, ApiError> {
    if path.is_empty() {
        #[cfg(unix)]
        let entries = vec![directory_entry("/", FsPath::new("/"))];
        #[cfg(windows)]
        let entries: Vec<_> = (b'A'..=b'Z')
            .filter_map(|letter| {
                let root = format!("{}:\\", char::from(letter));
                let path = FsPath::new(&root);
                path.is_dir().then(|| directory_entry(&root, path))
            })
            .collect();
        return Ok(json_response(json!({
            "current": null,
            "parent": null,
            "entries": entries,
        })));
    }

    let path = FsPath::new(path);
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(ApiError::DirNotFound),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Err(ApiError::DirNotFound);
        }
        Err(_) => return Err(ApiError::Internal),
    }
    let current = game_catalog::normalize_path(path);
    let path = FsPath::new(&current);
    let mut directories = Vec::new();
    for entry in fs::read_dir(path).map_err(|_| ApiError::Internal)? {
        let entry = entry.map_err(|_| ApiError::Internal)?;
        let file_type = entry.file_type().map_err(|_| ApiError::Internal)?;
        if file_type.is_dir() && !file_type.is_symlink() {
            directories.push(entry.file_name());
        }
    }
    directories.sort_unstable();
    let entries: Vec<_> = directories
        .iter()
        .take(500)
        .map(|name| directory_entry(&name.to_string_lossy(), &path.join(name)))
        .collect();
    Ok(json_response(json!({
        "current": current,
        "parent": path.parent().map(FsPath::to_string_lossy),
        "entries": entries,
    })))
}
