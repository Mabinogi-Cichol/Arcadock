use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Component, Path as FsPath, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll};

use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use bytes::{BufMut, Bytes};
use http_body::Frame;
use serde::Serialize;
use tokio::sync::mpsc;
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::catalog::SourceKind;

#[derive(Debug)]
pub(crate) enum DistributionError {
    AssetNotFound,
    DirectoryNotFound,
    FileNotFound,
    Internal,
}

pub async fn serve_asset(path: PathBuf, request: Request) -> Result<Response, DistributionError> {
    if !tokio::fs::symlink_metadata(&path)
        .await
        .is_ok_and(|meta| meta.is_file())
    {
        return Err(DistributionError::AssetNotFound);
    }

    let response = ServeFile::new(path)
        .oneshot(request)
        .await
        .unwrap_or_else(|never| match never {});
    if response.status() == StatusCode::NOT_FOUND {
        return Err(DistributionError::AssetNotFound);
    }
    let mut response = response.into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=300"),
    );
    Ok(response)
}

fn canonical_game_root(root: &FsPath) -> io::Result<PathBuf> {
    let root = std::path::absolute(root)?;
    let parent = root.parent().expect("indexed game root has a parent");
    let name = root.file_name().expect("indexed game root has a name");
    let canonical = parent.canonicalize()?.join(name);
    if !fs::symlink_metadata(&canonical)?.is_dir() || canonical.canonicalize()? != canonical {
        return Err(io::Error::other("game root is not a directory"));
    }
    Ok(canonical)
}

fn canonical_game_file(path: &FsPath) -> io::Result<PathBuf> {
    let path = std::path::absolute(path)?;
    let metadata = fs::symlink_metadata(&path)?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(io::Error::other("game source is not a regular file"));
    }

    let canonical = path.canonicalize()?;
    let mut resolved = canonical.clone();
    for (child, parent) in path.ancestors().zip(path.ancestors().skip(1)) {
        let metadata = fs::symlink_metadata(parent)?;
        let canonical_parent = parent.canonicalize()?;
        let name = child
            .file_name()
            .ok_or_else(|| io::Error::other("invalid game file path"))?;
        if !metadata.is_dir()
            || metadata.file_type().is_symlink()
            || canonical_parent.join(name) != resolved
        {
            return Err(io::Error::other("game file path is redirected"));
        }
        resolved = canonical_parent;
    }
    Ok(canonical)
}

pub async fn download_file(
    id: String,
    file_path: PathBuf,
    download_name: String,
    source_kind: SourceKind,
    mut request: Request,
) -> Result<Response, DistributionError> {
    let canonical = tokio::task::spawn_blocking(move || canonical_game_file(&file_path))
        .await
        .map_err(|_| DistributionError::Internal)?
        .map_err(|_| DistributionError::FileNotFound)?;
    let file = ServeFile::new(canonical);
    if let Some(validator) = request.headers().get(header::IF_RANGE) {
        if request.headers().contains_key(header::RANGE) {
            // ServeFile has no If-Range support. Compare against its Last-Modified validator.
            let probe = Request::builder()
                .method(Method::HEAD)
                .body(Body::empty())
                .expect("fixed HEAD request parts");
            let probe = file
                .clone()
                .oneshot(probe)
                .await
                .unwrap_or_else(|never| match never {});
            if probe.headers().get(header::LAST_MODIFIED) != Some(validator) {
                request.headers_mut().remove(header::RANGE);
            }
        }
    }
    let response = file
        .oneshot(request)
        .await
        .unwrap_or_else(|never| match never {});
    if response.status() == StatusCode::NOT_FOUND {
        return Err(DistributionError::FileNotFound);
    }

    let mut response = response.into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(download_content_type(&download_name, source_kind)),
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        content_disposition(&id, &download_name, "")?,
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    headers.insert(header::VARY, HeaderValue::from_static("Cookie"));
    Ok(response)
}

fn download_content_type(name: &str, source_kind: SourceKind) -> &'static str {
    let name = name.to_ascii_lowercase();
    let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
    match extension.as_bytes() {
        b"zip" => "application/zip",
        b"7z" => "application/x-7z-compressed",
        _ if source_kind == SourceKind::Rom => "application/octet-stream",
        b"rar" => "application/vnd.rar",
        [b'r', first, second] if first.is_ascii_digit() && second.is_ascii_digit() => {
            "application/vnd.rar"
        }
        b"tar" => "application/x-tar",
        b"tgz" => "application/gzip",
        b"txz" => "application/x-xz",
        b"tzst" => "application/zstd",
        b"tbz2" => "application/x-bzip2",
        b"gz" if name.ends_with(".tar.gz") => "application/gzip",
        b"xz" if name.ends_with(".tar.xz") => "application/x-xz",
        b"zst" if name.ends_with(".tar.zst") => "application/zstd",
        b"bz2" if name.ends_with(".tar.bz2") => "application/x-bzip2",
        _ => "application/octet-stream",
    }
}

#[derive(Serialize)]
pub struct Executable {
    path: String,
    working_dir: String,
}

pub fn scan_executables(root: &FsPath) -> io::Result<Vec<Executable>> {
    const LIMIT: usize = 100;
    let root = canonical_game_root(root)?;
    let mut directories = vec![root.clone()];
    let mut candidates = std::collections::BinaryHeap::with_capacity(LIMIT + 1);
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(directory)? {
            let path = entry?.path();
            let metadata = fs::symlink_metadata(&path)?;
            if metadata.is_dir() {
                if path.canonicalize()? == path {
                    directories.push(path);
                }
            } else if metadata.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        ["exe", "bat", "cmd", "sh"]
                            .iter()
                            .any(|candidate| ext.eq_ignore_ascii_case(candidate))
                    })
                && path.canonicalize()? == path
            {
                let relative = path
                    .strip_prefix(&root)
                    .expect("entry belongs to game root");
                if let Some(name) = relative.to_str() {
                    #[cfg(windows)]
                    let name = name.replace('\\', "/");
                    #[cfg(not(windows))]
                    let name = name.to_owned();
                    candidates.push((relative.components().count(), name));
                    if candidates.len() > LIMIT {
                        candidates.pop();
                    }
                }
            }
        }
    }
    Ok(candidates
        .into_sorted_vec()
        .into_iter()
        .map(|(_, path)| Executable {
            working_dir: path
                .rsplit_once('/')
                .map_or("", |(parent, _)| parent)
                .to_owned(),
            path,
        })
        .collect())
}

pub(crate) async fn download(
    id: String,
    folder_name: String,
    root: PathBuf,
    limits: ZipLimits,
) -> Result<Response, DistributionError> {
    let (root, directory) = tokio::task::spawn_blocking(move || {
        let root = canonical_game_root(&root)?;
        let directory = fs::read_dir(&root)?;
        Ok::<_, io::Error>((root, directory))
    })
    .await
    .map_err(|_| DistributionError::Internal)?
    .map_err(|_| DistributionError::DirectoryNotFound)?;
    let disposition = content_disposition(&id, &folder_name, ".zip")?;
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

fn content_disposition(
    id: &str,
    name: &str,
    suffix: &str,
) -> Result<HeaderValue, DistributionError> {
    use std::fmt::Write as _;

    let ascii: String = name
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
    let mut value = format!("attachment; filename=\"{fallback}{suffix}\"; filename*=UTF-8''");
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&byte) {
            value.push(char::from(byte));
        } else {
            write!(value, "%{byte:02X}").expect("writing to a String cannot fail");
        }
    }
    value.push_str(suffix);
    HeaderValue::from_str(&value).map_err(|_| DistributionError::Internal)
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
pub(crate) const CHUNK_SIZE: usize = 64 * 1024;
const UTF8_FLAG: u16 = 0x0800;
const DESCRIPTOR_FLAG: u16 = 0x0008;

#[derive(Clone, Copy)]
pub(crate) struct ZipLimits {
    pub size: u64,
    pub entries: u64,
}

impl ZipLimits {
    pub const STANDARD: Self = Self {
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

    #[tokio::test]
    async fn rejects_linked_roots_and_excludes_entries_outside_the_game() {
        #[cfg(unix)]
        use std::os::unix::fs::symlink as symlink_dir;
        #[cfg(windows)]
        use std::os::windows::fs::symlink_dir;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("game");
        let outside = temp.path().join("outside");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(root.join("game.exe"), b"game").unwrap();
        fs::write(outside.join("outside.exe"), b"outside").unwrap();

        let (sender, _receiver) = mpsc::channel(1);
        let mut writer = StreamingZipWriter::new(ChannelWriter(&sender), ZipLimits::STANDARD);
        let outside_entries = fs::read_dir(outside.canonicalize().unwrap()).unwrap();
        let error = writer
            .write_directory(&root.canonicalize().unwrap(), outside_entries)
            .unwrap_err();
        assert_eq!(error.to_string(), "game entry path changed during download");

        let link = root.join("external");
        if let Err(error) = symlink_dir(&outside, &link) {
            #[cfg(windows)]
            if error.raw_os_error() == Some(1314) {
                eprintln!("skipping symlink fixture requiring Windows privileges: {error}");
                return;
            }
            panic!("could not create symlink: {error}");
        }

        assert!(matches!(
            download("game".into(), "External".into(), link, ZipLimits::STANDARD).await,
            Err(DistributionError::DirectoryNotFound)
        ));
        let executables = scan_executables(&root).unwrap();
        assert_eq!(executables.len(), 1);
        assert_eq!(executables[0].path, "game.exe");
        let response = download("game".into(), "Game".into(), root, ZipLimits::STANDARD)
            .await
            .unwrap();
        let bytes = axum::body::to_bytes(response.into_body(), CHUNK_SIZE)
            .await
            .unwrap();
        let mut archive = zip::ZipArchive::new(io::Cursor::new(bytes)).unwrap();
        assert_eq!(archive.len(), 1);
        assert_eq!(archive.by_index(0).unwrap().name(), "game.exe");
    }

    #[test]
    fn discovers_executables_by_depth_then_path_with_working_directories() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join("bin")).unwrap();
        for name in [
            "launcher.EXE",
            "play.sh",
            "bin/run.CmD",
            "bin/start.bat",
            "bin/readme.txt",
        ] {
            fs::write(root.join(name), b"").unwrap();
        }

        let entries = scan_executables(root).unwrap();
        assert_eq!(
            entries
                .iter()
                .map(|entry| (entry.path.as_str(), entry.working_dir.as_str()))
                .collect::<Vec<_>>(),
            [
                ("launcher.EXE", ""),
                ("play.sh", ""),
                ("bin/run.CmD", "bin"),
                ("bin/start.bat", "bin")
            ]
        );
    }

    #[tokio::test]
    async fn streams_readable_zip64_across_multiple_frames() {
        let temp = tempfile::tempdir().unwrap();
        let data = vec![b'g'; 2 * CHUNK_SIZE];
        fs::write(temp.path().join("a-game.bin"), &data).unwrap();
        fs::create_dir(temp.path().join("empty")).unwrap();
        let mut body = download(
            "game".into(),
            "Game".into(),
            temp.path().into(),
            ZipLimits {
                size: 64,
                entries: 2,
            },
        )
        .await
        .unwrap()
        .into_body();
        let mut bytes = Vec::new();
        let mut frames = 0;
        while let Some(frame) =
            std::future::poll_fn(|cx| http_body::Body::poll_frame(Pin::new(&mut body), cx)).await
        {
            let data = frame.unwrap().into_data().unwrap();
            assert!(data.len() <= CHUNK_SIZE);
            bytes.extend_from_slice(&data);
            frames += 1;
        }
        assert!(frames > 1);
        assert_eq!(&bytes[4..6], &45u16.to_le_bytes());
        assert_eq!(
            &bytes[bytes.len() - 42..bytes.len() - 38],
            &0x0706_4b50u32.to_le_bytes()
        );
        let mut archive = zip::ZipArchive::new(io::Cursor::new(bytes)).unwrap();
        assert_eq!(archive.len(), 2);
        assert!(archive.by_name("empty/").unwrap().is_dir());
        let mut extracted = Vec::new();
        archive
            .by_name("a-game.bin")
            .unwrap()
            .read_to_end(&mut extracted)
            .unwrap();
        assert_eq!(extracted, data);
    }
}
