use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Component, Path as FsPath};
use std::pin::Pin;
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard};
use std::task::{Context, Poll};

use axum::body::Body;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use bytes::{BufMut, Bytes};
use http_body::Frame;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::catalog::{AssetSlot, Catalog, GameRecord};

#[derive(Clone)]
pub struct AppState {
    pub catalog: Arc<RwLock<Catalog>>,
}

impl AppState {
    fn read_catalog(&self) -> RwLockReadGuard<'_, Catalog> {
        self.catalog.read().unwrap_or_else(PoisonError::into_inner)
    }
}

pub fn api_router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/libraries", get(list_libraries))
        .route("/api/v1/health", get(health))
        .route("/api/v1/games", get(list_games))
        .route("/api/v1/games/{id}", get(get_game))
        .route("/api/v1/games/{id}/download", get(download_game))
        .route("/api/v1/games/{id}/assets/{slot}", get(get_asset))
        .with_state(state)
}

enum ApiError {
    NotFound(&'static str),
    BadQuery,
    Internal,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, message) = match self {
            Self::NotFound(message) => (StatusCode::NOT_FOUND, "NOT_FOUND", message),
            Self::BadQuery => (
                StatusCode::BAD_REQUEST,
                "BAD_REQUEST",
                "invalid games query",
            ),
            Self::Internal => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "INTERNAL_ERROR",
                "internal server error",
            ),
        };
        let mut response = json_response(json!({"error": {"code": code, "message": message}}));
        *response.status_mut() = status;
        response
    }
}

fn json_response(value: Value) -> Response {
    (
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        Json(value),
    )
        .into_response()
}

async fn list_libraries(State(state): State<AppState>) -> Response {
    let body = json!({"libraries": state.read_catalog().libraries});
    json_response(body)
}

async fn health(State(state): State<AppState>) -> Response {
    let body = {
        let catalog = state.read_catalog();
        json!({
            "status": "ok",
            "library_count": catalog.libraries.len(),
            "game_count": catalog.games.len(),
            "scanned_at": catalog.scanned_at,
            "etag": catalog.etag,
            "scan_errors": catalog.scan_errors,
        })
    };
    json_response(body)
}

#[derive(Deserialize)]
struct GamesQuery {
    library: Option<String>,
    q: Option<String>,
}

async fn list_games(
    State(state): State<AppState>,
    query: Result<Query<GamesQuery>, QueryRejection>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let Query(query) = query.map_err(|_| ApiError::BadQuery)?;
    let library = query
        .library
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let search = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);

    let (etag, body) = {
        let catalog = state.read_catalog();
        let etag = HeaderValue::from_str(&catalog.etag).map_err(|_| ApiError::Internal)?;
        let body = if etag_matches(&headers, &catalog.etag) {
            None
        } else {
            let games: Vec<_> = catalog
                .games
                .iter()
                .filter(|game| library.is_none_or(|library| game.library_id == library))
                .filter(|game| {
                    search.as_ref().is_none_or(|q| {
                        game.title.to_lowercase().contains(q)
                            || game.folder_name.to_lowercase().contains(q)
                            || game
                                .steam
                                .tags
                                .iter()
                                .any(|tag| tag.to_lowercase().contains(q))
                    })
                })
                .map(|game| {
                    json!({
                        "id": game.id,
                        "library_id": game.library_id,
                        "folder_name": game.folder_name,
                        "title": game.title,
                        "version": game.version,
                        "size_bytes": game.size_bytes,
                        "file_count": game.file_count,
                        "has_metadata": game.has_metadata,
                        "tags": game.steam.tags,
                        "assets": asset_urls(game),
                    })
                })
                .collect();
            Some(json!({"games": games}))
        };
        (etag, body)
    };

    let mut response = match body {
        Some(body) => json_response(body),
        None => StatusCode::NOT_MODIFIED.into_response(),
    };
    response.headers_mut().insert(header::ETAG, etag);
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Ok(response)
}

fn etag_matches(headers: &HeaderMap, etag: &str) -> bool {
    headers.get_all(header::IF_NONE_MATCH).iter().any(|value| {
        // Commas can appear inside the quoted opaque tag.
        let mut quoted = false;
        value
            .as_bytes()
            .split(|&byte| {
                if byte == b'"' {
                    quoted = !quoted;
                }
                byte == b',' && !quoted
            })
            .any(|tag| {
                let tag = tag.trim_ascii();
                tag == b"*" || tag.strip_prefix(b"W/").unwrap_or(tag) == etag.as_bytes()
            })
    })
}

fn asset_urls(game: &GameRecord) -> BTreeMap<&'static str, String> {
    game.assets
        .keys()
        .map(|slot| {
            let name = slot.as_str();
            (name, format!("/api/v1/games/{}/assets/{name}", game.id))
        })
        .collect()
}

const GAME_NOT_FOUND: ApiError = ApiError::NotFound("game not found");
const ASSET_NOT_FOUND: ApiError = ApiError::NotFound("asset not found");
const DIRECTORY_NOT_FOUND: ApiError = ApiError::NotFound("game directory not found");

async fn get_game(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| GAME_NOT_FOUND)?;
    let body = {
        let catalog = state.read_catalog();
        let game = catalog.get_game(&id).ok_or(GAME_NOT_FOUND)?;
        json!({
            "id": game.id,
            "library_id": game.library_id,
            "folder_name": game.folder_name,
            "source_kind": game.source_kind,
            "has_metadata": game.has_metadata,
            "title": game.title,
            "sort_title": game.sort_title,
            "version": game.version,
            "summary": game.summary,
            "size_bytes": game.size_bytes,
            "file_count": game.file_count,
            "download_url": format!("/api/v1/games/{}/download", game.id),
            "launch": game.launch,
            "steam": game.steam,
            "external_ids": game.external_ids,
            "assets": asset_urls(game),
        })
    };
    Ok(json_response(body))
}

async fn get_asset(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
    request: Request,
) -> Result<Response, ApiError> {
    let Path((id, slot)) = path.map_err(|_| ASSET_NOT_FOUND)?;
    let slot = AssetSlot::parse(&slot).ok_or(ASSET_NOT_FOUND)?;
    let path = state
        .read_catalog()
        .get_game(&id)
        .and_then(|game| game.assets.get(&slot).cloned())
        .ok_or(ASSET_NOT_FOUND)?;
    if !tokio::fs::symlink_metadata(&path)
        .await
        .is_ok_and(|meta| meta.is_file())
    {
        return Err(ASSET_NOT_FOUND);
    }

    let response = ServeFile::new(path)
        .oneshot(request)
        .await
        .unwrap_or_else(|never| match never {});
    if response.status() == StatusCode::NOT_FOUND {
        return Err(ASSET_NOT_FOUND);
    }
    let mut response = response.into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=300"),
    );
    Ok(response)
}

async fn download_game(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    download_with_limits(state, path, ZipLimits::STANDARD).await
}

async fn download_with_limits(
    state: AppState,
    path: Result<Path<String>, PathRejection>,
    limits: ZipLimits,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| GAME_NOT_FOUND)?;
    let (folder_name, root) = {
        let catalog = state.read_catalog();
        let game = catalog.get_game(&id).ok_or(GAME_NOT_FOUND)?;
        (game.folder_name.clone(), game.root_path.clone())
    };
    let (root, directory) = tokio::task::spawn_blocking(move || {
        let root = std::path::absolute(root)?;
        let parent = root.parent().expect("indexed game root has a parent");
        let name = root.file_name().expect("indexed game root has a name");
        let canonical = parent.canonicalize()?.join(name);
        if !fs::symlink_metadata(&canonical)?.is_dir() || canonical.canonicalize()? != canonical {
            return Err(io::Error::other("game root is not a directory"));
        }
        let directory = fs::read_dir(&canonical)?;
        Ok::<_, io::Error>((canonical, directory))
    })
    .await
    .map_err(|_| ApiError::Internal)?
    .map_err(|_| DIRECTORY_NOT_FOUND)?;
    let disposition = content_disposition(&id, &folder_name)?;
    let (sender, receiver) = mpsc::channel::<Result<Bytes, io::Error>>(8);
    tokio::task::spawn_blocking(move || {
        let output = ChannelWriter(&sender);
        let mut zip = StreamingZipWriter::new(output, limits);
        let result = zip
            .write_directory(&root, directory)
            .and_then(|()| zip.finish());
        if let Err(error) = result {
            drop(zip.output.into_parts());
            if !sender.is_closed() {
                tracing::warn!(item_id = %id, %error, "game ZIP download failed");
                let _ = sender.blocking_send(Err(error));
            }
        }
    });

    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/zip"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
            (header::CONTENT_DISPOSITION, disposition),
        ],
        Body::new(ChannelBody(receiver)),
    )
        .into_response())
}

fn content_disposition(id: &str, folder_name: &str) -> Result<HeaderValue, ApiError> {
    use std::fmt::Write as _;

    let ascii: String = folder_name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let fallback = if ascii.trim_matches('_').is_empty() {
        id
    } else {
        &ascii
    };
    let mut value = format!("attachment; filename=\"{fallback}.zip\"; filename*=UTF-8''");
    for byte in folder_name.bytes() {
        if byte.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&byte) {
            value.push(char::from(byte));
        } else {
            write!(value, "%{byte:02X}").expect("writing to a String cannot fail");
        }
    }
    value.push_str(".zip");
    HeaderValue::from_str(&value).map_err(|_| ApiError::Internal)
}

type ZipChunk = Result<Bytes, io::Error>;

struct ChannelBody(mpsc::Receiver<ZipChunk>);

impl http_body::Body for ChannelBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        self.0
            .poll_recv(cx)
            .map(|chunk| chunk.map(|result| result.map(Frame::data)))
    }
}

struct ChannelWriter<'a>(&'a mpsc::Sender<ZipChunk>);

impl Write for ChannelWriter<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0
            .blocking_send(Ok(Bytes::copy_from_slice(data)))
            .map_err(|_| {
                io::Error::new(io::ErrorKind::BrokenPipe, "download client disconnected")
            })?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
const CHUNK_SIZE: usize = 64 * 1024;
const UTF8_FLAG: u16 = 0x0800;
const DESCRIPTOR_FLAG: u16 = 0x0008;

#[derive(Clone, Copy)]
struct ZipLimits {
    size: u64,
    entries: u64,
}

impl ZipLimits {
    const STANDARD: Self = Self {
        size: u32::MAX as u64,
        entries: u16::MAX as u64,
    };
}

struct ZipEntry {
    name: String,
    flags: u16,
    crc: u32,
    size: u64,
    offset: u64,
    zip64_descriptor: bool,
}

struct StreamingZipWriter<'a> {
    output: BufWriter<ChannelWriter<'a>>,
    entries: Vec<ZipEntry>,
    offset: u64,
    limits: ZipLimits,
}

impl<'a> StreamingZipWriter<'a> {
    fn new(output: ChannelWriter<'a>, limits: ZipLimits) -> Self {
        Self {
            output: BufWriter::with_capacity(CHUNK_SIZE, output),
            entries: Vec::new(),
            offset: 0,
            limits,
        }
    }

    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.output.write_all(data)?;
        self.offset += data.len() as u64;
        Ok(())
    }

    fn write_directory(&mut self, root: &FsPath, directory: fs::ReadDir) -> io::Result<()> {
        struct Directory {
            name: String,
            entries: std::vec::IntoIter<fs::DirEntry>,
            start_offset: u64,
        }

        let mut stack = vec![Directory {
            name: String::new(),
            entries: sorted_entries(directory)?,
            start_offset: self.offset,
        }];
        let mut buffer = vec![0; CHUNK_SIZE];
        while let Some(directory) = stack.last_mut() {
            if self.output.get_ref().0.is_closed() {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "download client disconnected",
                ));
            }
            let Some(entry) = directory.entries.next() else {
                let directory = stack.pop().expect("current directory exists");
                if !directory.name.is_empty() && directory.start_offset == self.offset {
                    self.write_entry(directory.name, None, &mut buffer)?;
                }
                continue;
            };

            let path = entry.path();
            let meta = fs::symlink_metadata(&path)?;
            if !meta.is_dir() && !meta.is_file() {
                continue;
            }
            // Canonical paths detect redirected ancestors as well as links at the leaf.
            let canonical = path.canonicalize()?;
            if canonical != path || !canonical.starts_with(root) {
                return Err(io::Error::other("game entry path changed during download"));
            }
            let component = entry.file_name();
            let component = component
                .to_str()
                .filter(|part| {
                    !part.contains(['\\', ':'])
                        && matches!(
                            FsPath::new(part).components().next(),
                            Some(Component::Normal(_))
                        )
                })
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "invalid ZIP path component")
                })?;
            let mut name = format!("{}{component}", directory.name);
            if meta.is_dir() {
                name.push('/');
                stack.push(Directory {
                    name,
                    entries: sorted_entries(fs::read_dir(&path)?)?,
                    start_offset: self.offset,
                });
            } else {
                let file = File::open(&path)?;
                self.write_entry(name, Some(file), &mut buffer)?;
            }
        }
        Ok(())
    }

    fn write_entry(
        &mut self,
        name: String,
        file: Option<File>,
        buffer: &mut [u8],
    ) -> io::Result<()> {
        let name_len = u16::try_from(name.len()).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "ZIP entry name is too long")
        })?;
        let mut entry = ZipEntry {
            name,
            flags: UTF8_FLAG,
            crc: 0,
            size: 0,
            offset: self.offset,
            zip64_descriptor: false,
        };
        if let Some(file) = &file {
            let metadata = file.metadata()?;
            if !metadata.is_file() {
                return Err(io::Error::other("game file changed during download"));
            }
            entry.flags |= DESCRIPTOR_FLAG;
            entry.zip64_descriptor = metadata.len() >= self.limits.size;
        }

        let mut local = Vec::with_capacity(50);
        local.put_u32_le(0x0403_4b50);
        local.put_u16_le(if entry.zip64_descriptor { 45 } else { 20 });
        local.put_u16_le(entry.flags);
        local.put_u16_le(0); // Store
        local.put_u16_le(0); // DOS time
        local.put_u16_le(33); // 1980-01-01
        local.put_u32_le(0);
        let size_marker = if entry.zip64_descriptor { u32::MAX } else { 0 };
        local.put_u32_le(size_marker);
        local.put_u32_le(size_marker);
        local.put_u16_le(name_len);
        local.put_u16_le(if entry.zip64_descriptor { 20 } else { 0 });
        self.write(&local)?;
        self.write(entry.name.as_bytes())?;

        if let Some(mut file) = file {
            if entry.zip64_descriptor {
                local.clear();
                local.put_u16_le(1);
                local.put_u16_le(16);
                local.put_u64_le(0);
                local.put_u64_le(0);
                self.write(&local)?;
            }

            let mut crc = crc32fast::Hasher::new();
            loop {
                let read = file.read(buffer)?;
                if read == 0 {
                    break;
                }
                entry.size += read as u64;
                if !entry.zip64_descriptor && entry.size >= ZipLimits::STANDARD.size {
                    return Err(io::Error::other(
                        "game file grew beyond the ZIP32 size limit",
                    ));
                }
                let data = &buffer[..read];
                crc.update(data);
                self.write(data)?;
            }
            entry.crc = crc.finalize();

            local.clear();
            local.put_u32_le(0x0807_4b50);
            local.put_u32_le(entry.crc);
            if entry.zip64_descriptor {
                local.put_u64_le(entry.size);
                local.put_u64_le(entry.size);
            } else {
                local.put_u32_le(entry.size as u32);
                local.put_u32_le(entry.size as u32);
            }
            self.write(&local)?;
        }

        self.entries.push(entry);
        Ok(())
    }

    fn finish(&mut self) -> io::Result<()> {
        let cd_offset = self.offset;
        let entries = std::mem::take(&mut self.entries);
        let entry_count = entries.len() as u64;
        let mut header = Vec::with_capacity(74);
        for entry in entries {
            let size64 = entry.zip64_descriptor || entry.size >= self.limits.size;
            let offset64 = entry.offset >= self.limits.size;
            let extra_data_len = u16::from(size64) * 16 + u16::from(offset64) * 8;
            let version = if extra_data_len == 0 { 20 } else { 45 };
            let size = if size64 { u32::MAX } else { entry.size as u32 };
            let offset = if offset64 {
                u32::MAX
            } else {
                entry.offset as u32
            };
            let attributes = if entry.name.ends_with('/') {
                (0o40755 << 16) | 0x10
            } else {
                0o100644 << 16
            };

            header.clear();
            header.put_u32_le(0x0201_4b50);
            header.put_u16_le(0x0300 | version); // Unix creator for external attributes.
            header.put_u16_le(version);
            header.put_u16_le(entry.flags);
            header.put_u16_le(0);
            header.put_u16_le(0);
            header.put_u16_le(33);
            header.put_u32_le(entry.crc);
            header.put_u32_le(size);
            header.put_u32_le(size);
            header.put_u16_le(entry.name.len() as u16);
            header.put_u16_le(if extra_data_len == 0 {
                0
            } else {
                extra_data_len + 4
            });
            header.put_u16_le(0); // Comment length
            header.put_u16_le(0); // Disk number
            header.put_u16_le(0); // Internal attributes
            header.put_u32_le(attributes);
            header.put_u32_le(offset);
            self.write(&header)?;
            self.write(entry.name.as_bytes())?;

            if extra_data_len != 0 {
                header.clear();
                header.put_u16_le(1);
                header.put_u16_le(extra_data_len);
                if size64 {
                    header.put_u64_le(entry.size);
                    header.put_u64_le(entry.size);
                }
                if offset64 {
                    header.put_u64_le(entry.offset);
                }
                self.write(&header)?;
            }
        }

        let cd_size = self.offset - cd_offset;
        let count64 = entry_count >= self.limits.entries;
        let cd_size64 = cd_size >= self.limits.size;
        let cd_offset64 = cd_offset >= self.limits.size;
        header.clear();
        if count64 || cd_size64 || cd_offset64 {
            let zip64_eocd_offset = self.offset;
            header.put_u32_le(0x0606_4b50);
            header.put_u64_le(44);
            header.put_u16_le(0x032d);
            header.put_u16_le(45);
            header.put_u32_le(0);
            header.put_u32_le(0);
            header.put_u64_le(entry_count);
            header.put_u64_le(entry_count);
            header.put_u64_le(cd_size);
            header.put_u64_le(cd_offset);

            header.put_u32_le(0x0706_4b50);
            header.put_u32_le(0);
            header.put_u64_le(zip64_eocd_offset);
            header.put_u32_le(1);
            self.write(&header)?;
            header.clear();
        }

        header.put_u32_le(0x0605_4b50);
        header.put_u16_le(0);
        header.put_u16_le(0);
        let count = if count64 {
            u16::MAX
        } else {
            entry_count as u16
        };
        header.put_u16_le(count);
        header.put_u16_le(count);
        header.put_u32_le(if cd_size64 { u32::MAX } else { cd_size as u32 });
        header.put_u32_le(if cd_offset64 {
            u32::MAX
        } else {
            cd_offset as u32
        });
        header.put_u16_le(0);
        self.write(&header)?;
        self.output.flush()
    }
}

fn sorted_entries(directory: fs::ReadDir) -> io::Result<std::vec::IntoIter<fs::DirEntry>> {
    let mut entries = directory.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_cached_key(fs::DirEntry::file_name);
    Ok(entries.into_iter())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::path::PathBuf;

    use crate::catalog::{compute_item_id, scan};
    use crate::config::LibraryConfig;
    use axum::body::to_bytes;
    use tempfile::TempDir;
    use zip::{CompressionMethod, ZipArchive};

    const GAMES: &str = "/api/v1/games";
    const IMAGE: &[u8] = b"\x89PNG\r\n\x1a\nfixture";

    struct Fixture {
        temp: TempDir,
        root: PathBuf,
        cover: PathBuf,
        id: String,
        state: AppState,
    }

    impl Fixture {
        fn new(folder_name: &str) -> Self {
            let temp = tempfile::tempdir().unwrap();
            let pc = temp.path().join("pc");
            let root = mkdir(&pc, folder_name);
            let broken = mkdir(&pc, "Broken");
            let indie = mkdir(temp.path(), "indie");
            mkdir(&indie, "Ridge");
            let offline = temp.path().join("offline");
            let data = temp.path().join("data");

            let id = compute_item_id("pc", &root);
            let meta = mkdir(&data.join("meta"), &id);
            fs::write(
                meta.join("meta.json"),
                r#"{
                    "schema_version": 1,
                    "title": "Night Lake",
                    "sort_title": "A Lake",
                    "version": "1.0",
                    "summary": "A game",
                    "launch": {"exe": "bin/run.exe", "working_dir": "bin"},
                    "steam": {"tags": ["Deck Verified"], "proton": {"tool": "proton_experimental"}},
                    "external_ids": {"steam": "42"}
                }"#,
            )
            .unwrap();
            let cover = mkdir(&meta, "assets").join("cover_p.png");
            fs::write(&cover, IMAGE).unwrap();
            let broken_meta = mkdir(&data.join("meta"), &compute_item_id("pc", &broken));
            fs::write(broken_meta.join("meta.json"), b"{broken").unwrap();

            let catalog = scan(
                &[library("pc", &[pc, offline]), library("indie", &[indie])],
                &data,
            );
            let state = AppState {
                catalog: Arc::new(RwLock::new(catalog)),
            };
            Self {
                temp,
                root,
                cover,
                id,
                state,
            }
        }

        fn router(&self) -> Router {
            api_router(self.state.clone())
        }

        fn url(&self, suffix: &str) -> String {
            format!("{GAMES}/{}{suffix}", self.id)
        }
    }

    fn mkdir(parent: &FsPath, name: &str) -> PathBuf {
        let path = parent.join(name);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn library(id: &str, paths: &[PathBuf]) -> LibraryConfig {
        LibraryConfig {
            id: id.into(),
            name: format!("库 {id}"),
            paths: paths.to_vec(),
        }
    }

    async fn get(router: Router, url: &str) -> Response {
        router
            .oneshot(Request::get(url).body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    async fn body_bytes(response: Response) -> Bytes {
        to_bytes(response.into_body(), 2 * 1024 * 1024)
            .await
            .unwrap()
    }

    async fn json_body(response: Response, status: StatusCode) -> Value {
        assert_eq!(response.status(), status);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/json; charset=utf-8"
        );
        serde_json::from_slice(&body_bytes(response).await).unwrap()
    }

    async fn assert_not_found(response: Response) {
        let body = json_body(response, StatusCode::NOT_FOUND).await;
        let error = &body["error"];
        assert_eq!(error["code"], "NOT_FOUND");
        assert!(!error["message"].as_str().unwrap().is_empty());
        assert_eq!(error.as_object().unwrap().len(), 2);
        assert_eq!(body.as_object().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn r1_lists_libraries_in_config_order() {
        let fixture = Fixture::new("Moon Folder");
        let response = get(fixture.router(), "/api/v1/libraries").await;
        assert_eq!(
            json_body(response, StatusCode::OK).await,
            json!({"libraries": [
                {"id": "pc", "name": "库 pc", "game_count": 2, "path_count": 2, "error_count": 2},
                {"id": "indie", "name": "库 indie", "game_count": 1, "path_count": 1, "error_count": 0},
            ]})
        );
    }

    #[tokio::test]
    async fn r2_reports_scan_state_and_errors() {
        let fixture = Fixture::new("Moon Folder");
        let response = get(fixture.router(), "/api/v1/health").await;
        let body = json_body(response, StatusCode::OK).await;
        let catalog = fixture.state.read_catalog();
        assert_eq!(body["status"], "ok");
        assert_eq!(body["library_count"], 2);
        assert_eq!(body["game_count"], 3);
        assert_eq!(body["scanned_at"], catalog.scanned_at);
        assert_eq!(body["etag"], catalog.etag);
        let errors = body["scan_errors"].as_array().unwrap();
        assert_eq!(errors.len(), 2);
        assert!(errors.iter().any(|e| e["library_id"] == "pc"
            && e["path"].as_str().unwrap().ends_with("offline")
            && e["item_id"].is_null()));
        assert!(errors.iter().any(|e| e["library_id"] == "pc"
            && e["path"].as_str().unwrap().ends_with("meta.json")
            && e["item_id"].is_string()));
        for error in errors {
            assert!(!error["reason"].as_str().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn r3_filters_games_and_only_exposes_public_fields() {
        let fixture = Fixture::new("Moon Folder");
        for (query, titles) in [
            ("", &["Night Lake", "Broken", "Ridge"][..]),
            ("?library=pc", &["Night Lake", "Broken"]),
            ("?library=%20indie%20", &["Ridge"]),
            ("?q=nIgHt", &["Night Lake"]),
            ("?q=moOn%20fOlD", &["Night Lake"]),
            ("?q=DECK%20vER", &["Night Lake"]),
            ("?library=pc&q=%20DECK%20", &["Night Lake"]),
            ("?library=indie&q=deck", &[]),
            ("?library=unknown", &[]),
            ("?library=%20&q=%20", &["Night Lake", "Broken", "Ridge"]),
        ] {
            let response = get(fixture.router(), &format!("{GAMES}{query}")).await;
            let body = json_body(response, StatusCode::OK).await;
            let games = body["games"].as_array().unwrap();
            let actual: Vec<_> = games
                .iter()
                .map(|game| game["title"].as_str().unwrap())
                .collect();
            assert_eq!(actual, titles, "{query}");
            if actual.first() == Some(&"Night Lake") {
                assert_eq!(
                    games[0],
                    json!({
                        "id": fixture.id, "library_id": "pc", "folder_name": "Moon Folder",
                        "title": "Night Lake", "version": "1.0", "size_bytes": 0, "file_count": 0,
                        "has_metadata": true, "tags": ["Deck Verified"],
                        "assets": {"cover_p": fixture.url("/assets/cover_p")},
                    })
                );
            }
        }
        let response = get(fixture.router(), &format!("{GAMES}?q=a&q=b")).await;
        assert_eq!(
            json_body(response, StatusCode::BAD_REQUEST).await["error"]["code"],
            "BAD_REQUEST"
        );
    }

    #[tokio::test]
    async fn r4_negotiates_etag_and_preserves_cache_headers() {
        let fixture = Fixture::new("Moon Folder");
        let initial = get(fixture.router(), GAMES).await;
        assert_eq!(initial.status(), StatusCode::OK);
        assert_eq!(initial.headers()[header::CACHE_CONTROL], "no-cache");
        let etag = initial.headers()[header::ETAG].to_str().unwrap();
        assert_eq!(etag, fixture.state.read_catalog().etag);

        for (values, status) in [
            (vec![etag.to_owned()], StatusCode::NOT_MODIFIED),
            (vec![format!("W/{etag}")], StatusCode::NOT_MODIFIED),
            (
                vec![format!("\"old,tag\", W/{etag}, \"older\"")],
                StatusCode::NOT_MODIFIED,
            ),
            (
                vec!["\"old\"".to_owned(), etag.to_owned()],
                StatusCode::NOT_MODIFIED,
            ),
            (vec!["*".to_owned()], StatusCode::NOT_MODIFIED),
            (vec!["W/\"*,old\"".to_owned()], StatusCode::OK),
        ] {
            let mut request = Request::get(format!("{GAMES}?library=indie"))
                .body(Body::empty())
                .unwrap();
            for value in values {
                request
                    .headers_mut()
                    .append(header::IF_NONE_MATCH, value.parse().unwrap());
            }
            let response = fixture.router().oneshot(request).await.unwrap();
            assert_eq!(response.status(), status);
            assert_eq!(response.headers()[header::ETAG], etag);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-cache");
            if status == StatusCode::NOT_MODIFIED {
                assert!(body_bytes(response).await.is_empty());
            } else {
                assert_eq!(
                    json_body(response, status).await["games"][0]["title"],
                    "Ridge"
                );
            }
        }
    }

    #[tokio::test]
    async fn r5_returns_complete_game_detail_or_json_404() {
        let fixture = Fixture::new("Moon Folder");
        let response = get(fixture.router(), &fixture.url("")).await;
        assert_eq!(
            json_body(response, StatusCode::OK).await,
            json!({
                "id": fixture.id, "library_id": "pc", "folder_name": "Moon Folder",
                "source_kind": "directory", "has_metadata": true, "title": "Night Lake",
                "sort_title": "A Lake", "version": "1.0", "summary": "A game",
                "size_bytes": 0, "file_count": 0, "download_url": fixture.url("/download"),
                "launch": {"exe": "bin/run.exe", "args": "", "working_dir": "bin"},
                "steam": {
                    "tags": ["Deck Verified"],
                    "proton": {"tool": "proton_experimental", "env": {}, "launch_options": ""},
                },
                "external_ids": {"steam": "42"},
                "assets": {"cover_p": fixture.url("/assets/cover_p")},
            })
        );
        assert_not_found(get(fixture.router(), "/api/v1/games/missing").await).await;
    }

    #[tokio::test]
    async fn r6_serves_asset_bytes_and_range_with_cache_headers() {
        let fixture = Fixture::new("Moon Folder");
        let url = fixture.url("/assets/cover_p");
        let response = get(fixture.router(), &url).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "public, max-age=300"
        );
        assert_eq!(
            response.headers()[header::CONTENT_LENGTH],
            IMAGE.len().to_string()
        );
        assert!(response.headers().contains_key(header::LAST_MODIFIED));
        assert_eq!(body_bytes(response).await.as_ref(), IMAGE);

        let request = Request::get(url)
            .header(header::RANGE, "bytes=0-3")
            .body(Body::empty())
            .unwrap();
        let response = fixture.router().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "public, max-age=300"
        );
        assert_eq!(body_bytes(response).await.as_ref(), &IMAGE[..4]);
    }

    #[tokio::test]
    async fn r7_rejects_invalid_missing_and_non_file_assets() {
        let fixture = Fixture::new("Moon Folder");
        for url in [
            fixture.url("/assets/not_a_slot"),
            fixture.url("/assets/%FF"),
            fixture.url("/assets/hero"),
            "/api/v1/games/missing/assets/cover_p".to_owned(),
        ] {
            assert_not_found(get(fixture.router(), &url).await).await;
        }
        let url = fixture.url("/assets/cover_p");
        fs::remove_file(&fixture.cover).unwrap();
        assert_not_found(get(fixture.router(), &url).await).await;
        fs::create_dir(&fixture.cover).unwrap();
        assert_not_found(get(fixture.router(), &url).await).await;
    }

    fn assert_archive(bytes: &[u8], expected: &[(&str, &[u8])]) {
        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        assert_eq!(archive.len(), expected.len());
        for (index, &(name, content)) in expected.iter().enumerate() {
            let mut entry = archive.by_index(index).unwrap();
            assert_eq!(entry.name(), name);
            assert_eq!(entry.is_dir(), name.ends_with('/'));
            assert_eq!(entry.compression(), CompressionMethod::Stored);
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            assert_eq!(bytes, content, "{name}");
        }
    }

    async fn archive_bytes(response: Response) -> Bytes {
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "application/zip");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert!(!response.headers().contains_key(header::CONTENT_LENGTH));

        let mut body = response.into_body();
        let mut bytes = Vec::new();
        while let Some(frame) =
            std::future::poll_fn(|cx| http_body::Body::poll_frame(Pin::new(&mut body), cx)).await
        {
            let chunk = frame.unwrap().into_data().unwrap();
            assert!(chunk.len() <= CHUNK_SIZE);
            bytes.extend_from_slice(&chunk);
        }
        Bytes::from(bytes)
    }

    #[tokio::test]
    async fn d1_streams_ordered_store_archive_with_nested_and_empty_directories() {
        let fixture = Fixture::new("月光 Game");
        let bin = mkdir(&fixture.root, "bin");
        let empty = mkdir(&fixture.root, "empty");
        mkdir(&empty, "nested");
        let large: Vec<_> = (0..CHUNK_SIZE * 2 + 117).map(|i| (i % 251) as u8).collect();
        fs::write(fixture.root.join("z-last.txt"), b"last").unwrap();
        fs::write(bin.join("数据.bin"), &large).unwrap();
        fs::write(bin.join("first.exe"), b"\x00\x80\xff").unwrap();
        fs::write(fixture.root.join("a-first.txt"), b"first").unwrap();
        fs::write(fixture.root.join("zero.dat"), b"").unwrap();

        let response = get(fixture.router(), &fixture.url("/download")).await;
        assert_eq!(
            response.headers()[header::CONTENT_DISPOSITION],
            "attachment; filename=\"___Game.zip\"; filename*=UTF-8''%E6%9C%88%E5%85%89%20Game.zip"
        );
        let bytes = archive_bytes(response).await;
        assert_archive(
            &bytes,
            &[
                ("a-first.txt", b"first"),
                ("bin/first.exe", b"\x00\x80\xff"),
                ("bin/数据.bin", &large),
                ("empty/nested/", b""),
                ("z-last.txt", b"last"),
                ("zero.dat", b""),
            ],
        );
        assert_eq!(&bytes[4..6], &20u16.to_le_bytes());
        assert_eq!(&bytes[6..8], &0x0808u16.to_le_bytes());
        let descriptor = 30 + "a-first.txt".len() + b"first".len();
        assert_eq!(
            &bytes[descriptor..descriptor + 4],
            &0x0807_4b50u32.to_le_bytes()
        );
        assert_eq!(
            &bytes[descriptor + 16..descriptor + 20],
            &0x0403_4b50u32.to_le_bytes()
        );
    }

    #[tokio::test]
    async fn d2_streams_valid_empty_archive() {
        let fixture = Fixture::new("Empty");
        let response = get(fixture.router(), &fixture.url("/download")).await;
        let bytes = archive_bytes(response).await;
        assert_eq!(bytes.len(), 22);
        assert_archive(&bytes, &[]);
    }

    #[tokio::test]
    async fn d3_returns_json_404_for_missing_game_or_removed_directory() {
        let fixture = Fixture::new("Missing");
        assert_not_found(get(fixture.router(), "/api/v1/games/missing/download").await).await;
        fs::remove_dir(&fixture.root).unwrap();
        assert_not_found(get(fixture.router(), &fixture.url("/download")).await).await;
        fs::write(&fixture.root, b"replacement file").unwrap();
        assert_not_found(get(fixture.router(), &fixture.url("/download")).await).await;
    }

    #[tokio::test]
    async fn d4_skips_symlinks_and_rejects_symlink_root() {
        #[cfg(unix)]
        use std::os::unix::fs::{symlink as symlink_dir, symlink as symlink_file};
        #[cfg(windows)]
        use std::os::windows::fs::{symlink_dir, symlink_file};

        let fixture = Fixture::new("Links");
        let outside = mkdir(fixture.temp.path(), "outside");
        let secret = outside.join("secret.txt");
        fs::write(&secret, b"outside content").unwrap();
        fs::write(fixture.root.join("valid.txt"), b"inside content").unwrap();

        let links = [
            symlink_file(&secret, fixture.root.join("linked.txt")),
            symlink_dir(&outside, fixture.root.join("linked_dir")),
            symlink_dir(&fixture.root, fixture.root.join("cycle")),
        ];
        let mut skipped = false;
        for result in links {
            if let Err(error) = result {
                if cfg!(windows)
                    && (error.raw_os_error() == Some(1314)
                        || error.kind() == io::ErrorKind::PermissionDenied)
                {
                    eprintln!("skipping symlink assertions requiring Windows privileges: {error}");
                    skipped = true;
                } else {
                    panic!("could not create symlink: {error}");
                }
            }
        }
        let url = fixture.url("/download");
        let bytes = archive_bytes(get(fixture.router(), &url).await).await;
        assert_archive(&bytes, &[("valid.txt", b"inside content")]);
        if !skipped {
            let moved = fixture.temp.path().join("moved");
            fs::rename(&fixture.root, moved).unwrap();
            symlink_dir(&outside, &fixture.root).unwrap();
            assert_not_found(get(fixture.router(), &url).await).await;

            fs::remove_file(&fixture.cover).unwrap();
            symlink_file(&secret, &fixture.cover).unwrap();
            assert_not_found(get(fixture.router(), &fixture.url("/assets/cover_p")).await).await;
        }
    }

    #[tokio::test]
    async fn d5_streams_zip64_sizes_counts_and_offsets_with_low_thresholds() {
        use axum::extract::rejection::PathRejection;

        let fixture = Fixture::new("Zip64");
        let contents = [b'x'; 70];
        fs::write(fixture.root.join("a.bin"), contents).unwrap();
        mkdir(&fixture.root, "empty");
        fs::write(fixture.root.join("z.txt"), b"small").unwrap();

        let router = Router::new()
            .route(
                "/api/v1/games/{id}/download",
                axum::routing::get(
                    |State(state): State<AppState>, path: Result<Path<String>, PathRejection>| {
                        download_with_limits(
                            state,
                            path,
                            ZipLimits {
                                size: 64,
                                entries: 2,
                            },
                        )
                    },
                ),
            )
            .with_state(fixture.state.clone());
        let bytes = archive_bytes(get(router, &fixture.url("/download")).await).await;
        assert_archive(
            &bytes,
            &[("a.bin", &contents), ("empty/", b""), ("z.txt", b"small")],
        );

        let local_extra = 30 + "a.bin".len();
        assert_eq!(&bytes[4..6], &45u16.to_le_bytes());
        assert_eq!(&bytes[18..26], &[0xff; 8]);
        assert_eq!(&bytes[28..30], &20u16.to_le_bytes());
        assert_eq!(&bytes[local_extra..local_extra + 4], &[1, 0, 16, 0]);
        assert_eq!(&bytes[local_extra + 4..local_extra + 20], &[0; 16]);
        let descriptor = local_extra + 20 + contents.len();
        assert_eq!(
            &bytes[descriptor..descriptor + 4],
            &0x0807_4b50u32.to_le_bytes()
        );
        assert_eq!(
            &bytes[descriptor + 4..descriptor + 8],
            &crc32fast::hash(&contents).to_le_bytes()
        );
        assert_eq!(
            &bytes[descriptor + 8..descriptor + 16],
            &70u64.to_le_bytes()
        );
        assert_eq!(
            &bytes[descriptor + 16..descriptor + 24],
            &70u64.to_le_bytes()
        );

        let eocd = bytes.len() - 22;
        let locator = eocd - 20;
        let zip64_eocd = locator - 56;
        assert_eq!(
            &bytes[zip64_eocd..zip64_eocd + 4],
            &0x0606_4b50u32.to_le_bytes()
        );
        assert_eq!(
            &bytes[zip64_eocd + 32..zip64_eocd + 40],
            &3u64.to_le_bytes()
        );
        let cd_offset =
            u64::from_le_bytes(bytes[zip64_eocd + 48..locator].try_into().unwrap()) as usize;
        let second = cd_offset + 46 + "a.bin".len() + 20;
        assert_eq!(&bytes[second..second + 4], &0x0201_4b50u32.to_le_bytes());
        assert_eq!(&bytes[second + 42..second + 46], &[0xff; 4]);
        let offset_extra = second + 46 + "empty/".len();
        assert_eq!(&bytes[offset_extra..offset_extra + 4], &[1, 0, 8, 0]);
        assert_eq!(
            &bytes[offset_extra + 4..offset_extra + 12],
            &((descriptor + 24) as u64).to_le_bytes()
        );
        assert_eq!(&bytes[locator..locator + 4], &0x0706_4b50u32.to_le_bytes());
        assert_eq!(
            &bytes[locator + 8..locator + 16],
            &(zip64_eocd as u64).to_le_bytes()
        );
        assert_eq!(&bytes[eocd..eocd + 4], &0x0605_4b50u32.to_le_bytes());
        assert_eq!(&bytes[eocd + 8..eocd + 20], &[0xff; 12]);
    }

    #[tokio::test]
    async fn d6_encodes_special_download_names_and_pure_chinese_fallback() {
        let fixture = Fixture::new("Header Fixture");
        for (name, fallback, encoded) in [
            (
                "Game \"月\" 100%'",
                "Game_____100__",
                "Game%20%22%E6%9C%88%22%20100%25%27",
            ),
            ("中文", fixture.id.as_str(), "%E4%B8%AD%E6%96%87"),
        ] {
            // Windows forbids quotes in on-disk names. Inject the indexed display name.
            {
                let mut catalog = fixture.state.catalog.write().unwrap();
                let index = catalog.games_by_id[&fixture.id];
                catalog.games[index].folder_name = name.to_owned();
            }
            let response = get(fixture.router(), &fixture.url("/download")).await;
            assert_eq!(response.status(), StatusCode::OK);
            let disposition = response.headers()[header::CONTENT_DISPOSITION]
                .to_str()
                .unwrap();
            assert_eq!(
                disposition,
                format!("attachment; filename=\"{fallback}.zip\"; filename*=UTF-8''{encoded}.zip"),
            );
        }
    }
}
