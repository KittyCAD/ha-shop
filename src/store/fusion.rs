use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use serde::Deserialize;
use sqlx::{FromRow, SqliteConnection};
use tokio::{io::AsyncReadExt, sync::RwLock};

use crate::{
    assets::{Assets, Blob, Format, check_hash},
    catalog::{Authority, Identity, Scope, Sheet},
    error::Error::{self, Conflict, Invalid, NotFound, Revision},
    fusion::{
        CamDocument, Choice, Component, ComponentMatch, DecisionRecord, DocumentView, Library,
        MAX_DOCUMENT, Matcher, Role, SavedDocument,
    },
    model::{Kind, Product},
    store::{Store, Write},
};

pub(super) const HEAD: &str = "SELECT h.sequence,d.version FROM fusion_heads h
    JOIN fusion_documents d ON d.sequence=h.sequence WHERE h.document=?";
pub(super) const VERSION: &str = "SELECT summary,actor,imported_at,body
    FROM fusion_documents WHERE document=? AND version=?";
pub(super) const KNOWN: &str =
    "SELECT version FROM fusion_documents WHERE document=? AND version_id=?";
pub(super) const SAVE: &str =
    "INSERT INTO fusion_documents(document,version,version_id,actor,summary,body)
    VALUES(?,?,?,?,?,?) RETURNING sequence,imported_at";
pub(super) const ADVANCE: &str = "INSERT INTO fusion_heads(document,sequence) VALUES(?,?)
    ON CONFLICT(document) DO UPDATE SET sequence=excluded.sequence";
pub(super) const REMOVE: &str = "DELETE FROM fusion_uses WHERE sequence=?";
pub(super) const ADD: &str = "INSERT INTO fusion_uses(sequence,component,sample) VALUES(?,?,?)";
pub(super) const DOCUMENTS: &str = "SELECT d.summary,d.actor,d.imported_at FROM fusion_heads h
    JOIN fusion_documents d ON d.sequence=h.sequence ORDER BY h.document";
pub(super) const SAMPLES: &str = "SELECT component,sample,max(sequence)
    FROM fusion_uses GROUP BY component";
pub(super) const SAMPLE: &str = "SELECT sample FROM fusion_uses WHERE component=?
    ORDER BY sequence DESC LIMIT 1";
pub(super) const DECISIONS: &str = "SELECT d.component,d.revision,d.choice,d.actor,d.changed_at
    FROM json_each(?) ids JOIN fusion_decisions d ON d.component=ids.value
    AND d.revision=(SELECT max(revision) FROM fusion_decisions WHERE component=ids.value)";
pub(super) const RECORD: &str = "INSERT INTO fusion_decisions(component,revision,actor,choice)
    VALUES(?,?,?,?) RETURNING changed_at";
pub(super) const PRODUCTS: &str = "SELECT p.spec,c.sheet FROM products p
    LEFT JOIN catalog_revisions c ON c.sequence=(
        SELECT sequence FROM catalog_revisions WHERE product_id=p.id ORDER BY revision DESC LIMIT 1)
    WHERE EXISTS (SELECT 1 FROM inventory i WHERE i.product_id=p.id AND NOT json_extract(i.state,'$.retired'))";

#[derive(FromRow)]
struct Card {
    summary: String,
    actor: String,
    imported_at: String,
}

impl Card {
    fn decode(self) -> Result<SavedDocument, Error> {
        Ok(SavedDocument {
            summary: serde_json::from_str(&self.summary)?,
            actor: self.actor,
            imported_at: self.imported_at,
        })
    }
}

#[derive(FromRow)]
struct Version {
    #[sqlx(flatten)]
    card: Card,
    body: String,
}

#[derive(FromRow)]
struct Review {
    component: String,
    revision: i64,
    actor: String,
    changed_at: String,
    choice: String,
}

async fn decisions(
    db: &mut SqliteConnection,
    ids: &[String],
) -> Result<BTreeMap<String, DecisionRecord>, Error> {
    let mut result = BTreeMap::new();
    let keys: BTreeSet<_> = ids.iter().collect();
    for row in sqlx::query_as::<_, Review>(DECISIONS)
        .bind(serde_json::to_string(&keys)?)
        .fetch_all(db)
        .await?
    {
        result.insert(
            row.component.clone(),
            DecisionRecord {
                id: row.component,
                revision: row.revision,
                actor: row.actor,
                changed_at: row.changed_at,
                choice: serde_json::from_str(&row.choice)?,
            },
        );
    }
    Ok(result)
}

// A part-specific, reviewed Fusion library can document the manufacturer's
// CAM vendor and ordering code even if the supplier printed another SKU.
// Only cache fields from a verified immutable blob. Re-check the live sheet,
// role, source and identity every time. A missing file is never evidence.
#[derive(Clone, Default)]
pub(super) struct LibraryFiles(Arc<RwLock<BTreeMap<String, Option<LibraryPart>>>>);

#[derive(Deserialize)]
struct ToolFile {
    data: Vec<LibraryPart>,
}
#[derive(Clone, Deserialize)]
struct LibraryPart {
    vendor: String,
    #[serde(rename = "product-id")]
    part: String,
    #[serde(rename = "type")]
    kind: String,
}

impl LibraryFiles {
    async fn part(&self, assets: &Assets, blob: &Blob) -> Option<LibraryPart> {
        if blob.format != Format::Fusion || blob.bytes > MAX_DOCUMENT as u64 {
            return None;
        }
        if let Some(part) = self.0.read().await.get(&blob.sha256) {
            return part.clone();
        }
        let file = assets.verified(blob).await.ok()?;
        let mut bytes = Vec::new();
        file.take(blob.bytes + 1)
            .read_to_end(&mut bytes)
            .await
            .ok()?;
        if crate::digest(&bytes) != blob.sha256 {
            return None;
        }
        let part = serde_json::from_slice::<ToolFile>(&bytes)
            .ok()
            .and_then(|mut f| {
                if f.data.len() == 1 {
                    f.data.pop()
                } else {
                    None
                }
            });
        self.0
            .write()
            .await
            .insert(blob.sha256.clone(), part.clone());
        part
    }
}

impl Store {
    async fn aliases(&self, sheet: &Sheet) -> Vec<(String, String)> {
        let mut aliases = Vec::new();
        for a in &sheet.files {
            if a.scope == Scope::Part
                && let Some(source) = sheet.sources.get(usize::from(a.source))
                && matches!(
                    source.authority,
                    Authority::CamLibrary | Authority::Manufacturer
                )
                && let Some(sku) = source.part_number.as_deref()
                && let Some(part) = self.3.part(&self.2, &a.file).await
                && part.part.trim().eq_ignore_ascii_case(sku.trim())
            {
                let role = if part.kind == "holder" {
                    Role::Holder
                } else {
                    Role::Cutter
                };
                if role.accepts(&sheet.product) {
                    aliases.push((part.vendor, part.part));
                }
            }
        }
        aliases
    }

    async fn matcher(&self, db: &mut SqliteConnection, aliases: bool) -> Result<Matcher, Error> {
        let mut matcher = Matcher::default();
        for (spec, sheet) in sqlx::query_as::<_, (String, Option<String>)>(PRODUCTS)
            .fetch_all(db)
            .await?
        {
            let p: Product = serde_json::from_str(&spec)?;
            if p.kind != Kind::ToolSet && !matches!(p.kind.role(), Ok("holder" | "cutter")) {
                continue;
            }
            let current = sheet
                .as_deref()
                .map(serde_json::from_str::<Sheet>)
                .transpose()?
                .filter(|s| s.product == Identity::from(&p) && s.profile.agrees_with(&p.geometry));
            if p.kind == Kind::ToolSet {
                if let Some(sheet) = current {
                    matcher.reference_kit(&sheet);
                }
                continue;
            }
            if let Some(sheet) = current {
                matcher.reference_numbers(&sheet);
                let codes = if aliases {
                    self.aliases(&sheet).await
                } else {
                    Vec::new()
                };
                matcher.insert(p, Some(sheet.profile), codes);
            } else {
                matcher.insert(p, None, Vec::new());
            }
        }
        Ok(matcher)
    }

    pub async fn import_fusion(
        &self,
        auth: Write<'_>,
        document: &CamDocument,
    ) -> Result<SavedDocument, Error> {
        document.validate()?;
        let body = serde_json::to_string(document)?;
        if body.len() > MAX_DOCUMENT {
            return Err(Invalid("Fusion document is too large"));
        }
        let keys = document.keys()?;
        let summary = document.summary(&keys)?;
        let actor = auth.actor;
        self.write(auth, ("fusion_document", document), async |db| {
            let id = &summary.id;
            if let Some(prior) = sqlx::query_as::<_, Version>(VERSION)
                .bind(id)
                .bind(document.version)
                .fetch_optional(&mut *db)
                .await?
            {
                if prior.body != body
                    && !document.same_snapshot(&serde_json::from_str(&prior.body)?)
                {
                    return Err(Conflict("different data for a saved Fusion version"));
                }
                return prior.card.decode();
            }
            let previous: Option<(i64, i64)> = sqlx::query_as(HEAD)
                .bind(id)
                .fetch_optional(&mut *db)
                .await?;
            if previous.is_some_and(|(_, version)| version >= document.version) {
                return Err(Conflict("a newer version is already imported"));
            }
            if sqlx::query(KNOWN)
                .bind(id)
                .bind(&document.version_id)
                .fetch_optional(&mut *db)
                .await?
                .is_some()
            {
                return Err(Conflict("Fusion version ID already imported"));
            }
            let (sequence, imported_at): (i64, String) = sqlx::query_as(SAVE)
                .bind(id)
                .bind(document.version)
                .bind(&document.version_id)
                .bind(actor)
                .bind(serde_json::to_string(&summary)?)
                .bind(&body)
                .fetch_one(&mut *db)
                .await?;
            if let Some((sequence, _)) = previous {
                sqlx::query(REMOVE).bind(sequence).execute(&mut *db).await?;
            }
            sqlx::query(ADVANCE)
                .bind(id)
                .bind(sequence)
                .execute(&mut *db)
                .await?;
            let mut indexed = BTreeSet::new();
            for (key, c) in keys.iter().zip(&document.components) {
                if indexed.insert(key) {
                    sqlx::query(ADD)
                        .bind(sequence)
                        .bind(key)
                        .bind(serde_json::to_string(c)?)
                        .execute(&mut *db)
                        .await?;
                }
            }
            Ok(SavedDocument {
                summary,
                imported_at,
                actor: actor.into(),
            })
        })
        .await
    }

    async fn resolve_components(
        &self,
        db: &mut SqliteConnection,
        keys: Vec<String>,
        parts: Vec<Component>,
    ) -> Result<Vec<ComponentMatch>, Error> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let decisions = decisions(db, &keys).await?;
        let matcher = self.matcher(db, true).await?;
        Ok(keys
            .into_iter()
            .zip(parts)
            .map(|(id, c)| {
                let choice = decisions.get(&id).cloned();
                matcher.resolve(id, c, choice)
            })
            .collect())
    }

    pub async fn fusion_library(&self) -> Result<Library, Error> {
        let mut tx = self.0.begin().await?;
        let mut documents = sqlx::query_as::<_, Card>(DOCUMENTS)
            .fetch_all(&mut *tx)
            .await?
            .into_iter()
            .map(Card::decode)
            .collect::<Result<Vec<_>, _>>()?;
        documents.sort_by(|a, b| b.imported_at.cmp(&a.imported_at));
        let mut keys = Vec::new();
        let mut parts = Vec::new();
        for (key, sample, _) in sqlx::query_as::<_, (String, String, i64)>(SAMPLES)
            .fetch_all(&mut *tx)
            .await?
        {
            keys.push(key);
            parts.push(serde_json::from_str(&sample)?);
        }
        let components = self.resolve_components(&mut tx, keys, parts).await?;
        tx.commit().await?;
        Ok(Library {
            documents,
            components,
        })
    }

    pub async fn fusion_document(
        &self,
        id: &str,
        version: Option<i64>,
    ) -> Result<DocumentView, Error> {
        check_hash(id)?;
        let mut tx = self.0.begin().await?;
        let version = match version {
            Some(v) => v,
            None => {
                sqlx::query_as::<_, (i64, i64)>(HEAD)
                    .bind(id)
                    .fetch_optional(&mut *tx)
                    .await?
                    .ok_or(NotFound)?
                    .1
            }
        };
        let row = sqlx::query_as::<_, Version>(VERSION)
            .bind(id)
            .bind(version)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(NotFound)?;
        let document: CamDocument = serde_json::from_str(&row.body)?;
        let matches = self
            .resolve_components(&mut tx, document.keys()?, document.components.clone())
            .await?;
        tx.commit().await?;
        Ok(DocumentView {
            saved: row.card.decode()?,
            document,
            matches,
        })
    }

    pub async fn decide_fusion(
        &self,
        auth: Write<'_>,
        id: &str,
        expected: i64,
        choice: &Choice,
    ) -> Result<DecisionRecord, Error> {
        check_hash(id)?;
        let actor = auth.actor;
        self.write(
            auth,
            ("fusion_decision", id, expected, choice),
            async |db| {
                let sample: String = sqlx::query_scalar(SAMPLE)
                    .bind(id)
                    .fetch_optional(&mut *db)
                    .await?
                    .ok_or(NotFound)?;
                let last = decisions(db, &[id.to_owned()])
                    .await?
                    .get(id)
                    .map_or(0, |r| r.revision);
                if last != expected {
                    return Err(Revision);
                }
                if let Choice::Link { product } = choice {
                    self.matcher(db, false)
                        .await?
                        .check(&serde_json::from_str(&sample)?, product)?;
                }
                let revision = last.checked_add(1).ok_or(Revision)?;
                let changed_at = sqlx::query_scalar(RECORD)
                    .bind(id)
                    .bind(revision)
                    .bind(actor)
                    .bind(serde_json::to_string(choice)?)
                    .fetch_one(&mut *db)
                    .await?;
                Ok(DecisionRecord {
                    id: id.into(),
                    revision,
                    actor: actor.into(),
                    changed_at,
                    choice: choice.clone(),
                })
            },
        )
        .await
    }
}
