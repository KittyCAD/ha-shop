//! Both native clients and the Home Assistant adapter use these endpoints.
//! The adapter authenticates its user and supplies a pseudonymous actor, never
//! an HA bearer credential. A read-only client cannot impersonate the adapter.
mod catalog;
mod download;
mod fusion;
use std::{net::SocketAddr, sync::Arc};

use anyhow::{Context as _, Result};
use dropshot::{
    ApiDescription, Body, ClientErrorStatusCode as Status, ConfigDropshot, HttpError,
    HttpResponseHeaders, HttpResponseOk, HttpServer, HttpServerStarter, Path, Query,
    RequestContext, TypedBody, endpoint,
};
use http::Response;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::{
    VERSION,
    error::Error,
    haas::{Fleet, MachineTools, Telemetry},
    model::{Changes, CreateItem, Filter, Item, Product, RecordEvent, Snapshot, Summary},
    ramp::{Apply, Checked, Preview, RampBatch, SourceChecks},
    store::{EventRevision, Store, Write},
};

#[derive(Clone)]
pub struct Context {
    store: Store,
    tokens: Vec<([u8; 32], Access)>,
}
#[derive(Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    Operator,
    Reader,
    Bridge,
}

impl Context {
    pub fn new(store: Store) -> Self {
        Self {
            store,
            tokens: vec![],
        }
    }
    pub fn with_token(mut self, token: &str, access: Access) -> Result<Self> {
        anyhow::ensure!(
            token.len() >= 32 && token.bytes().all(|b| b.is_ascii_graphic()),
            "use a credential of at least 32 visible ASCII characters"
        );
        let digest = Sha256::digest(token.as_bytes()).into();
        anyhow::ensure!(
            !self.tokens.iter().any(|(t, _)| *t == digest),
            "credentials must be distinct"
        );
        self.tokens.push((digest, access));
        Ok(self)
    }
}

type Request = RequestContext<Arc<Context>>;
fn header<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
    request.request.headers().get(name)?.to_str().ok()
}
fn authenticate(req: &Request) -> Result<Access, HttpError> {
    let error =
        || HttpError::for_client_error(None, Status::UNAUTHORIZED, "bearer token required".into());
    let raw = header(req, "authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or_else(error)?;
    let ctx = req.context();
    let candidate: [u8; 32] = Sha256::digest(raw.as_bytes()).into();
    ctx.tokens
        .iter()
        .find_map(|(token, role)| bool::from(token.ct_eq(&candidate)).then_some(*role))
        .ok_or_else(error)
}
fn writer(req: &Request) -> Result<Write<'_>, HttpError> {
    let actor = match authenticate(req)? {
        Access::Reader => {
            return Err(HttpError::for_client_error(
                None,
                Status::FORBIDDEN,
                "read-only credential".into(),
            ));
        }
        Access::Operator => "operator",
        Access::Bridge => header(req, "x-shop-actor")
            .filter(|value| value.starts_with("ha:") && value.len() > 3)
            .ok_or_else(|| {
                HttpError::for_client_error(None, Status::FORBIDDEN, "HA actor required".into())
            })?,
    };
    let key = header(req, "idempotency-key").ok_or(Error::Invalid("Idempotency-Key required"))?;
    Ok(Write { actor, key })
}
fn revision(req: &Request) -> Result<i64, HttpError> {
    header(req, "if-match")
        .ok_or(Error::Precondition)?
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .and_then(|s| s.parse().ok())
        .filter(|v| *v > 0)
        .ok_or_else(|| Error::Invalid("If-Match must be a quoted positive revision").into())
}
fn initial_revision(req: &Request) -> Result<i64, HttpError> {
    if header(req, "if-match") == Some("\"0\"") {
        Ok(0)
    } else {
        revision(req)
    }
}
#[derive(Serialize, JsonSchema)]
struct Private {
    #[serde(rename = "cache-control")]
    cache_control: String,
    etag: Option<String>,
}
type Reply<T> = HttpResponseHeaders<HttpResponseOk<T>, Private>;
fn reply<T: Serialize + JsonSchema + Send + Sync + 'static>(body: T) -> Reply<T> {
    HttpResponseHeaders::new(
        HttpResponseOk(body),
        Private {
            cache_control: "no-store".into(),
            etag: None,
        },
    )
}
fn item_reply(body: Item) -> Reply<Item> {
    let etag = Some(format!("\"{}\"", body.revision));
    HttpResponseHeaders::new(
        HttpResponseOk(body),
        Private {
            cache_control: "no-store".into(),
            etag,
        },
    )
}

#[derive(Deserialize, JsonSchema)]
struct Id {
    id: String,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Page {
    after: Option<i64>,
    limit: Option<u32>,
}
#[derive(Serialize, Deserialize, JsonSchema)]
pub struct System {
    pub version: String,
    pub access: Access,
}

/// Check database readiness without exposing any stock or configuration.
#[endpoint {method=GET,path="/health",tags=["system"]}]
async fn health(req: Request) -> Result<HttpResponseOk<String>, HttpError> {
    req.context().store.ready().await?;
    Ok(HttpResponseOk("ok".into()))
}
/// Inspect the running service and the credential's role.
#[endpoint {method=GET,path="/v1/system",tags=["system"]}]
async fn system(req: Request) -> Result<Reply<System>, HttpError> {
    Ok(reply(System {
        version: VERSION.into(),
        access: authenticate(&req)?,
    }))
}
/// Aggregate counts for dashboard sensors.
#[endpoint {method=GET,path="/v1/summary",tags=["inventory"]}]
async fn summary(req: Request) -> Result<Reply<Summary>, HttpError> {
    authenticate(&req)?;
    Ok(reply(req.context().store.summary().await?))
}
/// Consistent snapshot and resume cursor. Retired records are hidden by default.
#[endpoint {method=GET,path="/v1/inventory",tags=["inventory"]}]
async fn inventory(req: Request, q: Query<Filter>) -> Result<Reply<Snapshot>, HttpError> {
    authenticate(&req)?;
    Ok(reply(req.context().store.snapshot(&q.into_inner()).await?))
}
/// Create a bin or serialized asset. Requires Idempotency-Key.
#[endpoint {method=POST,path="/v1/inventory",tags=["inventory"]}]
async fn create(req: Request, body: TypedBody<CreateItem>) -> Result<Reply<Item>, HttpError> {
    Ok(item_reply(
        req.context()
            .store
            .create(writer(&req)?, &body.into_inner())
            .await?,
    ))
}
/// Get stock, placements and product details. ETag identifies the revision.
#[endpoint {method=GET,path="/v1/inventory/{id}",tags=["inventory"]}]
async fn get_item(req: Request, path: Path<Id>) -> Result<Reply<Item>, HttpError> {
    authenticate(&req)?;
    Ok(item_reply(
        req.context().store.get(&path.into_inner().id).await?,
    ))
}
/// Read a shared definition by product ID, independently of individual bins.
#[endpoint {method=GET,path="/v1/products/{id}",tags=["products"]}]
async fn get_product(req: Request, path: Path<Id>) -> Result<Reply<Product>, HttpError> {
    authenticate(&req)?;
    Ok(reply(
        req.context().store.product(&path.into_inner().id).await?,
    ))
}
/// Replace the selected item's shared definition using If-Match and Idempotency-Key.
#[endpoint {method=PUT,path="/v1/inventory/{id}/product",tags=["products"]}]
async fn revise(
    req: Request,
    path: Path<Id>,
    body: TypedBody<Product>,
) -> Result<Reply<Item>, HttpError> {
    Ok(item_reply(
        req.context()
            .store
            .revise(
                writer(&req)?,
                &path.into_inner().id,
                revision(&req)?,
                &body.into_inner(),
            )
            .await?,
    ))
}
/// Read the Haas Stats machine directory and current tool tables.
#[endpoint {method=GET,path="/v1/machines",tags=["inventory"]}]
async fn machines(req: Request) -> Result<Reply<Fleet>, HttpError> {
    authenticate(&req)?;
    Ok(reply(req.context().store.directory().snapshot().await))
}
/// Private, ephemeral telemetry transport for the HA integration only. Never
/// registered in the HA HTTP proxy; disabled with a direct collector.
#[endpoint {method=POST,path="/v1/internal/haas",unpublished=true}]
async fn haas(req: Request, body: TypedBody<Telemetry>) -> Result<Reply<bool>, HttpError> {
    if authenticate(&req)? != Access::Bridge {
        return Err(HttpError::for_client_error(
            None,
            Status::FORBIDDEN,
            "HA bridge required".into(),
        ));
    }
    req.context()
        .store
        .directory()
        .from_bridge(body.into_inner())
        .await?;
    Ok(reply(true))
}
/// Inspect reported tools, confirmed inventory and conflicting observations.
#[endpoint {method=GET,path="/v1/machines/{id}/tools",tags=["inventory"]}]
async fn tools(req: Request, path: Path<Id>) -> Result<Reply<MachineTools>, HttpError> {
    authenticate(&req)?;
    Ok(reply(
        req.context().store.tools(&path.into_inner().id).await?,
    ))
}
/// Apply a stock change once. Requires If-Match and Idempotency-Key.
#[endpoint {method=POST,path="/v1/inventory/{id}/events",tags=["events"]}]
async fn record(
    req: Request,
    path: Path<Id>,
    body: TypedBody<RecordEvent>,
) -> Result<Reply<Item>, HttpError> {
    let auth = writer(&req)?;
    let expected = revision(&req)?;
    // This private marker is set only by the native HA action. The public
    // HA proxy does not forward it, and native clients cannot opt in.
    let guard = match header(&req, "x-shop-revision-source") {
        None => EventRevision::Explicit(expected),
        Some("bridge") if authenticate(&req)? == Access::Bridge => {
            EventRevision::BridgeLookup(expected)
        }
        Some(_) => return Err(Error::Invalid("unexpected revision source").into()),
    };
    Ok(item_reply(
        req.context()
            .store
            .record(auth, &path.into_inner().id, guard, &body.into_inner())
            .await?,
    ))
}
/// Read a single item's history in sequence order.
#[endpoint {method=GET,path="/v1/inventory/{id}/events",tags=["events"]}]
async fn history(
    req: Request,
    path: Path<Id>,
    query: Query<Page>,
) -> Result<Reply<Changes>, HttpError> {
    authenticate(&req)?;
    let q = query.into_inner();
    Ok(reply(
        req.context()
            .store
            .changes(
                Some(&path.into_inner().id),
                q.after.unwrap_or_default(),
                q.limit.unwrap_or(100),
            )
            .await?,
    ))
}
/// Read durable changes after a snapshot cursor. Each entry has the post-change item.
#[endpoint {method=GET,path="/v1/changes",tags=["events"]}]
async fn changes(req: Request, query: Query<Page>) -> Result<Reply<Changes>, HttpError> {
    authenticate(&req)?;
    let q = query.into_inner();
    Ok(reply(
        req.context()
            .store
            .changes(None, q.after.unwrap_or_default(), q.limit.unwrap_or(100))
            .await?,
    ))
}
fn require_operator(req: &Request) -> Result<(), HttpError> {
    if authenticate(req)? == Access::Reader {
        return Err(HttpError::for_client_error(
            None,
            Status::FORBIDDEN,
            "operator credential required".into(),
        ));
    }
    Ok(())
}
/// Check up to 500 opaque Ramp sources without sending product names.
#[endpoint {method=POST,path="/v1/imports/check",tags=["imports"]}]
async fn check_sources(
    req: Request,
    body: TypedBody<SourceChecks>,
) -> Result<Reply<Checked>, HttpError> {
    require_operator(&req)?;
    Ok(reply(
        req.context()
            .store
            .check_sources(&body.into_inner())
            .await?,
    ))
}
/// Preview sanitized Ramp lines without committing any changes.
#[endpoint {method=POST,path="/v1/imports/preview",tags=["imports"]}]
async fn preview(req: Request, body: TypedBody<RampBatch>) -> Result<Reply<Preview>, HttpError> {
    require_operator(&req)?;
    Ok(reply(
        req.context().store.preview(&body.into_inner()).await?,
    ))
}
/// Apply a reviewed batch atomically. New known quantities increase available stock once.
#[endpoint {method=POST,path="/v1/imports",tags=["imports"]}]
async fn apply_import(req: Request, body: TypedBody<Apply>) -> Result<Reply<Preview>, HttpError> {
    Ok(reply(
        req.context()
            .store
            .import(writer(&req)?, &body.into_inner())
            .await?,
    ))
}

fn asset(kind: &str, content: impl Into<String>) -> Result<Response<Body>, HttpError> {
    Ok(Response::builder()
        .header("content-type", kind)
        .header("cache-control", "no-store")
        .header("x-content-type-options", "nosniff")
        .header("referrer-policy", "no-referrer")
        .header(
            "content-security-policy",
            "default-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'self'",
        )
        .body(Body::with_content(content.into()))?)
}
/// Download the service contract.
#[endpoint {method=GET,path="/openapi.json",tags=["system"]}]
async fn schema(_req: Request) -> Result<Response<Body>, HttpError> {
    let value =
        openapi().map_err(|_| HttpError::for_internal_error("schema unavailable".into()))?;
    asset("application/json", value.to_string())
}
#[endpoint {method=GET,path="/",unpublished=true}]
async fn index(_req: Request) -> Result<Response<Body>, HttpError> {
    asset(
        "text/html; charset=utf-8",
        ha_app_ui::web_asset!("index.html"),
    )
}
#[endpoint {method=GET,path="/assets/{id}",unpublished=true}]
async fn static_asset(_req: Request, path: Path<Id>) -> Result<Response<Body>, HttpError> {
    match path.into_inner().id.as_str() {
        "kit.js" => asset("text/javascript", ha_app_ui::SCRIPT),
        "kit.css" => asset("text/css", ha_app_ui::STYLESHEET),
        "assembly.js" => asset("text/javascript", ha_app_ui::web_asset!("assembly.js")),
        "catalog.js" => asset("text/javascript", ha_app_ui::web_asset!("catalog.js")),
        "fusion.js" => asset("text/javascript", ha_app_ui::web_asset!("fusion.js")),
        "machines.js" => asset("text/javascript", ha_app_ui::web_asset!("machines.js")),
        "search.js" => asset("text/javascript", ha_app_ui::web_asset!("search.js")),
        "shop.js" => asset("text/javascript", ha_app_ui::web_asset!("shop.js")),
        "shop.css" => asset("text/css", ha_app_ui::web_asset!("shop.css")),
        _ => Err(Error::NotFound.into()),
    }
}

fn description() -> Result<ApiDescription<Arc<Context>>> {
    let mut api = ApiDescription::new();
    let endpoints: [dropshot::ApiEndpoint<Arc<Context>>; _] = [
        health.into(),
        system.into(),
        summary.into(),
        inventory.into(),
        create.into(),
        get_item.into(),
        get_product.into(),
        catalog::catalog_get.into(),
        catalog::catalog_put.into(),
        catalog::catalog_changes.into(),
        catalog::catalog_fit.into(),
        catalog::asset_put.into(),
        catalog::asset_get.into(),
        fusion::fusion_library.into(),
        fusion::fusion_import.into(),
        fusion::fusion_show.into(),
        fusion::fusion_match.into(),
        revise.into(),
        machines.into(),
        haas.into(),
        tools.into(),
        record.into(),
        history.into(),
        changes.into(),
        check_sources.into(),
        preview.into(),
        apply_import.into(),
        schema.into(),
        index.into(),
    ];
    for route in endpoints {
        api.register(route).context("register route")?;
    }
    api.register(static_asset).context("register assets")?;
    Ok(api)
}

pub fn openapi() -> Result<serde_json::Value> {
    use serde_json::json;
    let mut spec=description()?.openapi("Shop inventory",semver::Version::parse(VERSION)?)
        .description("Private shop inventory. Send a bearer token. Mutations require Idempotency-Key. Item mutations also require the quoted revision in If-Match. Preview Ramp intake before applying.")
        .json()?;
    // Dropshot's raw headers are not extractors. Make their contract available
    // to generated clients as well as callers reading the endpoint summaries.
    spec["components"]["securitySchemes"] = json!({"bearer":{"type":"http","scheme":"bearer"}});
    spec["components"]["parameters"] = json!({
        "IdempotencyKey":{"name":"Idempotency-Key","in":"header","required":true,
          "description":"Use one stable key for an operation and its retries.",
          "schema":{"type":"string","pattern":"^[a-zA-Z0-9_-]{1,96}$"}},
        "IfMatch":{"name":"If-Match","in":"header","required":true,
          "description":"Quoted item, catalog or Fusion match revision. Use 0 for the first publication or decision.",
          "schema":{"type":"string","example":"\"1\""}}
    });
    let paths = spec["paths"].as_object_mut().context("OpenAPI paths")?;
    for (path, methods) in paths
        .iter_mut()
        .filter(|(path, _)| path.starts_with("/v1/"))
    {
        for (method, operation) in methods.as_object_mut().context("OpenAPI operations")? {
            operation["security"] = json!([{"bearer":[]}]);
            if path == "/v1/assets/{sha256}" {
                let binary = json!({"application/octet-stream":{"schema":{"type":"string","format":"binary"}}});
                if method == "get" {
                    let params = operation["parameters"]
                        .as_array_mut()
                        .context("asset parameters")?;
                    for (name, description) in [
                        (
                            "If-None-Match",
                            "Saved file ETag. A match returns 304 after authorization and file verification.",
                        ),
                        (
                            "Range",
                            "One byte range of the original file, for example bytes=0-65535.",
                        ),
                        (
                            "If-Range",
                            "Strong ETag for resuming. A mismatch returns the entire file.",
                        ),
                    ] {
                        params.push(json!({"name":name,"in":"header","description":description,"schema":{"type":"string"}}));
                    }
                    let tag = json!({"description":"Quoted file SHA-256, weak on encoded transfers.","schema":{"type":"string"}});
                    let range = json!({"schema":{"type":"string"}});
                    operation["responses"] = json!({
                        "200":{"description":"Verified private file","content":binary,"headers":{
                            "ETag":tag, "Accept-Ranges":{"schema":{"type":"string","enum":["bytes"]}},
                            "X-Shop-File-Size":{"description":"Decoded bytes, independent of transfer encoding.",
                                "schema":{"type":"integer","minimum":1,"maximum":crate::assets::MAX_BYTES}}}},
                        "206":{"description":"Unencoded byte range","content":binary,
                            "headers":{"ETag":tag,"Content-Range":range}},
                        "304":{"description":"Verified file unchanged","headers":{"ETag":tag}},
                        "416":{"description":"Range outside the file","headers":{"Content-Range":range}}
                    });
                } else {
                    operation["requestBody"] = json!({"required":true,"content":binary});
                }
            }
            if method == "get" || path.ends_with("/preview") || path.ends_with("/check") {
                continue;
            }
            if operation.get("parameters").is_none() {
                operation["parameters"] = json!([]);
            }
            let params = operation["parameters"]
                .as_array_mut()
                .context("OpenAPI parameters")?;
            params.push(json!({"$ref":"#/components/parameters/IdempotencyKey"}));
            if path == "/v1/assets/{sha256}" {
                params.push(json!({"name":"Content-Length","in":"header","required":true,
                    "description":"Unencoded bytes, no chunked uploads. Idempotency-Key equals the lowercase path digest.",
                    "schema":{"type":"integer","minimum":1,"maximum":crate::assets::MAX_BYTES}}));
            }
            if path.contains("/{id}/") {
                params.push(json!({"$ref":"#/components/parameters/IfMatch"}));
            }
        }
    }
    Ok(spec)
}
pub fn start(bind: SocketAddr, ctx: Context) -> Result<HttpServer<Arc<Context>>> {
    anyhow::ensure!(!ctx.tokens.is_empty(), "no API credentials configured");
    // Stock searches, validation errors and request headers are not operational logs.
    let logger = slog::Logger::root(slog::Discard, slog::o!());
    HttpServerStarter::new(
        &ConfigDropshot {
            bind_address: bind,
            default_request_body_max_bytes: 1024 * 1024,
            default_handler_task_mode: dropshot::HandlerTaskMode::Detached,
            compression: dropshot::CompressionConfig::Gzip,
            ..Default::default()
        },
        description()?,
        Arc::new(ctx),
        &logger,
    )
    .map_err(|_| anyhow::anyhow!("start shop listener"))
    .map(HttpServerStarter::start)
}
