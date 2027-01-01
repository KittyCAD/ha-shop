use std::{collections::BTreeSet, path::Path, time::Duration};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sqlx::{
    FromRow, SqliteConnection, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
};

use crate::{
    VERSION,
    assets::{Assets, DEFAULT_BUDGET},
    error::Error::{self, Conflict, Invalid, NotFound, Revision},
    haas::{Directory, Fleet, MachineTools},
    model::{
        self, Action, Changes, CreateItem, Event, Filter, Item, Product, RecordEvent, Snapshot,
        Stock, Summary,
    },
    ramp::{Apply, Decision, Preview, Proposed, RampBatch},
};

mod catalog;
mod fusion;
mod provenance;

#[derive(Clone)]
pub struct Store(
    SqlitePool,
    Directory,
    pub(crate) Assets,
    fusion::LibraryFiles,
);

#[derive(FromRow)]
struct ItemRow {
    id: String,
    revision: i64,
    spec: String,
    state: String,
    positions: String,
    unslotted: String,
}
impl ItemRow {
    fn decode(self) -> Result<Item, Error> {
        Ok(Item {
            id: self.id,
            revision: self.revision,
            product: serde_json::from_str(&self.spec)?,
            stock: serde_json::from_str(&self.state)?,
            mounts: serde_json::from_str(&self.positions)?,
            unslotted: serde_json::from_str(&self.unslotted)?,
        })
    }
}

// Keep the item at the root: pre-0.4 snapshots, undo and older readers can
// all read the same record. A swap alone cannot be inferred from a snapshot.
#[derive(Serialize, Deserialize)]
struct EventSnapshot<T> {
    #[serde(flatten)]
    item: T,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target: Option<model::Location>,
}

#[derive(FromRow)]
struct EventRow {
    sequence: i64,
    occurred_at: String,
    actor: String,
    action: String,
    note: Option<String>,
    snapshot: String,
}
impl EventRow {
    fn decode(self) -> Result<Event, Error> {
        let snapshot: EventSnapshot<Item> = serde_json::from_str(&self.snapshot)?;
        Ok(Event {
            sequence: self.sequence,
            occurred_at: self.occurred_at,
            actor: self.actor,
            action: self.action,
            note: self.note,
            item: snapshot.item,
            target: snapshot.target,
        })
    }
}

const SINGLE: &str = "SELECT * FROM inventory_view WHERE id=?";
const ALL: &str = "SELECT * FROM inventory_view ORDER BY id";
const MOUNTED: &str = "SELECT * FROM inventory_view WHERE id IN (
    SELECT item_id FROM mounts WHERE machine_id=?1 UNION ALL
    SELECT item_id FROM unslotted WHERE machine_id=?1) ORDER BY id";
const ADD_UNSLOTTED: &str = "INSERT INTO unslotted(machine_id,item_id) VALUES(?,?)";
const DELETE_UNSLOTTED: &str = "DELETE FROM unslotted WHERE machine_id=? AND item_id=?";
const SAME_SERIAL: &str = "SELECT json_extract(state,'$.details.serial') FROM inventory
    WHERE product_id=? AND id<>? AND json_extract(state,'$.details.serial') IS NOT NULL";
const HISTORY: &str = "SELECT sequence, occurred_at, actor, action, note, snapshot FROM events WHERE item_id=? AND sequence>? ORDER BY sequence LIMIT ?";
const FEED: &str = "SELECT sequence, occurred_at, actor, action, note, snapshot FROM events WHERE sequence>? ORDER BY sequence LIMIT ?";
const LAST_TWO: &str = "SELECT sequence, occurred_at, actor, action, note, snapshot FROM events WHERE item_id=? ORDER BY sequence DESC LIMIT 2";
const FIND_LINE: &str = "SELECT l.source_key,l.fingerprint,l.item_id,s.original_key,
    s.receipt_key,s.line_index,s.line_key,s.scan_key,s.purchase_key
    FROM ramp_lines l LEFT JOIN ramp_sources s ON s.source_key=l.source_key
    WHERE l.source_key=?";
const REPLAY: &str = "SELECT fingerprint,response FROM operations WHERE actor=? AND key=?";
const FIND_PRODUCT: &str = "SELECT spec FROM products WHERE id=?";
const FIND_PART: &str = "SELECT id FROM products WHERE part_key=?";
const STOCK_IDS: &str = "SELECT id FROM inventory WHERE product_id=? ORDER BY id";

const READY: &str = "SELECT 1 FROM inventory LIMIT 1";
const SAVE_REPLAY: &str = "INSERT INTO operations(actor,key,fingerprint,response) VALUES(?,?,?,?)";
const CURSOR: &str = "SELECT coalesce(max(sequence),0) FROM events";
const EDIT_PRODUCT: &str = "UPDATE products SET spec=?,part_key=? WHERE id=?";
const ADD_PRODUCT: &str = "INSERT INTO products(id,part_key,spec) VALUES(?,?,?)";
const ADD_STOCK: &str = "INSERT INTO inventory(id,product_id,revision,state) VALUES(?,?,1,?)";
const UPDATE_STOCK: &str = "UPDATE inventory SET revision=?,state=? WHERE id=?";
const UNMOUNT: &str = "DELETE FROM mounts WHERE machine_id=? AND slot=? AND role=? AND item_id=?";
const MOUNT: &str =
    "INSERT INTO mounts(machine_id,slot,role,item_id,paired_type) VALUES(?,?,?,?,?)";
const APPEND: &str = "INSERT INTO events(item_id,actor,action,note,snapshot) VALUES(?,?,?,?,?)";
const REMEMBER_LINE: &str = "INSERT INTO ramp_lines(source_key,fingerprint,item_id) VALUES(?,?,?)";

pub struct Write<'a> {
    pub actor: &'a str,
    pub key: &'a str,
}

/// Both guard the first write. Only an explicit revision is part of the
/// caller's intent: the HA bridge can read a newer ETag on the same retry.
pub enum EventRevision {
    Explicit(i64),
    BridgeLookup(i64),
}

impl From<i64> for EventRevision {
    fn from(value: i64) -> Self {
        Self::Explicit(value)
    }
}

impl Store {
    pub async fn open(path: &Path) -> Result<Self, Error> {
        Self::open_with_budget(path, DEFAULT_BUDGET).await
    }
    pub async fn open_with_budget(path: &Path, budget: u64) -> Result<Self, Error> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true)
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(Duration::from_secs(10));
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(options)
            .await?;
        sqlx::migrate!().run(&pool).await?;
        let published: BTreeSet<String> = sqlx::query_scalar(catalog::PUBLISHED)
            .fetch_all(&pool)
            .await?
            .into_iter()
            .collect();
        Ok(Self(
            pool,
            Directory::default(),
            Assets::open(path, budget, &published).await?,
            fusion::LibraryFiles::default(),
        ))
    }
    pub fn directory(&self) -> &Directory {
        &self.1
    }
    pub fn directory_mut(&mut self) -> &mut Directory {
        &mut self.1
    }
    pub async fn close(&self) {
        self.0.close().await;
    }
    pub async fn ready(&self) -> Result<(), Error> {
        sqlx::query(READY).fetch_optional(&self.0).await?;
        Ok(())
    }

    // Acquire the SQLite writer before inspecting revisions or deduplication keys.
    // A retry after a lost response returns the original answer, even if stock changed.
    async fn write<T: Serialize + DeserializeOwned>(
        &self,
        auth: Write<'_>,
        input: impl Serialize,
        change: impl AsyncFnOnce(&mut SqliteConnection) -> Result<T, Error>,
    ) -> Result<T, Error> {
        model::text(auth.actor, 128)?;
        model::identifier(auth.key)?;
        let fingerprint = crate::digest(serde_json::to_vec(&input)?);
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let saved: Option<(String, String)> = sqlx::query_as(REPLAY)
            .bind(auth.actor)
            .bind(auth.key)
            .fetch_optional(&mut *tx)
            .await?;
        if let Some((prior, response)) = saved {
            if prior != fingerprint {
                return Err(Conflict(
                    "idempotency key already used for a different request",
                ));
            }
            tx.commit().await?;
            return Ok(serde_json::from_str(&response)?);
        }
        let result = change(&mut tx).await?;
        sqlx::query(SAVE_REPLAY)
            .bind(auth.actor)
            .bind(auth.key)
            .bind(fingerprint)
            .bind(serde_json::to_string(&result)?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(result)
    }

    pub async fn snapshot(&self, filter: &Filter) -> Result<Snapshot, Error> {
        let mut tx = self.0.begin().await?;
        let cursor: i64 = sqlx::query_scalar(CURSOR).fetch_one(&mut *tx).await?;
        let rows = sqlx::query_as::<_, ItemRow>(ALL)
            .fetch_all(&mut *tx)
            .await?;
        tx.commit().await?;
        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            let item = row.decode()?;
            if item.matches(filter) {
                items.push(item);
            }
        }
        Ok(Snapshot {
            version: VERSION.into(),
            cursor,
            items,
        })
    }
    pub async fn summary(&self) -> Result<Summary, Error> {
        let rows = self.snapshot(&Filter::default()).await?.items;
        Ok(Summary {
            version: VERSION.into(),
            records: rows.len(),
            available: rows.iter().map(|i| u64::from(i.stock.available)).sum(),
            mounted: rows.iter().map(Item::mounted).sum(),
            broken: rows.iter().map(|i| u64::from(i.stock.broken)).sum(),
            needs_count: rows.iter().filter(|i| i.stock.needs_count).count(),
            low_stock: rows
                .iter()
                .filter(|i| {
                    i.stock
                        .details
                        .minimum
                        .is_some_and(|min| i.stock.available < min)
                })
                .count(),
            reorder_requests: rows.iter().filter(|i| i.stock.reorder_requested).count(),
        })
    }
    pub async fn get(&self, id: &str) -> Result<Item, Error> {
        get(&mut *self.0.acquire().await?, id).await
    }
    pub async fn product(&self, id: &str) -> Result<Product, Error> {
        product(&mut *self.0.acquire().await?, id)
            .await?
            .ok_or(NotFound)
    }
    pub async fn tools(&self, id: &str) -> Result<MachineTools, Error> {
        model::identifier(id)?;
        let paired = sqlx::query_as::<_, ItemRow>(MOUNTED)
            .bind(id)
            .fetch_all(&self.0)
            .await?
            .into_iter()
            .map(ItemRow::decode)
            .collect::<Result<Vec<_>, _>>()?;
        self.directory().snapshot().await.with_pairings(id, paired)
    }
    pub async fn changes(
        &self,
        id: Option<&str>,
        after: i64,
        limit: u32,
    ) -> Result<Changes, Error> {
        if after < 0 || !(1..=200).contains(&limit) {
            return Err(Invalid("invalid cursor or limit"));
        }
        let query = if let Some(id) = id {
            sqlx::query_as::<_, EventRow>(HISTORY).bind(id)
        } else {
            sqlx::query_as::<_, EventRow>(FEED)
        };
        let mut rows = query
            .bind(after)
            .bind(i64::from(limit) + 1)
            .fetch_all(&self.0)
            .await?;
        let has_more = rows.len() > limit as usize;
        rows.truncate(limit as usize);
        let next_cursor = rows.last().map_or(after, |e| e.sequence);
        Ok(Changes {
            events: rows
                .into_iter()
                .map(EventRow::decode)
                .collect::<Result<_, _>>()?,
            next_cursor,
            has_more,
        })
    }

    pub async fn create(&self, auth: Write<'_>, body: &CreateItem) -> Result<Item, Error> {
        let actor = auth.actor;
        self.write(auth, ("create", body), async |db| {
            if body.quantity > 0 {
                model::quantity(body.quantity)?;
            }
            let item = Item {
                id: body.id.clone(),
                product: body.product.clone(),
                revision: 1,
                mounts: vec![],
                unslotted: BTreeSet::new(),
                stock: Stock {
                    details: body.details.clone(),
                    available: body.quantity,
                    ..Stock::default()
                },
            };
            insert(db, &item).await?;
            log(db, &item, actor, "created", None).await?;
            Ok(item)
        })
        .await
    }

    pub async fn record(
        &self,
        auth: Write<'_>,
        id: &str,
        revision: impl Into<EventRevision>,
        body: &RecordEvent,
    ) -> Result<Item, Error> {
        let (revision, supplied) = match revision.into() {
            EventRevision::Explicit(n) => (n, Some(n)),
            EventRevision::BridgeLookup(n) if matches!(body.change, Action::Break { .. }) => {
                (n, None)
            }
            EventRevision::BridgeLookup(_) => {
                return Err(Invalid("only HA break reports can infer a revision"));
            }
        };
        let actor = auth.actor;
        self.write(auth, ("event", id, supplied, body), async |db| {
            if let Some(note) = &body.note {
                model::text(note, 500)?;
            }
            let mut item = get(db, id).await?;
            if item.revision != revision {
                return Err(Revision);
            }
            let serial = item.stock.details.serial.clone();
            let mounts = item.mounts.clone();
            let unslotted = item.unslotted.clone();
            if body.expected_tool.is_some()
                && !matches!(
                    &body.change,
                    Action::AssignSlot { .. }
                        | Action::ConfirmSlot { .. }
                        | Action::Install {
                            mount: model::Location { slot: Some(_), .. }
                        }
                        | Action::ReplaceBroken {
                            mount: model::Location { slot: Some(_), .. }
                        }
                        | Action::AlreadyInstalled {
                            mount: model::Location { slot: Some(_), .. }
                        }
                )
            {
                return Err(Invalid("a reported tool requires a numbered placement"));
            }
            if let Action::ReplaceBroken { mount } = &body.change {
                // A swap keeps the same mount row, so set_mounts won't run.
                let fleet = self.directory().snapshot().await;
                if let Some(position) = mount.numbered()? {
                    let current = fleet.placement_type(
                        &position,
                        item.product.kind.role()?,
                        body.expected_tool.as_ref(),
                    )?;
                    if current.is_some()
                        && item
                            .mounts
                            .iter()
                            .any(|m| m.position == position && m.paired_type != current)
                    {
                        return Err(Conflict("check the reported cutter before replacing it"));
                    }
                } else {
                    fleet.enrolled(&mount.machine_id)?;
                }
            }
            let action = if let Action::Undo { sequence } = &body.change {
                let rows = sqlx::query_as::<_, EventRow>(LAST_TWO)
                    .bind(id)
                    .fetch_all(&mut *db)
                    .await?;
                let [latest, prior] = rows.as_slice() else {
                    return Err(Conflict("no change to undo"));
                };
                if latest.sequence != *sequence
                    || matches!(latest.action.as_str(), "purchased" | "undo" | "revised")
                {
                    return Err(Conflict(
                        "only the most recent operator action can be undone",
                    ));
                }
                let previous: Item = serde_json::from_str(&prior.snapshot)?;
                item.stock = previous.stock;
                item.mounts = previous.mounts;
                item.unslotted = previous.unslotted;
                "undo"
            } else if let Action::ConfirmSlot { mount } = &body.change {
                item.confirm_slot(mount, body.expected_tool.as_ref())?;
                "slot_confirmed"
            } else {
                item.apply(&body.change)?
            };
            // An older deployment may have allowed duplicate serials. Never
            // strand a broken piece or prevent a return while reconciling them.
            if serial != item.stock.details.serial
                || item.mounted() > mounts.len() + unslotted.len()
            {
                check_serial(db, &item).await?;
            }
            if item.mounts != mounts || item.unslotted != unslotted {
                let fleet = self.directory().snapshot().await;
                set_unslotted(db, &item, &unslotted, &fleet).await?;
                set_mounts(db, &mut item, &mounts, &fleet, body).await?;
            }
            update(db, &mut item).await?;
            log(db, &item, actor, action, Some(body)).await?;
            Ok(item)
        })
        .await
    }

    /// If-Match is the revision of the selected stock record. A shared product
    /// revision invalidates every dependent record and appears in the change feed.
    pub async fn revise(
        &self,
        auth: Write<'_>,
        id: &str,
        revision: i64,
        spec: &Product,
    ) -> Result<Item, Error> {
        let actor = auth.actor;
        self.write(auth, ("revise", id, revision, spec), async |db| {
            spec.validate()?;
            let current = get(db, id).await?;
            if current.revision != revision {
                return Err(Revision);
            }
            if spec.id != current.product.id {
                return Err(Conflict("product ID cannot change"));
            }
            let ids: Vec<String> = sqlx::query_scalar(STOCK_IDS)
                .bind(&spec.id)
                .fetch_all(&mut *db)
                .await?;
            if current.product.kind != spec.kind {
                for stock_id in &ids {
                    if get(db, stock_id).await?.mounted() > 0 {
                        return Err(Conflict("remove mounts before changing the category"));
                    }
                }
            }
            sqlx::query(EDIT_PRODUCT)
                .bind(serde_json::to_string(spec)?)
                .bind(spec.part_key())
                .bind(&spec.id)
                .execute(&mut *db)
                .await
                .map_err(conflict)?;
            for stock_id in ids {
                let mut item = get(db, &stock_id).await?;
                update(db, &mut item).await?;
                log(db, &item, actor, "revised", None).await?;
            }
            get(db, id).await
        })
        .await
    }

    pub async fn preview(&self, batch: &RampBatch) -> Result<Preview, Error> {
        // Run exactly the same decisions as apply, including duplicates within
        // this batch, then roll everything back. No preview tokens are stored.
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let preview = intake(&mut tx, batch, "preview").await?;
        tx.rollback().await?;
        Ok(preview)
    }
    pub async fn import(&self, auth: Write<'_>, body: &Apply) -> Result<Preview, Error> {
        let actor = auth.actor;
        self.write(auth, ("ramp", body), async |db| {
            let result = intake(db, &body.batch, actor).await?;
            if result.review != body.review {
                return Err(Conflict("inventory changed, preview the import again"));
            }
            if result
                .lines
                .iter()
                .any(|line| line.decision == Decision::Conflict)
            {
                return Err(Conflict("resolve conflicting Ramp lines before applying"));
            }
            Ok(result)
        })
        .await
    }
}

fn conflict(e: sqlx::Error) -> Error {
    if e.as_database_error()
        .is_some_and(|d| d.is_unique_violation())
    {
        Conflict("ID, part number or machine slot is already in use")
    } else {
        e.into()
    }
}
async fn get(db: &mut SqliteConnection, id: &str) -> Result<Item, Error> {
    sqlx::query_as::<_, ItemRow>(SINGLE)
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or(NotFound)?
        .decode()
}
async fn product(db: &mut SqliteConnection, id: &str) -> Result<Option<Product>, Error> {
    let value: Option<String> = sqlx::query_scalar(FIND_PRODUCT)
        .bind(id)
        .fetch_optional(db)
        .await?;
    Ok(value.as_deref().map(serde_json::from_str).transpose()?)
}
async fn check_serial(db: &mut SqliteConnection, item: &Item) -> Result<(), Error> {
    if let Some(serial) = &item.stock.details.serial
        && sqlx::query_scalar::<_, String>(SAME_SERIAL)
            .bind(&item.product.id)
            .bind(&item.id)
            .fetch_all(db)
            .await?
            .iter()
            .any(|other| other.trim() == serial.trim())
    {
        return Err(Conflict(
            "this serial number already belongs to the same product",
        ));
    }
    Ok(())
}
async fn insert(db: &mut SqliteConnection, item: &Item) -> Result<(), Error> {
    item.validate()?;
    check_serial(db, item).await?;
    let p = &item.product;
    if let Some(existing) = product(db, &p.id).await? {
        if existing != *p {
            return Err(Conflict("shared product definition differs"));
        }
    } else {
        sqlx::query(ADD_PRODUCT)
            .bind(&p.id)
            .bind(p.part_key())
            .bind(serde_json::to_string(p)?)
            .execute(&mut *db)
            .await
            .map_err(conflict)?;
    }
    sqlx::query(ADD_STOCK)
        .bind(&item.id)
        .bind(&item.product.id)
        .bind(serde_json::to_string(&item.stock)?)
        .execute(db)
        .await
        .map_err(conflict)?;
    Ok(())
}
async fn update(db: &mut SqliteConnection, item: &mut Item) -> Result<(), Error> {
    item.validate()?;
    item.revision += 1;
    sqlx::query(UPDATE_STOCK)
        .bind(item.revision)
        .bind(serde_json::to_string(&item.stock)?)
        .bind(&item.id)
        .execute(db)
        .await?;
    Ok(())
}
async fn set_unslotted(
    db: &mut SqliteConnection,
    item: &Item,
    prior: &BTreeSet<String>,
    fleet: &Fleet,
) -> Result<(), Error> {
    for id in prior.difference(&item.unslotted) {
        sqlx::query(DELETE_UNSLOTTED)
            .bind(id)
            .bind(&item.id)
            .execute(&mut *db)
            .await?;
    }
    for id in item.unslotted.difference(prior) {
        fleet.enrolled(id)?;
        sqlx::query(ADD_UNSLOTTED)
            .bind(id)
            .bind(&item.id)
            .execute(&mut *db)
            .await
            .map_err(conflict)?;
    }
    Ok(())
}
async fn set_mounts(
    db: &mut SqliteConnection,
    item: &mut Item,
    prior: &[model::Placement],
    fleet: &Fleet,
    event: &RecordEvent,
) -> Result<(), Error> {
    // Removing a broken cutter must still work if another copy is on an
    // unavailable machine. Only validate the positions that are being added.
    if item
        .mounts
        .windows(2)
        .any(|pair| pair[0].position == pair[1].position)
    {
        return Err(Conflict("this slot is already occupied"));
    }
    for m in prior.iter().filter(|m| !item.mounts.contains(m)) {
        sqlx::query(UNMOUNT)
            .bind(&m.machine_id)
            .bind(&m.slot)
            .bind(item.product.kind.role()?)
            .bind(&item.id)
            .execute(&mut *db)
            .await?;
    }
    for m in item.mounts.iter_mut().filter(|m| !prior.contains(m)) {
        let role = item.product.kind.role()?;
        let current = fleet.placement_type(&m.position, role, event.expected_tool.as_ref())?;
        if !matches!(event.change, Action::Undo { .. }) {
            m.paired_type = current;
        }
        sqlx::query(MOUNT)
            .bind(&m.machine_id)
            .bind(&m.slot)
            .bind(role)
            .bind(&item.id)
            .bind(&m.paired_type)
            .execute(&mut *db)
            .await
            .map_err(conflict)?;
    }
    Ok(())
}
async fn log(
    db: &mut SqliteConnection,
    item: &Item,
    actor: &str,
    action: &str,
    event: Option<&RecordEvent>,
) -> Result<(), Error> {
    let target = match event {
        Some(body) => body.change.target()?,
        None => None,
    };
    sqlx::query(APPEND)
        .bind(&item.id)
        .bind(actor)
        .bind(action)
        .bind(event.and_then(|body| body.note.as_deref()))
        .bind(serde_json::to_string(&EventSnapshot { item, target })?)
        .execute(db)
        .await?;
    Ok(())
}

async fn intake(
    db: &mut SqliteConnection,
    batch: &RampBatch,
    actor: &str,
) -> Result<Preview, Error> {
    if batch.lines.is_empty() || batch.lines.len() > 500 {
        return Err(Invalid("submit 1 to 500 Ramp lines"));
    }
    let mut lines = Vec::new();
    let mut versions = Vec::new();
    let attachments =
        provenance::Attachments::new(batch.lines.iter().filter_map(|l| l.source.as_ref()));
    // Resolve existing rows before considering new uploads. The order in
    // which Ramp returns an original and a copy must not decide inventory.
    for line in &batch.lines {
        line.validate()?;
        provenance::attach_purchase(db, line).await?;
    }
    for (index, line) in provenance::receipt_order(&batch.lines) {
        if let Some(prior) = provenance::seen(db, index, line, &attachments).await? {
            lines.push(prior);
            continue;
        }
        let spec = line.definition();
        let found: Option<String> = if let Some(k) = spec.part_key() {
            sqlx::query_scalar(FIND_PART)
                .bind(k)
                .fetch_optional(&mut *db)
                .await?
        } else {
            None
        };
        let target = if let Some(id) = &line.item_id {
            Some(id.clone())
        } else if let Some(pid) = &found {
            let ids: Vec<String> = sqlx::query_scalar(STOCK_IDS)
                .bind(pid)
                .fetch_all(&mut *db)
                .await?;
            if let [id] = ids.as_slice() {
                Some(id.clone())
            } else {
                lines.push(Proposed {
                    index,
                    item_id: pid.clone(),
                    decision: Decision::Conflict,
                    prior_source_key: None,
                });
                continue;
            }
        } else {
            None
        };
        let mut item = if let Some(id) = &target {
            get(db, id).await?
        } else {
            Item {
                id: spec.id.clone(),
                revision: 1,
                product: spec.clone(),
                stock: Stock::default(),
                mounts: vec![],
                unslotted: BTreeSet::new(),
            }
        };
        if item.stock.retired
            || spec.conflicts_with(&item.product)
            || found.as_ref().is_some_and(|id| id != &item.product.id)
            || (line.item_id.is_none() && item.stock.details.serial.is_some())
        {
            lines.push(Proposed {
                index,
                item_id: item.id,
                decision: Decision::Conflict,
                prior_source_key: None,
            });
            continue;
        }
        versions.push(item.revision);
        // Only newly accepted purchases reach this point. Leave legacy pending
        // balances and any earlier line with a missing quantity unresolved.
        if let Some(n) = line.quantity {
            model::add(&mut item.stock.available, n)?;
        } else {
            item.stock.needs_count = true;
        }
        let decision = if target.is_some() {
            update(db, &mut item).await?;
            Decision::Match
        } else {
            insert(db, &item).await?;
            Decision::New
        };
        log(db, &item, actor, "purchased", None).await?;
        provenance::remember(db, line, &item.id, &line.source_key).await?;
        lines.push(Proposed {
            index,
            item_id: item.id,
            decision,
            prior_source_key: None,
        });
    }
    lines.sort_unstable_by_key(|proposal| proposal.index);
    // A pre-upgrade preview authorized pending stock, not usable stock. Bind
    // the new effect to the preview, not the source or retry fingerprints.
    let review = crate::digest(serde_json::to_vec(&(
        "available-v1",
        batch,
        &lines,
        versions,
    ))?);
    Ok(Preview { lines, review })
}

#[cfg(test)]
mod tests;
