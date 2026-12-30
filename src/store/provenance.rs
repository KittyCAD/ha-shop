//! Receipt identity is independent of the catalog. Two orders for the same
//! part are purchases; two uploads of one order are observations of one purchase.
use std::collections::BTreeMap;

use sqlx::{FromRow, SqliteConnection};

use crate::{
    error::Error::{self, Conflict, Invalid},
    ramp::{Checked, Decision, Proposed, RampLine, Resolution, Source, SourceChecks, validate_key},
    store::{FIND_LINE, REMEMBER_LINE, Store, conflict},
};

pub(super) const ATTACH_PURCHASE: &str =
    "UPDATE ramp_sources SET purchase_key=? WHERE source_key=? AND purchase_key IS NULL";
pub(super) const SAME_RECEIPT: &str =
    "SELECT source_key FROM ramp_sources WHERE receipt_key=? AND line_key=? LIMIT 1";
// Use every attachment containing this line. Selecting one by its opaque
// source key can hide a change to the original behind an unchanged alias.
pub(super) const SAME_PURCHASE: &str =
    "SELECT m.original_key, r.receipt_key, r.line_key, r.scan_key
     FROM ramp_sources AS m JOIN ramp_sources AS r ON r.receipt_key=m.receipt_key
     WHERE m.purchase_key=? AND m.line_key=?";
pub(super) const OTHER_ATTACHMENT: &str =
    "SELECT source_key FROM ramp_sources WHERE purchase_key=? AND receipt_key<>? LIMIT 1";
pub(super) const SAVE_SOURCE: &str =
    "INSERT INTO ramp_sources(source_key,original_key,receipt_key,line_index,purchase_key,line_key,scan_key)
    VALUES(?,?,?,?,?,?,?)";

#[derive(FromRow)]
struct Entry {
    source_key: String,
    fingerprint: String,
    item_id: String,
    original_key: Option<String>,
    receipt_key: Option<String>,
    line_index: Option<u32>,
    line_key: Option<String>,
    scan_key: Option<String>,
    purchase_key: Option<String>,
}
impl Entry {
    fn original(&self) -> &str {
        self.original_key.as_deref().unwrap_or(&self.source_key)
    }
    fn unchanged(&self, source: &Source) -> bool {
        self.receipt_key.as_ref() == Some(&source.receipt_key)
            && self.line_index == Some(source.line_index)
            && self.line_key.as_ref() == Some(&source.line_key)
            && self.scan_key.as_ref() == Some(&source.scan_key)
            && source
                .purchase_key
                .as_ref()
                .is_none_or(|key| self.purchase_key.as_ref().is_none_or(|saved| saved == key))
    }
}

async fn lookup(db: &mut SqliteConnection, key: &str) -> Result<Option<Entry>, Error> {
    Ok(sqlx::query_as(FIND_LINE)
        .bind(key)
        .fetch_optional(db)
        .await?)
}
async fn existing(db: &mut SqliteConnection, key: &str) -> Result<Entry, Error> {
    lookup(db, key)
        .await?
        .ok_or(Conflict("unknown Ramp source"))
}

struct Prior {
    entry: Entry,
    decision: Decision,
}
impl Prior {
    fn new(entry: Entry, duplicate: bool) -> Self {
        Self {
            entry,
            decision: if duplicate {
                Decision::Duplicate
            } else {
                Decision::Conflict
            },
        }
    }
}

/// Finish the first attachment before comparing another, even if a client
/// interleaves their rows. Never pull an explicit alias ahead of its target.
pub(super) fn receipt_order(lines: &[RampLine]) -> Vec<(usize, &RampLine)> {
    let mut first = BTreeMap::new();
    let mut ordered = lines.iter().enumerate().collect::<Vec<_>>();
    for (index, line) in &ordered {
        if let Some(source) = &line.source {
            first.entry(&source.receipt_key).or_insert(*index);
        }
    }
    ordered.sort_by_key(|(index, line)| {
        if matches!(line.resolution, Some(Resolution::DuplicateOf { .. })) {
            return *index;
        }
        line.source
            .as_ref()
            .and_then(|s| first.get(&s.receipt_key))
            .copied()
            .unwrap_or(*index)
    });
    ordered
}

#[derive(FromRow)]
struct Observation {
    original_key: String,
    receipt_key: String,
    line_key: String,
    scan_key: String,
}

/// A shared line is not proof of a second scan. Compare all supplied tool
/// observations on an attachment, preserving multiplicity but not OCR order.
pub(super) struct Attachments<'a>(BTreeMap<&'a str, Vec<(&'a str, &'a str)>>);

impl<'a> Attachments<'a> {
    pub(super) fn new(sources: impl Iterator<Item = &'a Source>) -> Self {
        let mut batch = Self(BTreeMap::new());
        for source in sources {
            batch
                .0
                .entry(&source.receipt_key)
                .or_default()
                .push((&source.line_key, &source.scan_key));
        }
        for rows in batch.0.values_mut() {
            rows.sort_unstable();
        }
        batch
    }

    fn matches(&self, source: &Source, stored: &[Observation]) -> bool {
        let Some(rows) = self.0.get(source.receipt_key.as_str()) else {
            return false;
        };
        let mut receipts: BTreeMap<&str, Vec<_>> = BTreeMap::new();
        for entry in stored {
            receipts
                .entry(&entry.receipt_key)
                .or_default()
                .push((entry.line_key.as_str(), entry.scan_key.as_str()));
        }
        // An earlier upload may have gained lines not in the ledger yet.
        receipts.into_iter().all(|(receipt, mut prior)| {
            prior.sort_unstable();
            &prior == rows && self.0.get(receipt).is_none_or(|now| now == rows)
        })
    }
}

// A saved receipt may only acquire a parent on a later live scan. Enrich a
// stable source within the preview/apply transaction, never in a read-only check.
pub(super) async fn attach_purchase(
    db: &mut SqliteConnection,
    line: &RampLine,
) -> Result<(), Error> {
    let Some(source) = &line.source else {
        return Ok(());
    };
    let Some(purchase) = &source.purchase_key else {
        return Ok(());
    };
    let Some(entry) = lookup(db, &line.source_key).await? else {
        return Ok(());
    };
    if entry.scan_key.is_none() && entry.fingerprint == line.fingerprint()? {
        save_source(db, line, entry.original()).await?;
    } else if entry.purchase_key.is_none() && entry.unchanged(source) {
        sqlx::query(ATTACH_PURCHASE)
            .bind(purchase)
            .bind(&line.source_key)
            .execute(db)
            .await?;
    }
    Ok(())
}

// Never infer identity from a SKU alone. The occurrence number in line_key
// keeps identical rows on a single invoice separate even when OCR reorders it.
async fn prior(
    db: &mut SqliteConnection,
    key: &str,
    source: Option<&Source>,
    reviewed: Option<&RampLine>,
    attachments: &Attachments<'_>,
) -> Result<Option<Prior>, Error> {
    let resolution = reviewed.and_then(|line| line.resolution.as_ref());
    if let Some(entry) = lookup(db, key).await? {
        // A changed row at a known receipt position is never a new purchase.
        let same = match reviewed {
            None => source.is_some_and(|s| {
                entry.unchanged(s) && (s.purchase_key.is_none() || entry.purchase_key.is_some())
            }),
            Some(line) => {
                let reviewed_again = line.fingerprint()? == entry.fingerprint;
                match source {
                    Some(s) if entry.scan_key.is_some() => {
                        entry.unchanged(s)
                            && (reviewed_again
                                || (line.item_id.is_none() && line.scan_key() == s.scan_key))
                    }
                    _ => reviewed_again,
                }
            }
        };
        let consistent = match resolution {
            Some(Resolution::DuplicateOf { source_key }) => {
                entry.original() == existing(db, source_key).await?.original()
            }
            Some(Resolution::Distinct) => entry.original() == key,
            None => true,
        };
        return Ok(Some(Prior::new(entry, same && consistent)));
    }
    let Some(source) = source else {
        return Ok(None);
    };
    if let Some(Resolution::DuplicateOf { source_key }) = resolution {
        return Ok(Some(Prior::new(existing(db, source_key).await?, true)));
    }
    // A known row that moved within the same receipt warrants review, not a
    // second silent import. A reviewer can link the new position explicitly.
    if let Some(id) = sqlx::query_scalar::<_, String>(SAME_RECEIPT)
        .bind(&source.receipt_key)
        .bind(&source.line_key)
        .fetch_optional(&mut *db)
        .await?
    {
        return Ok(Some(Prior::new(existing(db, &id).await?, false)));
    }
    let Some(purchase) = &source.purchase_key else {
        return Ok(None);
    };
    if matches!(resolution, Some(Resolution::Distinct)) {
        return Ok(None);
    }
    let peers = sqlx::query_as::<_, Observation>(SAME_PURCHASE)
        .bind(purchase)
        .bind(&source.line_key)
        .fetch_all(&mut *db)
        .await?;
    if let Some(first) = peers.first() {
        let entry = existing(db, &first.original_key).await?;
        let exact = peers.iter().all(|p| p.original_key == first.original_key)
            && reviewed.is_none_or(|l| l.item_id.is_none() && l.scan_key() == source.scan_key)
            && attachments.matches(source, &peers);
        return Ok(Some(Prior::new(entry, exact)));
    }
    // A new attachment on a known payment could be a different delivery, or
    // the same goods with different OCR. Require an explicit decision.
    if let Some(id) = sqlx::query_scalar::<_, String>(OTHER_ATTACHMENT)
        .bind(purchase)
        .bind(&source.receipt_key)
        .fetch_optional(&mut *db)
        .await?
    {
        return Ok(Some(Prior::new(existing(db, &id).await?, false)));
    }
    Ok(None)
}

impl Store {
    pub async fn check_sources(&self, checks: &SourceChecks) -> Result<Checked, Error> {
        if checks.lines.is_empty() || checks.lines.len() > 500 {
            return Err(Invalid("submit 1 to 500 Ramp sources"));
        }
        let mut tx = self.0.begin().await?;
        let attachments = Attachments::new(checks.lines.iter().map(|l| &l.source));
        let mut decisions = Vec::with_capacity(checks.lines.len());
        for check in &checks.lines {
            validate_key(&check.source_key)?;
            check.source.validate()?;
            let found = prior(
                &mut tx,
                &check.source_key,
                Some(&check.source),
                None,
                &attachments,
            )
            .await?;
            decisions.push(found.map_or(Decision::New, |p| p.decision));
        }
        tx.rollback().await?;
        Ok(Checked { decisions })
    }
}

pub(super) async fn seen(
    db: &mut SqliteConnection,
    index: usize,
    line: &RampLine,
    attachments: &Attachments<'_>,
) -> Result<Option<Proposed>, Error> {
    let Some(prior) = prior(
        db,
        &line.source_key,
        line.source.as_ref(),
        Some(line),
        attachments,
    )
    .await?
    else {
        return Ok(None);
    };
    let entry = prior.entry;
    let original = entry.original().to_owned();
    if prior.decision == Decision::Duplicate {
        if line.source_key != entry.source_key {
            remember(db, line, &entry.item_id, &original).await?;
        } else if entry.scan_key.is_none() {
            // Add provenance to an exact legacy match, without a stock event.
            save_source(db, line, &original).await?;
        }
    }
    Ok(Some(Proposed {
        index,
        decision: prior.decision,
        prior_source_key: Some(original),
        item_id: entry.item_id,
    }))
}

pub(super) async fn remember(
    db: &mut SqliteConnection,
    line: &RampLine,
    item: &str,
    original: &str,
) -> Result<(), Error> {
    sqlx::query(REMEMBER_LINE)
        .bind(&line.source_key)
        .bind(line.fingerprint()?)
        .bind(item)
        .execute(&mut *db)
        .await?;
    save_source(db, line, original).await
}

async fn save_source(
    db: &mut SqliteConnection,
    line: &RampLine,
    original: &str,
) -> Result<(), Error> {
    if let Some(source) = &line.source {
        sqlx::query(SAVE_SOURCE)
            .bind(&line.source_key)
            .bind(original)
            .bind(&source.receipt_key)
            .bind(source.line_index)
            .bind(&source.purchase_key)
            .bind(&source.line_key)
            .bind(&source.scan_key)
            .execute(&mut *db)
            .await
            .map_err(conflict)?;
    }
    Ok(())
}
