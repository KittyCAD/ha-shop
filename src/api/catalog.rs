use dropshot::{Body, HttpError, Path, Query, StreamingBody, TypedBody, endpoint};
use futures_util::TryStreamExt;
use http::Response;
use http_body::Frame;
use http_body_util::StreamBody;
use schemars::JsonSchema;
use serde::Deserialize;
use tokio_util::io::ReaderStream;

use crate::{
    api::{Id, Page, Reply, Request, authenticate, header, reply, revision, writer},
    assets::{Blob, MAX_BYTES},
    catalog::{CatalogChanges, Fit, FitQuery, ProductCatalog, Publication, Sheet},
    error::Error,
};

/// Current specifications for a shared product. ETag "0" means none yet.
#[endpoint {method=GET,path="/v1/products/{id}/catalog",tags=["catalog"]}]
pub(super) async fn catalog_get(
    req: Request,
    path: Path<Id>,
) -> Result<Reply<ProductCatalog>, HttpError> {
    authenticate(&req)?;
    let result = req.context().store.catalog(&path.into_inner().id).await?;
    let etag = Some(format!("\"{}\"", result.revision));
    Ok(dropshot::HttpResponseHeaders::new(
        dropshot::HttpResponseOk(result),
        crate::api::Private {
            cache_control: "no-store".into(),
            etag,
        },
    ))
}

/// Publish one complete revision. Upload any new files first.
#[endpoint {method=PUT,path="/v1/products/{id}/catalog",tags=["catalog"]}]
pub(super) async fn catalog_put(
    req: Request,
    path: Path<Id>,
    body: TypedBody<Sheet>,
) -> Result<Reply<Publication>, HttpError> {
    let auth = writer(&req)?;
    let expected = if header(&req, "if-match") == Some("\"0\"") {
        0
    } else {
        revision(&req)?
    };
    Ok(reply(
        req.context()
            .store
            .publish(auth, &path.into_inner().id, expected, &body.into_inner())
            .await?,
    ))
}

/// Immutable versions for offline mirrors. Independent of inventory cursors.
#[endpoint {method=GET,path="/v1/catalog/changes",tags=["catalog"]}]
pub(super) async fn catalog_changes(
    req: Request,
    q: Query<Page>,
) -> Result<Reply<CatalogChanges>, HttpError> {
    authenticate(&req)?;
    let page = q.into_inner();
    Ok(reply(
        req.context()
            .store
            .catalog_changes(page.after.unwrap_or(0), page.limit.unwrap_or(50))
            .await?,
    ))
}

/// Screen current products by nominal size, mating interface or enrolled machine.
#[endpoint {method=GET,path="/v1/catalog/fit",tags=["catalog"]}]
pub(super) async fn catalog_fit(req: Request, q: Query<FitQuery>) -> Result<Reply<Fit>, HttpError> {
    authenticate(&req)?;
    Ok(reply(req.context().store.fit(&q.into_inner()).await?))
}

#[derive(Deserialize, JsonSchema)]
struct Address {
    sha256: String,
}

/// Stage one binary. Idempotency-Key must be the lowercase SHA-256 path digest.
#[endpoint {method=PUT,path="/v1/assets/{sha256}",request_body_max_bytes=MAX_BYTES as usize,tags=["catalog"]}]
pub(super) async fn asset_put(
    req: Request,
    path: Path<Address>,
    body: StreamingBody,
) -> Result<Reply<Blob>, HttpError> {
    let auth = writer(&req)?;
    let digest = path.into_inner().sha256;
    if auth.key != digest {
        return Err(Error::Invalid("use the file digest as Idempotency-Key").into());
    }
    if header(&req, "content-type") != Some("application/octet-stream")
        || header(&req, "content-encoding").is_some()
    {
        return Err(Error::Invalid("use unencoded application/octet-stream").into());
    }
    let size = header(&req, "content-length")
        .and_then(|n| n.parse().ok())
        .ok_or(Error::Invalid("Content-Length required"))?;
    Ok(reply(req.context().store.2.put(&digest, size, body).await?))
}

/// Stream a referenced file. No filename, path or remote URL is accepted.
#[endpoint {method=GET,path="/v1/assets/{sha256}",tags=["catalog"]}]
pub(super) async fn asset_get(
    req: Request,
    path: Path<Address>,
) -> Result<Response<Body>, HttpError> {
    authenticate(&req)?;
    let (blob, file) = req
        .context()
        .store
        .download(&path.into_inner().sha256)
        .await?;
    let stream = ReaderStream::with_capacity(file, 64 * 1024).map_ok(Frame::data);
    Ok(Response::builder()
        .header("content-type", "application/octet-stream")
        .header("content-length", blob.bytes)
        .header(
            "content-disposition",
            format!(
                "attachment; filename=\"{}.{}\"",
                blob.sha256,
                blob.format.extension()
            ),
        )
        .header("x-content-type-options", "nosniff")
        .header("cache-control", "no-store")
        .header("content-security-policy", "default-src 'none'; sandbox")
        .body(Body::wrap(StreamBody::new(stream)))?)
}
