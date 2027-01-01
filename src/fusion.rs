//! Saved Fusion CAM intent. These records never represent a physical install,
//! a verified tool assembly, executable moves, or a machine enrollment.
use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    assets::check_hash,
    catalog::Identity,
    error::Error::{self, Invalid},
    model::text,
};

mod matching;
pub(crate) use matching::Matcher;

pub const MAX_DOCUMENT: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Cutter,
    Holder,
}

impl Role {
    pub(crate) fn accepts(self, product: &Identity) -> bool {
        let name = match self {
            Self::Cutter => "cutter",
            Self::Holder => "holder",
        };
        product.kind.role().ok() == Some(name)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Component {
    pub role: Role,
    pub name: Option<String>,
    pub kind: Option<String>,
    pub vendor: Option<String>,
    pub part_number: Option<String>,
    pub guid: Option<String>,
    /// Fingerprint of geometry, not of feeds, T numbers or the other component.
    pub shape: Option<String>,
    pub diameter_mm: Option<f64>,
    pub shank_mm: Option<f64>,
    pub length_mm: Option<f64>,
    pub flutes: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CamOperation {
    pub id: i32,
    pub name: String,
    pub strategy: Option<String>,
    pub has_toolpath: bool,
    pub valid: Option<bool>,
    pub suppressed: bool,
    pub generating: bool,
    pub warning: bool,
    pub error: bool,
    /// Zero-based component indexes, not inventory IDs or tool numbers.
    pub cutter: Option<usize>,
    pub holder: Option<usize>,
    pub number: Option<u32>,
    pub length_offset: Option<u32>,
    pub diameter_offset: Option<u32>,
    pub preset: Option<String>,
    pub spindle_rpm: Option<f64>,
    pub feed_mm_min: Option<f64>,
    pub assembly_gauge_mm: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Setup {
    pub id: i32,
    pub name: String,
    pub kind: String,
    pub machine: Option<String>,
    pub stock_mode: Option<String>,
    pub material: Option<String>,
    pub fixtures: Vec<String>,
    /// Fusion's native 4 x 4 work coordinate transform, with translation in cm.
    pub wcs_cm: Option<[f64; 16]>,
    pub operations: Vec<CamOperation>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Program {
    pub id: i32,
    pub name: String,
    pub post: Option<String>,
    /// Operation IDs in Fusion's filtered posting order, including repeats.
    pub operations: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CamDocument {
    pub schema: u8,
    pub hub_id: String,
    pub project_id: String,
    pub project: String,
    #[serde(default)]
    pub folders: Vec<String>,
    pub web_url: Option<String>,
    /// Saved Fusion file modification time in UTC epoch seconds.
    pub modified: Option<i64>,
    pub file_id: String,
    pub name: String,
    pub version_id: String,
    pub version: i64,
    pub outdated_references: bool,
    pub setups: Vec<Setup>,
    pub components: Vec<Component>,
    pub programs: Vec<Program>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SetupSummary {
    pub id: i32,
    pub name: String,
    pub machine: Option<String>,
    pub operations: usize,
    pub paths: usize,
    pub attention: usize,
    pub components: BTreeSet<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DocumentSummary {
    pub id: String,
    pub project: String,
    #[serde(default)]
    pub folders: Vec<String>,
    pub modified: Option<i64>,
    pub name: String,
    pub version: i64,
    pub outdated_references: bool,
    pub programs: usize,
    pub setups: Vec<SetupSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SavedDocument {
    pub summary: DocumentSummary,
    pub imported_at: String,
    pub actor: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DocumentView {
    pub saved: SavedDocument,
    pub document: CamDocument,
    /// Same order as document.components. Historical CAM, current inventory.
    pub matches: Vec<ComponentMatch>,
}

/// A decision is about a product, never a bin. Send the identity shown to
/// the reviewer so a relabeled product cannot silently receive the link.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Choice {
    Link { product: Identity },
    Unmatch,
    Reset,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DecisionRecord {
    pub id: String,
    pub revision: i64,
    pub actor: String,
    pub changed_at: String,
    pub choice: Choice,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MatchState {
    Exact,
    Catalog,
    // Holder model identified in one or more kits. Not a stock match.
    Kit,
    Confirmed,
    Unmatched,
    Review,
    Ambiguous,
    Conflict,
    Stale,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ComponentMatch {
    pub id: String,
    pub component: Component,
    pub revision: i64,
    pub state: MatchState,
    /// Stand-alone product only. Null for a kit match.
    pub product: Option<Identity>,
    pub candidates: Vec<Identity>,
    /// For state "kit", the documented parent kits. Otherwise, related
    /// references only. Never add these to product or availability counts.
    pub kit_references: Vec<Identity>,
    pub decision: Option<DecisionRecord>,
}

impl ComponentMatch {
    pub fn needs_review(&self) -> bool {
        self.product.is_none() && !matches!(self.state, MatchState::Kit | MatchState::Unmatched)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Library {
    pub documents: Vec<SavedDocument>,
    /// One result per distinct component in the latest version of each job.
    pub components: Vec<ComponentMatch>,
}

fn labels(values: &[&Option<String>]) -> Result<(), Error> {
    for s in values.iter().filter_map(|v| v.as_deref()) {
        text(s, 256)?;
    }
    Ok(())
}

fn measurements(values: &[Option<f64>]) -> Result<(), Error> {
    if values.iter().flatten().any(|v| !v.is_finite() || *v <= 0.0) {
        return Err(Invalid("expected positive measurements or null"));
    }
    Ok(())
}

impl CamDocument {
    /// Names, folder paths, links and modification times can change without
    /// Fusion saving a new version. Keep the original snapshot on replay.
    pub(crate) fn same_snapshot(&self, other: &Self) -> bool {
        self.schema == other.schema
            && self.hub_id == other.hub_id
            && self.project_id == other.project_id
            && self.file_id == other.file_id
            && self.version_id == other.version_id
            && self.version == other.version
            && self.outdated_references == other.outdated_references
            && self.setups == other.setups
            && self.components == other.components
            && self.programs == other.programs
    }

    pub fn validate(&self) -> Result<(), Error> {
        if self.schema != 1 || !(1..=i64::from(i32::MAX)).contains(&self.version) {
            return Err(Invalid("unsupported Fusion schema or version"));
        }
        for id in [
            &self.hub_id,
            &self.project_id,
            &self.file_id,
            &self.version_id,
        ] {
            text(id, 1024)?;
            if id.trim() != id {
                return Err(Invalid("invalid Fusion identifier"));
            }
        }
        text(&self.project, 256)?;
        text(&self.name, 256)?;
        if self.folders.len() > 64
            || self
                .modified
                .is_some_and(|t| !(0..=253_402_300_799).contains(&t))
        {
            return Err(Invalid("invalid Fusion location or modification time"));
        }
        for folder in &self.folders {
            text(folder, 256)?;
        }
        if let Some(value) = &self.web_url {
            text(value, 4096)?;
            let url = reqwest::Url::parse(value).map_err(|_| Invalid("invalid Fusion source"))?;
            if url.scheme() != "https"
                || !url.username().is_empty()
                || url.password().is_some()
                || url.port().is_some()
                || url.query().is_some()
                || !url.host_str().is_some_and(|h| {
                    h.ends_with(".autodesk360.com") || h.ends_with(".autodesk.com")
                })
            {
                return Err(Invalid("expected an authenticated Fusion page"));
            }
        }
        for c in &self.components {
            labels(&[&c.name, &c.kind, &c.vendor, &c.part_number, &c.guid])?;
            measurements(&[c.diameter_mm, c.shank_mm, c.length_mm])?;
            if c.flutes == Some(0) {
                return Err(Invalid("expected a flute count or null"));
            }
            if let Some(shape) = &c.shape {
                check_hash(shape)?;
            }
        }
        let mut used = BTreeSet::new();
        let mut setups = BTreeSet::new();
        let mut operations = BTreeSet::new();
        for setup in &self.setups {
            text(&setup.name, 256)?;
            text(&setup.kind, 64)?;
            labels(&[&setup.machine, &setup.stock_mode, &setup.material])?;
            for fixture in &setup.fixtures {
                text(fixture, 256)?;
            }
            if !setups.insert(setup.id) || setup.wcs_cm.iter().flatten().any(|v| !v.is_finite()) {
                return Err(Invalid("invalid or duplicate setup"));
            }
            for op in &setup.operations {
                text(&op.name, 256)?;
                labels(&[&op.strategy, &op.preset])?;
                measurements(&[op.feed_mm_min, op.spindle_rpm, op.assembly_gauge_mm])?;
                if !operations.insert(op.id)
                    || (!op.has_toolpath && op.valid.is_some())
                    || [op.number, op.length_offset, op.diameter_offset].contains(&Some(0))
                    || (op.holder.is_some() && op.cutter.is_none())
                {
                    return Err(Invalid("invalid or duplicate operation"));
                }
                for (index, role) in [(op.cutter, Role::Cutter), (op.holder, Role::Holder)] {
                    if let Some(i) = index {
                        if !self.components.get(i).is_some_and(|c| c.role == role) {
                            return Err(Invalid("incorrect component role or index"));
                        }
                        used.insert(i);
                    }
                }
            }
        }
        if used.len() != self.components.len() {
            return Err(Invalid("unreferenced component"));
        }
        let mut programs = BTreeSet::new();
        for nc in &self.programs {
            text(&nc.name, 256)?;
            labels(&[&nc.post])?;
            if !programs.insert(nc.id) || nc.operations.iter().any(|id| !operations.contains(id)) {
                return Err(Invalid("duplicate program or unknown operation"));
            }
        }
        Ok(())
    }

    pub fn id(&self) -> Result<String, Error> {
        Ok(crate::digest(serde_json::to_vec(&(
            &self.hub_id,
            &self.file_id,
        ))?))
    }

    pub(crate) fn keys(&self) -> Result<Vec<String>, Error> {
        self.components
            .iter()
            .enumerate()
            .map(|(i, c)| {
                // Part + shape survives copying a tool to another document. Use a
                // GUID for custom tools, never a shared T number or a description.
                // An anonymous tool without a usable identity is revision-local.
                let vendor = matching::maker(c.vendor.as_deref());
                let part = matching::normalize(c.part_number.as_deref());
                let known = vendor.is_some() && part.is_some() && c.shape.is_some();
                let guid = if known { None } else { c.guid.as_deref() };
                let local =
                    (!known && guid.is_none()).then_some((&self.file_id, &self.version_id, i));
                let body = serde_json::to_vec(&(
                    &self.hub_id,
                    c.role,
                    vendor,
                    part,
                    &c.kind,
                    &c.shape,
                    c.diameter_mm,
                    c.shank_mm,
                    c.length_mm,
                    c.flutes,
                    guid,
                    local,
                ))?;
                Ok(crate::digest(body))
            })
            .collect()
    }

    pub(crate) fn summary(&self, keys: &[String]) -> Result<DocumentSummary, Error> {
        let setups = self
            .setups
            .iter()
            .map(|s| SetupSummary {
                id: s.id,
                name: s.name.clone(),
                machine: s.machine.clone(),
                operations: s.operations.len(),
                paths: s.operations.iter().filter(|op| op.has_toolpath).count(),
                attention: s
                    .operations
                    .iter()
                    .filter(|op| {
                        !op.suppressed
                            && (!op.has_toolpath
                                || op.warning
                                || op.error
                                || op.generating
                                || op.valid != Some(true))
                    })
                    .count(),
                components: s
                    .operations
                    .iter()
                    .flat_map(|op| [op.cutter, op.holder])
                    .flatten()
                    .filter_map(|i| keys.get(i).cloned())
                    .collect(),
            })
            .collect();
        Ok(DocumentSummary {
            id: self.id()?,
            project: self.project.clone(),
            folders: self.folders.clone(),
            modified: self.modified,
            name: self.name.clone(),
            version: self.version,
            outdated_references: self.outdated_references,
            programs: self.programs.len(),
            setups,
        })
    }
}
