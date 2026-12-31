use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context as _, Result, ensure};
use clap::Subcommand;
use futures_util::TryStreamExt;
use ha_shop::{
    assets::{self, Blob, Inspector},
    catalog::{CatalogChanges, Fit, FitQuery, Identity, ProductCatalog, Publication, Sheet},
    model::Product,
};
use http_body::Frame;
use http_body_util::StreamBody;
use reqwest::{Body, Method};
use tokio::{
    fs::{self, File},
    io::{AsyncSeekExt, AsyncWriteExt},
};
use tokio_util::io::ReaderStream;
use uuid::Uuid;

use crate::{Api, Input, ItemId, Key, commit, output, read, send};

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Current specifications, evidence and downloadable files by product ID.
    Get(ItemId),
    /// Start an editable JSON sheet with the exact current identity.
    Init(ItemId),
    /// Check a local file and print the file descriptor. Offline, no upload.
    Inspect { file: PathBuf },
    /// Publish a sheet. Use revision 0 only for the first publication.
    Publish {
        #[command(flatten)]
        body: Input,
        /// Stage all attachments from this directory before publishing.
        /// Omit to reference files already present on the server.
        #[arg(long)]
        files: Option<PathBuf>,
        #[arg(long,value_parser=clap::value_parser!(i64).range(0..))]
        revision: i64,
        #[command(flatten)]
        write: Key,
    },
    /// Fetch an immutable attachment, verify its digest, never overwrite.
    Download {
        sha256: String,
        #[arg(long)]
        output: PathBuf,
    },
    /// Screen nominal stock width, drill diameter, product or machine.
    Fit(FitQuery),
    /// Page through the independent catalog history.
    Changes {
        #[arg(long,default_value_t=0,value_parser=clap::value_parser!(i64).range(0..))]
        after: i64,
        #[arg(long,default_value_t=50,value_parser=clap::value_parser!(u32).range(1..=100))]
        limit: u32,
    },
}

pub(crate) async fn run(api: &Api, action: Command, json: bool) -> Result<()> {
    match action {
        Command::Inspect { file } => inspect(&file).await,
        Command::Get(item) => output(&get(api, &item.id).await?),
        Command::Init(item) => {
            let current = get(api, &item.id).await?;
            eprintln!("Catalog revision: {}", current.revision);
            if let Some(entry) = current.entry {
                return output(&entry.sheet);
            }
            let product: Product = send(api.get(&format!("/products/{}", item.id))).await?;
            output(&Sheet {
                product: Identity::from(&product),
                sources: vec![],
                properties: vec![],
                profile: Default::default(),
                files: vec![],
            })
        }
        Command::Changes { after, limit } => output(
            &send::<CatalogChanges>(
                api.get(&format!("/catalog/changes?after={after}&limit={limit}")),
            )
            .await?,
        ),
        Command::Fit(q) => {
            q.validate()?;
            let result: Fit = send(api.get("/catalog/fit").query(&q)).await?;
            if json {
                return output(&result);
            }
            use std::io::Write;
            let mut stdout = std::io::stdout().lock();
            for item in result.candidates {
                writeln!(
                    stdout,
                    "{}\t{}\t{} available{}\t{}",
                    item.product.id,
                    item.product.part_number.as_deref().unwrap_or("-"),
                    item.available,
                    if item.needs_count {
                        " (count incomplete)"
                    } else {
                        ""
                    },
                    item.product.name
                )?;
            }
            for machine in result.machines {
                writeln!(
                    stdout,
                    "{}\t{}\t{}\t{}",
                    machine.id,
                    machine.model,
                    machine.name,
                    if machine.available {
                        "online"
                    } else {
                        "offline"
                    }
                )?;
            }
            if q.with_product.is_some() && result.directory_status != ha_shop::haas::Feed::Current {
                writeln!(
                    stdout,
                    "Machine directory unavailable. Showing inventory only."
                )?;
            }
            writeln!(stdout, "{} unchecked. {}", result.unchecked, result.notice)?;
            Ok(())
        }
        Command::Publish {
            body,
            files,
            revision,
            write,
        } => {
            let sheet: Sheet = read(&body.input)?;
            publish(api, &sheet, files.as_deref(), revision, write).await
        }
        Command::Download {
            sha256,
            output: path,
        } => download(api, &sha256, &path).await,
    }
}

async fn get(api: &Api, id: &str) -> Result<ProductCatalog> {
    send(api.get(&format!("/products/{id}/catalog"))).await
}

async fn checked_file(path: &Path) -> Result<(Blob, File)> {
    ensure!(
        fs::symlink_metadata(path).await?.is_file(),
        "expected a regular file"
    );
    let mut file = File::open(path).await?;
    let info = assets::inspect(&mut file).await?;
    file.rewind().await?;
    Ok((info, file))
}

pub(crate) async fn inspect(path: &Path) -> Result<()> {
    output(&checked_file(path).await?.0)
}

async fn publish(
    api: &Api,
    sheet: &Sheet,
    files: Option<&Path>,
    revision: i64,
    write: Key,
) -> Result<()> {
    sheet.validate()?;
    let id = &sheet.product.id;
    if let Some(directory) = files {
        let product: Product = send(api.get(&format!("/products/{id}"))).await?;
        ensure!(
            sheet.product == Identity::from(&product),
            "sheet does not describe this product"
        );
        let mut pending = Vec::new();
        for a in &sheet.files {
            let (info, file) = checked_file(&directory.join(&a.name))
                .await
                .with_context(|| format!("inspect {}", a.name))?;
            ensure!(
                info == a.file,
                "file does not match the manifest: {}",
                a.name
            );
            pending.push((info, file));
        }
        for (info, file) in pending {
            let stream = ReaderStream::with_capacity(file, 64 * 1024).map_ok(Frame::data);
            let staged: Blob = send(
                api.request(Method::PUT, &format!("/assets/{}", info.sha256))
                    .header("Content-Type", "application/octet-stream")
                    .header("Content-Length", info.bytes)
                    .header("Idempotency-Key", &info.sha256)
                    .timeout(Duration::from_secs(150))
                    .body(Body::wrap(StreamBody::new(stream))),
            )
            .await?;
            ensure!(info == staged, "wrong file returned by Shop");
        }
    }
    commit::<Publication>(
        api.request(Method::PUT, &format!("/products/{id}/catalog"))
            .header("If-Match", format!("\"{revision}\""))
            .json(sheet),
        write.key,
        Some(revision),
    )
    .await
}

struct Pending(PathBuf);
impl Drop for Pending {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn download(api: &Api, digest: &str, dest: &Path) -> Result<()> {
    assets::check_hash(digest)?;
    ensure!(!fs::try_exists(dest).await?, "output already exists");
    let mut response = api
        .get(&format!("/assets/{digest}"))
        .timeout(Duration::from_secs(150))
        .send()
        .await
        .map_err(|e| e.without_url())?;
    ensure!(
        response.status() == reqwest::StatusCode::OK,
        "Shop API {}",
        response.status()
    );
    // reqwest removes Content-Length when it decodes a gzip representation.
    // Check the original file length, never the compressed transfer size.
    let len = response
        .content_length()
        .or_else(|| {
            response
                .headers()
                .get("x-shop-file-size")?
                .to_str()
                .ok()?
                .parse()
                .ok()
        })
        .context("missing file length")?;
    ensure!(
        (1..=assets::MAX_BYTES).contains(&len),
        "unexpected file size"
    );
    let path = dest.with_file_name(format!(".shop-{}", Uuid::now_v7()));
    let mut opts = File::options();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    opts.mode(0o600);
    let mut temp = opts.open(&path).await?;
    let pending = Pending(path);
    let mut inspector = Inspector::default();
    let mut remaining = len;
    while let Some(chunk) = response.chunk().await.map_err(|e| e.without_url())? {
        remaining = remaining
            .checked_sub(chunk.len() as u64)
            .context("file exceeds advertised length")?;
        inspector.update(&chunk)?;
        temp.write_all(&chunk).await?;
    }
    let info = inspector.finish()?;
    ensure!(
        info.bytes == len && info.sha256 == digest,
        "download failed verification"
    );
    temp.flush().await?;
    temp.sync_all().await?;
    drop(temp);
    fs::hard_link(&pending.0, dest)
        .await
        .context("save new file")?;
    output(&info)
}
