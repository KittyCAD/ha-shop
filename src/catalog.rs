//! Evidence for a particular part, not an assertion about a particular
//! physical tool. A catalog edit cannot certify geometry or change stock.
use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::{
    assets::{self, Blob},
    error::Error::{self, Invalid},
    model::{self, Kind, Product, text},
};

mod fit;
pub use fit::{Candidate, Fit, FitQuery, ModelCandidate};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub manufacturer: Option<String>,
    pub part_number: Option<String>,
}

impl From<&Product> for Identity {
    fn from(p: &Product) -> Self {
        Self {
            id: p.id.clone(),
            name: p.name.clone(),
            kind: p.kind,
            manufacturer: p.manufacturer.clone(),
            part_number: p.part_number.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Authority {
    Manufacturer,
    Distributor,
    CamLibrary,
    Inventory,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CrossReference {
    pub inventory_part_number: String,
    /// How the publisher established the alternate ordering code.
    pub basis: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub authority: Authority,
    pub title: String,
    pub part_number: Option<String>,
    pub cross_reference: Option<CrossReference>,
    /// Public product or library page, not a temporary signed download.
    pub url: Option<String>,
    pub retrieved_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Property {
    pub name: String,
    pub value: String,
    /// Zero-based index into sources.
    pub source: u16,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Dimension {
    LengthMm,
    WidthMm,
    HeightMm,
    MassKg,
    JawWidthMm,
    JawHeightMm,
    JawLengthMm,
    ClampingMinMm,
    ClampingMaxMm,
    MaxTorqueNm,
    ForceAtMaxTorqueN,
    CenteringToleranceMm,
    StudCount,
    CuttingDiameterMm,
    CuttingLengthMm,
    MaxDrillingDepthMm,
    ShankDiameterMm,
    TipAngleDeg,
    Flutes,
    CornerRadiusMm,
    HelixAngleDeg,
    GaugeLengthMm,
    MaxRpm,
    ThreadPitchMm,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Measurement {
    pub dimension: Dimension,
    pub value: f64,
    pub source: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Presents,
    Accepts,
}

/// Directional interfaces. For example a cutter presents a round shank
/// and a holder accepts it; two cutters are never mates just by diameter.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(tag = "system", rename_all = "snake_case", deny_unknown_fields)]
pub enum Interface {
    QuickPoint { grid_mm: u16, stud_mm: u16 },
    StudSeat { grid_mm: u16, stud_mm: u16 },
    JawSeries { series: String },
    Collet { series: String },
    Spindle { taper: String },
    RoundShank { diameter_mm: f64 },
    Accessory { series: String },
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Connection {
    pub side: Side,
    pub interface: Interface,
    pub source: u16,
}

/// Documented models on the part's data sheet. Never creates a machine
/// or overrides a machine's identity, options or enrollment in Haas Stats.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SupportedModel {
    pub model: String,
    pub source: u16,
}

/// A holder listed by the kit manufacturer, not a loose stock item.
/// One entry per order code, regardless of how many the kit contains.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KitHolder {
    pub part_number: String,
    pub gauge_length_mm: f64,
    /// Manufacturer source for this holder, cross-referenced to the kit.
    pub source: u16,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    pub measurements: Vec<Measurement>,
    pub connections: Vec<Connection>,
    pub supported_models: Vec<SupportedModel>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub kit_holders: Vec<KitHolder>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Part,
    Family,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Attachment {
    pub name: String,
    pub label: String,
    pub file: Blob,
    pub scope: Scope,
    pub source: u16,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Sheet {
    pub product: Identity,
    pub sources: Vec<Source>,
    #[serde(default)]
    pub properties: Vec<Property>,
    #[serde(default)]
    pub profile: Profile,
    #[serde(default)]
    pub files: Vec<Attachment>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Record {
    pub sequence: i64,
    pub revision: i64,
    pub actor: String,
    pub published_at: String,
    pub sheet: Sheet,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProductCatalog {
    /// Zero means the product has never had a catalog entry.
    pub revision: i64,
    /// The product identity has changed. Historical evidence is not current.
    pub stale: bool,
    pub entry: Option<Record>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Publication {
    pub product_id: String,
    pub revision: i64,
    pub sequence: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CatalogChanges {
    pub entries: Vec<Record>,
    pub next_cursor: i64,
    pub has_more: bool,
}

impl Sheet {
    fn source(&self, index: u16) -> Result<&Source, Error> {
        self.sources
            .get(usize::from(index))
            .ok_or(Invalid("unknown source index"))
    }

    fn evidence(&self, index: u16) -> Result<(), Error> {
        let source = self.source(index)?;
        if source.authority == Authority::Inventory || source.part_number.is_none() {
            return Err(Invalid(
                "engineering evidence needs a published part number",
            ));
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<(), Error> {
        model::identifier(&self.product.id)?;
        if self.sources.is_empty()
            || self.sources.len() > 32
            || self.properties.len() > 256
            || self.files.len() > 48
            || self.profile.connections.len() > 64
            || self.profile.supported_models.len() > 128
            || self.profile.kit_holders.len() > self.sources.len()
            || serde_json::to_vec(self)?.len() > 96 * 1024
        {
            return Err(Invalid("missing sources or catalog entry too large"));
        }
        for source in &self.sources {
            text(&source.title, 256)?;
            if let Some(part) = &source.part_number {
                text(part, 128)?;
                if let Some(alias) = &source.cross_reference {
                    if self.product.part_number.as_ref() != Some(&alias.inventory_part_number) {
                        return Err(Invalid("incorrect part cross-reference"));
                    }
                    text(&alias.basis, 512)?;
                } else if self
                    .product
                    .part_number
                    .as_deref()
                    .is_none_or(|p| !p.eq_ignore_ascii_case(part))
                {
                    return Err(Invalid(
                        "source part number differs; provide an explicit cross-reference",
                    ));
                }
            } else if source.cross_reference.is_some() {
                return Err(Invalid(
                    "a cross-reference requires a published part number",
                ));
            }
            if let Some(url) = &source.url {
                model::public_url(url)?;
            } else if source.authority != Authority::Inventory {
                return Err(Invalid("public source link required"));
            }
            text(&source.retrieved_at, 64)?;
            OffsetDateTime::parse(&source.retrieved_at, &Rfc3339)
                .map_err(|_| Invalid("use an RFC 3339 source timestamp"))?;
        }
        for prop in &self.properties {
            self.source(prop.source)?;
            text(&prop.name, 160)?;
            text(&prop.value, 2048)?;
        }
        self.validate_profile()?;
        let mut names = BTreeSet::new();
        let mut hashes = BTreeSet::new();
        let mut total = 0;
        for a in &self.files {
            if a.scope == Scope::Part {
                self.evidence(a.source)?;
            } else if self.source(a.source)?.authority == Authority::Inventory {
                return Err(Invalid("family documents need a public source"));
            }
            text(&a.label, 160)?;
            text(&a.name, 128)?;
            if !a.name.starts_with(|c: char| c.is_ascii_alphanumeric())
                || !a
                    .name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
                || a.name.contains("..")
                || !a
                    .name
                    .rsplit_once('.')
                    .is_some_and(|(_, ext)| a.file.format.accepts(ext))
                || !names.insert(a.name.to_ascii_lowercase())
                || !hashes.insert(&a.file.sha256)
            {
                return Err(Invalid("invalid or duplicate file name, format or digest"));
            }
            assets::check_hash(&a.file.sha256)?;
            if !(1..=assets::MAX_BYTES).contains(&a.file.bytes) {
                return Err(Error::Capacity);
            }
            total += a.file.bytes;
        }
        if total > 256 * 1024 * 1024 {
            return Err(Error::Capacity);
        }
        Ok(())
    }

    fn validate_kit_holders(&self) -> Result<(), Error> {
        if self.profile.kit_holders.is_empty() {
            return Ok(());
        }
        let Some(kit) = self.product.part_number.as_deref() else {
            return Err(Invalid("kit needs an order code"));
        };
        if self.product.kind != Kind::ToolSet
            || self
                .product
                .manufacturer
                .as_deref()
                .is_none_or(|m| m.trim().is_empty())
            || !self.sources.iter().any(|s| {
                s.authority == Authority::Manufacturer
                    && s.cross_reference.is_none()
                    && s.part_number
                        .as_deref()
                        .is_some_and(|p| p.eq_ignore_ascii_case(kit))
            })
        {
            return Err(Invalid(
                "kit holders need a manufacturer listing for the tool set",
            ));
        }
        let mut seen = BTreeSet::new();
        for holder in &self.profile.kit_holders {
            let source = self.source(holder.source)?;
            let part = holder.part_number.trim().to_lowercase();
            if source.authority != Authority::Manufacturer
                || source.cross_reference.is_none()
                || source.part_number.as_ref() != Some(&holder.part_number)
                || part == kit.trim().to_lowercase()
                || !seen.insert(part)
                || !holder.gauge_length_mm.is_finite()
                || holder.gauge_length_mm <= 0.0
                || holder.gauge_length_mm > 1e6
            {
                return Err(Invalid("invalid or duplicate kit holder"));
            }
        }
        Ok(())
    }

    fn validate_profile(&self) -> Result<(), Error> {
        use Dimension::*;
        self.validate_kit_holders()?;
        let mut seen = BTreeSet::new();
        for m in &self.profile.measurements {
            self.evidence(m.source)?;
            let v = m.value;
            if !v.is_finite()
                || !(0.0..=1e9).contains(&v)
                || !seen.insert(m.dimension)
                || (v == 0.0
                    && !matches!(m.dimension, ClampingMinMm | CornerRadiusMm | HelixAngleDeg))
                || (matches!(m.dimension, Flutes | StudCount | MaxRpm) && v.fract() != 0.0)
                || (matches!(m.dimension, TipAngleDeg | HelixAngleDeg) && v > 180.0)
            {
                return Err(Invalid("invalid or duplicate measurement"));
            }
        }
        let find = |d| self.profile.measurements.iter().find(|m| m.dimension == d);
        if let Some(force) = find(ForceAtMaxTorqueN)
            && find(MaxTorqueNm).is_none_or(|m| m.source != force.source)
        {
            return Err(Invalid(
                "force needs its published torque from the same source",
            ));
        }
        if let Some((min, max)) = find(ClampingMinMm).zip(find(ClampingMaxMm))
            && (min.value > max.value || min.source != max.source)
        {
            return Err(Invalid("inconsistent clamping range"));
        }
        if [CuttingLengthMm, MaxDrillingDepthMm].into_iter().any(|d| {
            find(d)
                .zip(find(LengthMm))
                .is_some_and(|(a, b)| a.value > b.value)
        }) {
            return Err(Invalid("inconsistent cutting length"));
        }
        for c in &self.profile.connections {
            self.evidence(c.source)?;
            match &c.interface {
                Interface::QuickPoint { grid_mm, stud_mm }
                | Interface::StudSeat { grid_mm, stud_mm } => {
                    if *grid_mm == 0 || *stud_mm == 0 {
                        return Err(Invalid("invalid stud dimensions"));
                    }
                }
                Interface::RoundShank { diameter_mm } => {
                    if !diameter_mm.is_finite()
                        || *diameter_mm <= 0.0
                        || *diameter_mm > 1e6
                        || (c.side == Side::Presents
                            && find(ShankDiameterMm).is_some_and(|m| m.value != *diameter_mm))
                    {
                        return Err(Invalid("inconsistent shank diameter"));
                    }
                }
                Interface::JawSeries { series }
                | Interface::Collet { series }
                | Interface::Accessory { series }
                | Interface::Spindle { taper: series } => text(series, 96)?,
            }
        }
        for support in &self.profile.supported_models {
            self.evidence(support.source)?;
            if self.source(support.source)?.authority != Authority::Manufacturer {
                return Err(Invalid("machine model support needs manufacturer evidence"));
            }
            text(&support.model, 128)?;
        }
        Ok(())
    }
}
