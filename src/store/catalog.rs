use sqlx::FromRow;
use tokio::fs::File;

use crate::{
    assets::{Blob, check_hash},
    catalog::{
        Candidate, CatalogChanges, Fit, FitQuery, Identity, ProductCatalog, Publication, Record,
        Sheet,
    },
    error::Error::{self, Conflict, Invalid, NotFound, Revision},
    model::{self, Product},
    store::{Store, Write, product},
};

pub(super) const CURRENT: &str =
    "SELECT sequence,revision,actor,published_at,sheet FROM catalog_revisions
    WHERE product_id=? ORDER BY revision DESC LIMIT 1";
pub(super) const HISTORY: &str =
    "SELECT sequence,revision,actor,published_at,sheet FROM catalog_revisions
    WHERE sequence>? ORDER BY sequence LIMIT ?";
pub(super) const PUBLISH: &str =
    "INSERT INTO catalog_revisions(product_id,revision,actor,sheet) VALUES(?,?,?,?)";
pub(super) const REMEMBER: &str =
    "INSERT INTO catalog_blobs(sha256,bytes,format) VALUES(?,?,?) ON CONFLICT(sha256) DO NOTHING";
pub(super) const BLOB: &str = "SELECT bytes,format FROM catalog_blobs WHERE sha256=?";
pub(super) const PUBLISHED: &str = "SELECT sha256 FROM catalog_blobs";
// One indexed lookup per active product. Never deserialize every old version,
// attachment or property to find a shank diameter.
pub(super) const PROFILES:&str="WITH active AS (
    SELECT product_id,sum(json_extract(state,'$.available')) AS available,
        max(json_extract(state,'$.needs_count')) AS needs_count
    FROM inventory WHERE NOT json_extract(state,'$.retired') GROUP BY product_id)
    SELECT p.spec,active.available,active.needs_count,c.revision,json_extract(c.sheet,'$.product') AS identity,
        json_extract(c.sheet,'$.profile') AS profile
    FROM active JOIN products p ON p.id=active.product_id
    LEFT JOIN catalog_revisions c ON c.sequence=(
        SELECT sequence FROM catalog_revisions WHERE product_id=p.id ORDER BY revision DESC LIMIT 1)";

#[derive(FromRow)]
struct Row {
    sequence: i64,
    revision: i64,
    actor: String,
    published_at: String,
    sheet: String,
}
impl Row {
    fn decode(self) -> Result<Record, Error> {
        Ok(Record {
            sequence: self.sequence,
            revision: self.revision,
            actor: self.actor,
            published_at: self.published_at,
            sheet: serde_json::from_str(&self.sheet)?,
        })
    }
}

#[derive(FromRow)]
struct ProfileRow {
    spec: String,
    available: i64,
    needs_count: bool,
    revision: Option<i64>,
    identity: Option<String>,
    profile: Option<String>,
}

impl Store {
    pub async fn catalog(&self, id: &str) -> Result<ProductCatalog, Error> {
        model::identifier(id)?;
        let mut tx = self.0.begin().await?;
        let current = product(&mut tx, id).await?.ok_or(NotFound)?;
        let row = sqlx::query_as::<_, Row>(CURRENT)
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
        tx.commit().await?;
        let entry = row.map(Row::decode).transpose()?;
        let stale = entry.as_ref().is_some_and(|r| {
            r.sheet.product != Identity::from(&current)
                || !r.sheet.profile.agrees_with(&current.geometry)
        });
        Ok(ProductCatalog {
            revision: entry.as_ref().map_or(0, |r| r.revision),
            stale,
            entry: entry.filter(|_| !stale),
        })
    }

    pub async fn publish(
        &self,
        auth: Write<'_>,
        id: &str,
        expected: i64,
        sheet: &Sheet,
    ) -> Result<Publication, Error> {
        sheet.validate()?;
        if sheet.product.id != id || expected < 0 {
            return Err(Invalid("wrong product or revision"));
        }
        for attachment in &sheet.files {
            self.2.verified(&attachment.file).await?;
        }
        let actor = auth.actor;
        self.write(auth, ("publish", id, expected, sheet), async |db| {
            let current = product(db, id).await?.ok_or(NotFound)?;
            if sheet.product != Identity::from(&current) {
                return Err(Conflict("catalog does not describe this product"));
            }
            if !sheet.profile.agrees_with(&current.geometry) {
                return Err(Conflict("catalog contradicts verified geometry"));
            }
            let last = sqlx::query_as::<_, Row>(CURRENT)
                .bind(id)
                .fetch_optional(&mut *db)
                .await?;
            if last.as_ref().map_or(0, |r| r.revision) != expected {
                return Err(Revision);
            }
            let body = serde_json::to_string(sheet)?;
            if let Some(row) = last
                && row.sheet == body
            {
                return Ok(Publication {
                    product_id: id.to_string(),
                    revision: row.revision,
                    sequence: row.sequence,
                });
            }
            for a in &sheet.files {
                sqlx::query(REMEMBER)
                    .bind(&a.file.sha256)
                    .bind(i64::try_from(a.file.bytes).map_err(|_| Error::Capacity)?)
                    .bind(serde_json::to_string(&a.file.format)?)
                    .execute(&mut *db)
                    .await?;
            }
            let revision = expected.checked_add(1).ok_or(Revision)?;
            let sequence = sqlx::query(PUBLISH)
                .bind(id)
                .bind(revision)
                .bind(actor)
                .bind(body)
                .execute(&mut *db)
                .await?
                .last_insert_rowid();
            Ok(Publication {
                product_id: id.to_string(),
                revision,
                sequence,
            })
        })
        .await
    }

    pub async fn download(&self, digest: &str) -> Result<(Blob, File), Error> {
        check_hash(digest)?;
        let (bytes, format): (i64, String) = sqlx::query_as(BLOB)
            .bind(digest)
            .fetch_optional(&self.0)
            .await?
            .ok_or(NotFound)?;
        let file = Blob {
            sha256: digest.to_owned(),
            bytes: u64::try_from(bytes).map_err(|_| Error::Capacity)?,
            format: serde_json::from_str(&format)?,
        };
        let reader = self.2.verified(&file).await?;
        Ok((file, reader))
    }

    pub async fn catalog_changes(&self, after: i64, limit: u32) -> Result<CatalogChanges, Error> {
        if after < 0 || !(1..=100).contains(&limit) {
            return Err(Invalid("invalid catalog cursor or limit"));
        }
        let mut rows = sqlx::query_as::<_, Row>(HISTORY)
            .bind(after)
            .bind(i64::from(limit) + 1)
            .fetch_all(&self.0)
            .await?;
        let has_more = rows.len() > limit as usize;
        rows.truncate(limit as usize);
        Ok(CatalogChanges {
            next_cursor: rows.last().map_or(after, |r| r.sequence),
            has_more,
            entries: rows
                .into_iter()
                .map(Row::decode)
                .collect::<Result<_, _>>()?,
        })
    }

    pub async fn fit(&self, query: &FitQuery) -> Result<Fit, Error> {
        query.validate()?;
        let rows = sqlx::query_as::<_, ProfileRow>(PROFILES)
            .fetch_all(&self.0)
            .await?;
        let mut candidates = Vec::new();
        let mut unchecked = 0;
        for row in rows {
            let product: Product = serde_json::from_str(&row.spec)?;
            if !query.includes(product.kind) {
                continue;
            }
            let current = Identity::from(&product);
            if let (Some(id), Some(revision), Some(body)) =
                (row.identity, row.revision, row.profile)
                && serde_json::from_str::<Identity>(&id)? == current
            {
                let profile: crate::catalog::Profile = serde_json::from_str(&body)?;
                if !profile.agrees_with(&product.geometry) {
                    unchecked += 1;
                    continue;
                }
                candidates.push((
                    Candidate {
                        product: current,
                        revision,
                        available: row.available,
                        needs_count: row.needs_count,
                        measurements: vec![],
                        matched_interfaces: vec![],
                    },
                    profile,
                ));
            } else {
                unchecked += 1;
            }
        }
        query.screen(candidates, unchecked, self.directory().snapshot().await)
    }
}
