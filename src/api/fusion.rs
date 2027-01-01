use dropshot::{HttpError, Path, Query, TypedBody, endpoint};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    api::{Id, Reply, Request, authenticate, initial_revision, reply, writer},
    fusion::{CamDocument, Choice, DecisionRecord, DocumentView, Library, SavedDocument},
};

/// Latest setup summaries and a deduplicated list of cutter and holder matches.
#[endpoint {method=GET,path="/v1/fusion/documents",tags=["fusion"]}]
pub(super) async fn fusion_library(req: Request) -> Result<Reply<Library>, HttpError> {
    authenticate(&req)?;
    Ok(reply(req.context().store.fusion_library().await?))
}

/// Import one saved design. Does not post, reserve stock or install tools.
#[endpoint {method=POST,path="/v1/fusion/documents",tags=["fusion"]}]
pub(super) async fn fusion_import(
    req: Request,
    body: TypedBody<CamDocument>,
) -> Result<Reply<SavedDocument>, HttpError> {
    Ok(reply(
        req.context()
            .store
            .import_fusion(writer(&req)?, &body.into_inner())
            .await?,
    ))
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SavedVersion {
    version: Option<i64>,
}

/// Inspect ordered setup operations, NC program references and current matches.
#[endpoint {method=GET,path="/v1/fusion/documents/{id}",tags=["fusion"]}]
pub(super) async fn fusion_show(
    req: Request,
    path: Path<Id>,
    q: Query<SavedVersion>,
) -> Result<Reply<DocumentView>, HttpError> {
    authenticate(&req)?;
    Ok(reply(
        req.context()
            .store
            .fusion_document(&path.into_inner().id, q.into_inner().version)
            .await?,
    ))
}

/// Remember a product match, reject a match or restore automatic matching.
/// If-Match is the component revision, initially "0".
#[endpoint {method=PUT,path="/v1/fusion/components/{id}/match",tags=["fusion"]}]
pub(super) async fn fusion_match(
    req: Request,
    path: Path<Id>,
    body: TypedBody<Choice>,
) -> Result<Reply<DecisionRecord>, HttpError> {
    Ok(reply(
        req.context()
            .store
            .decide_fusion(
                writer(&req)?,
                &path.into_inner().id,
                initial_revision(&req)?,
                &body.into_inner(),
            )
            .await?,
    ))
}
