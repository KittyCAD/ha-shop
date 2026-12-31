use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::Error::{self, Conflict, Invalid};

#[derive(
    Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq, Eq, clap::ValueEnum,
)]
#[serde(rename_all = "snake_case")]
#[value(rename_all = "snake_case")]
pub enum Kind {
    Drill,
    SpotDrill,
    EndMill,
    FaceMill,
    ChamferMill,
    ThreadMill,
    Tap,
    Reamer,
    Insert,
    Holder,
    Collet,
    Extension,
    Vise,
    Jaw,
    Plate,
    Fixture,
    Consumable,
    HandTool,
    PowerTool,
    MeasuringTool,
    ToolSet,
    Accessory,
    Assembly,
    Other,
}

impl Kind {
    pub fn role(self) -> Result<&'static str, Error> {
        match self {
            Self::HandTool
            | Self::PowerTool
            | Self::MeasuringTool
            | Self::ToolSet
            | Self::Accessory
            | Self::Other
            | Self::Consumable => Err(Invalid("item cannot be mounted")),
            Self::Vise | Self::Jaw | Self::Plate | Self::Fixture => Ok("fixture"),
            Self::Holder | Self::Collet | Self::Extension => Ok("holder"),
            _ => Ok("cutter"),
        }
    }
}

/// Physical dimensions are always millimeters. Missing is never interpreted as zero.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Geometry {
    pub diameter_mm: Option<f64>,
    pub length_mm: Option<f64>,
    pub cutting_length_mm: Option<f64>,
    pub shank_mm: Option<f64>,
    pub flutes: Option<u16>,
    pub tip_angle_deg: Option<f64>,
    pub jaw_width_mm: Option<f64>,
    pub clamping_range_mm: Option<f64>,
    pub interface: Option<String>,
    pub material: Option<String>,
    pub verified: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Product {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub manufacturer: Option<String>,
    pub part_number: Option<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub geometry: Geometry,
    pub step_url: Option<String>,
    pub manual_url: Option<String>,
    pub image_url: Option<String>,
    pub reorder_url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Details {
    pub location: Option<String>,
    pub serial: Option<String>,
    pub minimum: Option<u32>,
}

/// Create a bin or one asset. Supply an existing product ID or a new definition.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateItem {
    pub id: String,
    pub product: Product,
    #[serde(default)]
    pub details: Details,
    pub quantity: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Stock {
    pub details: Details,
    pub available: u32,
    pub broken: u32,
    pub pending: u32,
    pub needs_count: bool,
    pub reorder_requested: bool,
    pub retired: bool,
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize, JsonSchema, sqlx::FromRow,
)]
#[serde(deny_unknown_fields)]
pub struct Mount {
    pub machine_id: String,
    pub slot: String,
}

/// A piece physically seen in an enrolled machine. A missing slot refers to
/// its one pending placement, never a wildcard or a spare.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Location {
    pub machine_id: String,
    pub slot: Option<String>,
}
impl Location {
    pub(crate) fn numbered(&self) -> Result<Option<Mount>, Error> {
        identifier(&self.machine_id)?;
        self.slot
            .as_ref()
            .map(|slot| {
                Mount {
                    machine_id: self.machine_id.clone(),
                    slot: slot.clone(),
                }
                .normalized()
            })
            .transpose()
    }
}
impl From<Mount> for Location {
    fn from(mount: Mount) -> Self {
        Self {
            machine_id: mount.machine_id,
            slot: Some(mount.slot),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Placement {
    #[serde(flatten)]
    pub position: Mount,
    /// Reported at pairing time. Never accepted in an install request.
    pub paired_type: Option<String>,
}
impl std::ops::Deref for Placement {
    type Target = Mount;
    fn deref(&self) -> &Self::Target {
        &self.position
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Item {
    pub id: String,
    pub revision: i64,
    pub product: Product,
    pub stock: Stock,
    pub mounts: Vec<Placement>,
    /// Confirmed in these machines, with no known position yet. One per machine.
    #[serde(default)]
    pub unslotted: BTreeSet<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Receive {
        quantity: u32,
    },
    /// Confirm the physical number of usable, unmounted pieces in this bin.
    Count {
        quantity: u32,
    },
    Break {
        mount: Option<Location>,
    },
    /// An identical spare has taken the broken piece's place. One atomic change.
    ReplaceBroken {
        mount: Location,
    },
    Repair,
    Discard,
    /// Move one available piece to a machine, optionally naming its position.
    Install {
        mount: Location,
    },
    /// Record one piece already on a machine. Does not change bin counts.
    AlreadyInstalled {
        mount: Location,
    },
    /// Locate an existing machine-only observation. Does not add a second piece.
    AssignSlot {
        mount: Mount,
    },
    /// Check a saved cutter against a newly reported type without moving stock.
    ConfirmSlot {
        mount: Mount,
    },
    Remove {
        mount: Location,
    },
    Move {
        location: String,
    },
    Update {
        details: Details,
    },
    Reorder,
    Resolve,
    Retire,
    Restore,
    Undo {
        sequence: i64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecordEvent {
    pub change: Action,
    pub note: Option<String>,
    /// When pairing from a live table, require the same reported number and type.
    /// Pocket and spindle moves are immaterial. Omit for a physical observation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_tool: Option<ExpectedTool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExpectedTool {
    /// Null if the selected live row had no type.
    pub tool_type: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Event {
    pub sequence: i64,
    pub occurred_at: String,
    pub actor: String,
    pub action: String,
    pub note: Option<String>,
    /// Specific piece acted on, even when the resulting mounts are unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Location>,
    pub item: Item,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Changes {
    pub events: Vec<Event>,
    pub next_cursor: i64,
    pub has_more: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Snapshot {
    pub version: String,
    pub cursor: i64,
    pub items: Vec<Item>,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Filter {
    pub kind: Option<Kind>,
    pub search: Option<String>,
    pub manufacturer: Option<String>,
    pub available: Option<bool>,
    pub needs_count: Option<bool>,
    pub include_retired: bool,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct Summary {
    pub version: String,
    pub records: usize,
    pub available: u64,
    pub mounted: usize,
    pub broken: u64,
    pub needs_count: usize,
    pub low_stock: usize,
    pub reorder_requests: usize,
}

pub fn text(s: &str, max: usize) -> Result<(), Error> {
    if s.trim().is_empty() || s.len() > max || s.chars().any(char::is_control) {
        return Err(Invalid(
            "text is blank, too long or contains control characters",
        ));
    }
    Ok(())
}
pub fn identifier(s: &str) -> Result<(), Error> {
    if s.is_empty()
        || s.len() > 96
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err(Invalid(
            "IDs must contain 1 to 96 letters, digits, underscores or dashes",
        ));
    }
    Ok(())
}
pub fn quantity(value: u32) -> Result<(), Error> {
    if !(1..=1_000_000).contains(&value) {
        return Err(Invalid("quantity must be between 1 and 1000000"));
    }
    Ok(())
}
pub fn add(to: &mut u32, value: u32) -> Result<(), Error> {
    quantity(value)?;
    *to = to.checked_add(value).ok_or(Invalid("quantity too large"))?;
    Ok(())
}
fn take(from: &mut u32) -> Result<(), Error> {
    *from = from
        .checked_sub(1)
        .ok_or(Conflict("no such piece is available"))?;
    Ok(())
}

impl Product {
    fn normalized(value: &str) -> String {
        value.trim().to_lowercase()
    }

    pub fn part_key(&self) -> Option<String> {
        Some(format!(
            "{}\n{}",
            Self::normalized(self.manufacturer.as_deref()?),
            Self::normalized(self.part_number.as_deref()?)
        ))
    }

    /// Explicit bin choices may fill gaps, but never override a known field.
    pub(crate) fn conflicts_with(&self, other: &Self) -> bool {
        self.kind != other.kind
            || [
                (&self.manufacturer, &other.manufacturer),
                (&self.part_number, &other.part_number),
            ]
            .into_iter()
            .any(|(left, right)| {
                left.as_deref()
                    .zip(right.as_deref())
                    .is_some_and(|(a, b)| Self::normalized(a) != Self::normalized(b))
            })
    }
    pub fn validate(&self) -> Result<(), Error> {
        identifier(&self.id)?;
        text(&self.name, 220)?;
        let g = &self.geometry;
        for s in [
            &self.manufacturer,
            &self.part_number,
            &g.interface,
            &g.material,
        ]
        .into_iter()
        .flatten()
        {
            text(s, 128)?;
        }
        if let Some(s) = &self.description {
            text(s, 2000)?;
        }
        for url in [
            &self.image_url,
            &self.manual_url,
            &self.step_url,
            &self.reorder_url,
        ]
        .into_iter()
        .flatten()
        {
            public_url(url)?;
        }
        for v in [
            g.diameter_mm,
            g.length_mm,
            g.cutting_length_mm,
            g.shank_mm,
            g.jaw_width_mm,
            g.clamping_range_mm,
        ]
        .into_iter()
        .flatten()
        {
            if !v.is_finite() || v <= 0. || v > 1_000_000. {
                return Err(Invalid("dimensions must be positive millimeters"));
            }
        }
        if g.cutting_length_mm
            .zip(g.length_mm)
            .is_some_and(|(a, b)| a > b)
            || g.flutes == Some(0)
            || g.tip_angle_deg
                .is_some_and(|a| !a.is_finite() || a <= 0. || a > 180.)
        {
            return Err(Invalid("inconsistent tool geometry"));
        }
        if g.verified
            && matches!(self.kind, Kind::Drill | Kind::SpotDrill | Kind::EndMill)
            && (g.diameter_mm.is_none()
                || g.length_mm.is_none()
                || g.cutting_length_mm.is_none()
                || g.shank_mm.is_none()
                || g.flutes.is_none()
                || (self.kind != Kind::EndMill && g.tip_angle_deg.is_none()))
        {
            return Err(Invalid(
                "incomplete cutter geometry cannot be marked verified",
            ));
        }
        Ok(())
    }
}

pub(crate) fn public_url(url: &str) -> Result<(), Error> {
    text(url, 1024)?;
    let parsed = reqwest::Url::parse(url).map_err(|_| Invalid("invalid resource URL"))?;
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(Invalid(
            "use public HTTPS resource links without credentials or query parameters",
        ));
    }
    Ok(())
}

impl Action {
    pub(crate) fn target(&self) -> Result<Option<Location>, Error> {
        let mount = match self {
            Self::Break { mount: Some(mount) }
            | Self::ReplaceBroken { mount }
            | Self::Install { mount }
            | Self::AlreadyInstalled { mount }
            | Self::Remove { mount } => mount,
            Self::AssignSlot { mount } | Self::ConfirmSlot { mount } => {
                return Ok(Some(mount.normalized()?.into()));
            }
            _ => return Ok(None),
        };
        Ok(Some(match mount.numbered()? {
            Some(pos) => pos.into(),
            None => mount.clone(),
        }))
    }
}

impl Mount {
    pub fn normalized(&self) -> Result<Self, Error> {
        identifier(&self.machine_id)?;
        let raw = self.slot.trim().to_uppercase();
        let slot = crate::haas::number(&raw).map_or(raw, |n| format!("T{n}"));
        identifier(&slot)?;
        Ok(Self {
            machine_id: self.machine_id.clone(),
            slot,
        })
    }
}

impl Item {
    pub fn mounted(&self) -> usize {
        self.mounts.len() + self.unslotted.len()
    }

    pub fn validate(&self) -> Result<(), Error> {
        identifier(&self.id)?;
        self.product.validate()?;
        let stock = &self.stock;
        if let Some(loc) = &stock.details.location {
            text(loc, 120)?;
        }
        if let Some(serial) = &stock.details.serial {
            text(serial, 128)?;
        }
        let total = u64::from(stock.available) + u64::from(stock.broken) + self.mounted() as u64;
        if total > 1 && stock.details.serial.is_some() {
            return Err(Invalid("serialized units are tracked one at a time"));
        }
        Ok(())
    }
    pub fn matches(&self, filter: &Filter) -> bool {
        let p = &self.product;
        (!self.stock.retired || filter.include_retired)
            && filter.kind.is_none_or(|k| p.kind == k)
            && filter
                .available
                .is_none_or(|a| a == (!self.stock.retired && self.stock.available > 0))
            && filter
                .needs_count
                .is_none_or(|a| a == self.stock.needs_count)
            && filter.manufacturer.as_ref().is_none_or(|m| {
                p.manufacturer
                    .as_ref()
                    .is_some_and(|v| v.eq_ignore_ascii_case(m))
            })
            && filter.search.as_ref().is_none_or(|q| {
                let q = q.trim().to_lowercase();
                [
                    Some(&self.id),
                    Some(&p.id),
                    Some(&p.name),
                    p.manufacturer.as_ref(),
                    p.part_number.as_ref(),
                    p.description.as_ref(),
                    self.stock.details.location.as_ref(),
                    self.stock.details.serial.as_ref(),
                ]
                .into_iter()
                .flatten()
                .any(|s| s.to_lowercase().contains(&q))
                    || self.mounts.iter().any(|m| {
                        m.machine_id.to_lowercase().contains(&q)
                            || m.slot.to_lowercase().contains(&q)
                    })
                    || self
                        .unslotted
                        .iter()
                        .any(|id| id.to_lowercase().contains(&q))
            })
    }
    fn unpair(&mut self, location: &Location) -> Result<(), Error> {
        if let Some(mount) = location.numbered()? {
            let index = self
                .mounts
                .iter()
                .position(|m| m.position == mount)
                .ok_or(Conflict("item is not mounted there"))?;
            self.mounts.remove(index);
        } else if !self.unslotted.remove(&location.machine_id) {
            return Err(Conflict("no pending placement on this machine"));
        }
        Ok(())
    }

    fn pair(&mut self, position: Mount) {
        self.mounts.push(Placement {
            position,
            paired_type: None,
        });
        self.mounts.sort_by(|a, b| a.position.cmp(&b.position));
    }

    // The store rechecks this observation against the current Haas table
    // inside the same write transaction before persisting the placement.
    pub(crate) fn confirm_slot(
        &mut self,
        mount: &Mount,
        expected: Option<&ExpectedTool>,
    ) -> Result<(), Error> {
        let position = mount.normalized()?;
        if self.product.kind.role()? != "cutter" {
            return Err(Invalid("only a cutter has a reported type"));
        }
        let current = expected
            .and_then(|t| t.tool_type.as_ref())
            .ok_or(Invalid("confirm the current Haas tool type"))?;
        let placement = self
            .mounts
            .iter_mut()
            .find(|m| m.position == position)
            .ok_or(Conflict("cutter is not mounted here"))?;
        if placement.paired_type.as_ref() == Some(current) {
            return Err(Conflict("this cutter is already confirmed"));
        }
        placement.paired_type = Some(current.clone());
        Ok(())
    }

    /// Apply to a private copy inside a write transaction. Undo needs the ledger.
    pub fn apply(&mut self, action: &Action) -> Result<&'static str, Error> {
        if self.stock.retired && !matches!(action, Action::Restore | Action::Undo { .. }) {
            return Err(Conflict("restore the retired item first"));
        }
        let s = &mut self.stock;
        Ok(match action {
            Action::Receive { quantity } => {
                add(&mut s.available, *quantity)?;
                "received"
            }
            Action::Count { quantity: n } => {
                if *n > 0 {
                    quantity(*n)?;
                }
                s.available = *n;
                s.pending = 0;
                s.needs_count = false;
                "counted"
            }
            Action::Break { mount } => {
                if let Some(m) = mount {
                    self.unpair(m)?;
                } else {
                    take(&mut s.available)?;
                }
                add(&mut self.stock.broken, 1)?;
                "broken"
            }
            Action::ReplaceBroken { mount } => {
                let present = match mount.numbered()? {
                    Some(pos) => self.mounts.iter().any(|p| p.position == pos),
                    None => self.unslotted.contains(&mount.machine_id),
                };
                if !present {
                    return Err(Conflict("item is not mounted there"));
                }
                // The same SKU stays in this position. Keep its pairing, including
                // any need to check the last observed type, and its holder intact.
                take(&mut s.available)?;
                add(&mut s.broken, 1)?;
                "replaced_broken"
            }
            Action::Repair => {
                take(&mut s.broken)?;
                add(&mut s.available, 1)?;
                "repaired"
            }
            Action::Discard => {
                take(&mut s.broken)?;
                "discarded"
            }
            Action::Install { mount } | Action::AlreadyInstalled { mount } => {
                self.product.kind.role()?;
                if self.unslotted.contains(&mount.machine_id) {
                    return Err(Conflict("assign the pending placement first"));
                }
                let position = mount.numbered()?;
                let outcome = if matches!(action, Action::Install { .. }) {
                    take(&mut s.available)?;
                    "installed"
                } else {
                    "already_installed"
                };
                if let Some(position) = position {
                    self.pair(position);
                } else {
                    self.unslotted.insert(mount.machine_id.clone());
                }
                outcome
            }
            Action::AssignSlot { mount } => {
                if !self.unslotted.remove(&mount.machine_id) {
                    return Err(Conflict("no pending placement on this machine"));
                }
                self.pair(mount.normalized()?);
                "slot_assigned"
            }
            Action::Remove { mount } => {
                self.unpair(mount)?;
                add(&mut self.stock.available, 1)?;
                "removed"
            }
            Action::Move { location } => {
                s.details.location = Some(location.clone());
                "moved"
            }
            Action::Update { details } => {
                s.details = details.clone();
                "updated"
            }
            Action::Reorder if !s.reorder_requested => {
                s.reorder_requested = true;
                "reorder_requested"
            }
            Action::Resolve if s.reorder_requested => {
                s.reorder_requested = false;
                "reorder_resolved"
            }
            Action::Retire if self.mounts.is_empty() && self.unslotted.is_empty() => {
                s.retired = true;
                "retired"
            }
            Action::Restore if s.retired => {
                s.retired = false;
                "restored"
            }
            _ => return Err(Conflict("this action does not apply to the current state")),
        })
    }
}
