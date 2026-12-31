//! Local content-addressed storage. Only validated digests become path
//! components. Names and upstream links are metadata, never filesystem input.
use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use dropshot::{HttpError, StreamingBody};
use futures_util::{StreamExt, pin_mut};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::{
    fs::{self, File},
    io::{AsyncReadExt, AsyncWriteExt},
    sync::Mutex,
};

use crate::error::Error::{self, Invalid};

pub const MAX_BYTES: u64 = 64 * 1024 * 1024;
pub const DEFAULT_BUDGET: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Pdf,
    Step,
    Parasolid,
    Dxf,
    Jpeg,
    Png,
    Webp,
    Fusion,
}

impl Format {
    pub(crate) fn accepts(self, extension: &str) -> bool {
        extension.eq_ignore_ascii_case(self.extension())
            || (self == Self::Step && extension.eq_ignore_ascii_case("stp"))
            || (self == Self::Jpeg && extension.eq_ignore_ascii_case("jpeg"))
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Step => "step",
            Self::Parasolid => "x_t",
            Self::Dxf => "dxf",
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::Webp => "webp",
            Self::Fusion => "json",
        }
    }

    fn detect(prefix: &[u8]) -> Result<Self, Error> {
        let text = String::from_utf8_lossy(prefix);
        let text = text.trim_start_matches('\u{feff}').trim_start();
        if prefix.starts_with(b"%PDF-") {
            Ok(Self::Pdf)
        } else if text.starts_with("ISO-10303-21;") {
            Ok(Self::Step)
        } else if text.starts_with("**") && text.contains("**PARASOLID") {
            Ok(Self::Parasolid)
        } else if text.split_whitespace().take(2).eq(["0", "SECTION"]) {
            Ok(Self::Dxf)
        } else if prefix.starts_with(&[0xff, 0xd8, 0xff]) {
            Ok(Self::Jpeg)
        } else if prefix.starts_with(b"\x89PNG\r\n\x1a\n") {
            Ok(Self::Png)
        } else if prefix.starts_with(b"RIFF") && prefix.get(8..12) == Some(b"WEBP") {
            Ok(Self::Webp)
        } else if text.starts_with('{') && text.contains("\"data\"") {
            Ok(Self::Fusion)
        } else {
            Err(Invalid("unsupported catalog file signature"))
        }
    }
}

pub fn check_hash(hash: &str) -> Result<(), Error> {
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Invalid("expected a lowercase SHA-256 digest"));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Blob {
    pub sha256: String,
    pub bytes: u64,
    pub format: Format,
}

#[derive(Default)]
pub struct Inspector {
    hash: Sha256,
    bytes: u64,
    prefix: Vec<u8>,
}

impl Inspector {
    pub fn update(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.bytes += bytes.len() as u64;
        if self.bytes > MAX_BYTES {
            return Err(Error::Capacity);
        }
        self.hash.update(bytes);
        self.prefix
            .extend_from_slice(&bytes[..bytes.len().min(4096 - self.prefix.len())]);
        Ok(())
    }

    pub fn finish(self) -> Result<Blob, Error> {
        Ok(Blob {
            sha256: crate::hex_digest(&self.hash.finalize()),
            bytes: self.bytes,
            format: Format::detect(&self.prefix)?,
        })
    }
}

pub async fn inspect(file: &mut File) -> Result<Blob, Error> {
    let mut buf = vec![0; 64 * 1024];
    let mut inspector = Inspector::default();
    loop {
        let count = file.read(&mut buf).await?;
        if count == 0 {
            return inspector.finish();
        }
        inspector.update(&buf[..count])?;
    }
}

#[derive(Clone)]
pub(crate) struct Assets {
    root: PathBuf,
    budget: u64,
    used: Arc<Mutex<u64>>,
}

struct PartialFile(PathBuf);
impl Drop for PartialFile {
    fn drop(&mut self) {
        // Includes a disconnected client or a cancelled upload.
        let _ = std::fs::remove_file(&self.0);
    }
}

impl Assets {
    pub async fn open(
        db: &Path,
        budget: u64,
        published: &std::collections::BTreeSet<String>,
    ) -> Result<Self, Error> {
        let mut name = db.as_os_str().to_owned();
        name.push(".assets");
        let root = PathBuf::from(name);
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        builder.mode(0o700);
        builder.recursive(true).create(&root).await?;
        if !fs::symlink_metadata(&root).await?.is_dir() {
            return Err(Invalid("expected a local asset directory"));
        }
        let mut files = fs::read_dir(&root).await?;
        let mut used = 0u64;
        while let Some(entry) = files.next_entry().await? {
            if !entry.file_type().await?.is_file() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let meta = entry.metadata().await?;
            let temporary = name
                .strip_prefix(".upload-")
                .is_some_and(|s| uuid::Uuid::try_parse(s).is_ok());
            // Reap only an abandoned upload in our own data directory, never
            // a historical attachment. A day permits interrupted CLI retries.
            let abandoned = check_hash(&name).is_ok()
                && !published.contains(name.as_ref())
                && meta
                    .modified()
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age >= Duration::from_secs(86400));
            if temporary || abandoned {
                fs::remove_file(entry.path()).await?;
            } else {
                used = used.saturating_add(meta.len());
            }
        }
        Ok(Self {
            root,
            budget,
            used: Arc::new(Mutex::new(used)),
        })
    }

    pub async fn verified(&self, blob: &Blob) -> Result<File, Error> {
        use tokio::io::AsyncSeekExt;
        check_hash(&blob.sha256)?;
        let path = self.root.join(&blob.sha256);
        let meta = fs::symlink_metadata(&path).await.map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                Error::NotFound
            } else {
                e.into()
            }
        })?;
        if !meta.is_file() || meta.len() != blob.bytes {
            return Err(Error::Conflict("missing or invalid catalog file"));
        }
        let mut file = File::open(path).await?;
        if inspect(&mut file).await? != *blob {
            return Err(Error::Conflict("catalog file failed verification"));
        }
        file.rewind().await?;
        Ok(file)
    }

    pub async fn put(
        &self,
        digest: &str,
        size: u64,
        body: StreamingBody,
    ) -> Result<Blob, HttpError> {
        check_hash(digest)?;
        if !(1..=MAX_BYTES).contains(&size) {
            return Err(Error::Capacity.into());
        }
        // Never hold the SQLite writer while receiving bytes. Serialize file
        // admission so concurrent uploads cannot overcommit the disk budget.
        let mut used = tokio::time::timeout(Duration::from_secs(20), self.used.lock())
            .await
            .map_err(|_| Error::Conflict("another file is uploading; retry"))?;
        let dest = self.root.join(digest);
        let previous = match fs::symlink_metadata(&dest).await {
            Ok(meta) if meta.is_file() => Some(meta.len()),
            Ok(_) => return Err(Invalid("expected a regular catalog file").into()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => return Err(Error::from(err).into()),
        };
        let exists = if previous == Some(size) {
            let mut file = File::open(&dest).await.map_err(Error::from)?;
            inspect(&mut file).await.is_ok_and(|b| b.sha256 == digest)
        } else {
            false
        };
        let other = used.saturating_sub(previous.unwrap_or_default());
        if !exists && size > self.budget.saturating_sub(other) {
            return Err(Error::Capacity.into());
        }
        let path = self.root.join(format!(".upload-{}", uuid::Uuid::now_v7()));
        let mut upload = if exists {
            None
        } else {
            let mut opts = File::options();
            opts.create_new(true).write(true);
            #[cfg(unix)]
            opts.mode(0o600);
            let file = opts.open(&path).await.map_err(Error::from)?;
            Some((file, PartialFile(path)))
        };
        let blob = tokio::time::timeout(
            Duration::from_secs(120),
            receive(body, size, upload.as_mut().map(|(file, _)| file)),
        )
        .await
        .map_err(|_| Invalid("catalog upload timed out"))??;
        if blob.bytes != size || blob.sha256 != digest {
            return Err(Invalid("file length or SHA-256 mismatch").into());
        }
        if let Some((mut file, temp)) = upload {
            file.flush().await.map_err(Error::from)?;
            file.sync_all().await.map_err(Error::from)?;
            drop(file);
            fs::rename(&temp.0, dest).await.map_err(Error::from)?;
            *used = other + size;
            #[cfg(unix)]
            File::open(&self.root)
                .await
                .map_err(Error::from)?
                .sync_all()
                .await
                .map_err(Error::from)?;
        }
        Ok(blob)
    }
}

async fn receive(
    body: StreamingBody,
    size: u64,
    mut file: Option<&mut File>,
) -> Result<Blob, HttpError> {
    let mut inspector = Inspector::default();
    let stream = body.into_stream();
    pin_mut!(stream);
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        inspector.update(&chunk)?;
        if inspector.bytes > size {
            return Err(Invalid("wrong file length").into());
        }
        if let Some(output) = &mut file {
            output.write_all(&chunk).await.map_err(Error::from)?;
        }
    }
    Ok(inspector.finish()?)
}
