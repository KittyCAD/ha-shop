//! The importer submits only inventory candidates. It never sends receipts to HA.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    error::Error::{self, Invalid},
    model::{self, Geometry, Kind, Product},
};

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RampLine {
    /// Opaque SHA-256 identifier for one logical Ramp purchase line.
    pub source_key: String,
    pub name: String,
    pub kind: Kind,
    pub manufacturer: Option<String>,
    pub part_number: Option<String>,
    /// Null = quantity illegible or not measured in pieces.
    pub quantity: Option<u32>,
    /// Explicit assignment made during review, never inferred from a tool number.
    pub item_id: Option<String>,
    /// Source metadata from the scanner. Absent for v0.1.0 batches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    /// Optional resolution for a second attachment or a split charge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<Resolution>,
}

/// Only opaque keys and a zero-based position leave the scanner. The observed
/// line survives edits made to its display name, category or destination bin.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub receipt_key: String,
    pub line_index: u32,
    pub purchase_key: Option<String>,
    /// Product text and occurrence within this receipt, independent of row order.
    pub line_key: String,
    /// Original text, part information and quantity, before review.
    pub scan_key: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Resolution {
    Distinct,
    DuplicateOf { source_key: String },
}

/// A rescan can check the ledger before any names are sent to the server.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SourceCheck {
    pub source_key: String,
    pub source: Source,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SourceChecks {
    pub lines: Vec<SourceCheck>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct Checked {
    pub decisions: Vec<Decision>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RampBatch {
    pub lines: Vec<RampLine>,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    New,
    Match,
    Duplicate,
    Conflict,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct Proposed {
    pub index: usize,
    pub item_id: String,
    pub decision: Decision,
    /// Earlier line to inspect when multiple scans could refer to one purchase.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior_source_key: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct Preview {
    pub lines: Vec<Proposed>,
    pub review: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Apply {
    pub batch: RampBatch,
    pub review: String,
}

pub(crate) fn validate_key(key: &str) -> Result<(), Error> {
    if key.len() == 64
        && key
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        Ok(())
    } else {
        Err(Invalid("expected a hashed Ramp source key"))
    }
}

impl Source {
    pub(crate) fn validate(&self) -> Result<(), Error> {
        validate_key(&self.receipt_key)?;
        validate_key(&self.line_key)?;
        validate_key(&self.scan_key)?;
        if let Some(key) = &self.purchase_key {
            validate_key(key)?;
        }
        Ok(())
    }
}

impl RampLine {
    pub fn validate(&self) -> Result<(), Error> {
        validate_key(&self.source_key)?;
        if let Some(source) = &self.source {
            source.validate()?;
        } else if self.resolution.is_some() {
            return Err(Invalid("a resolution requires a Ramp source"));
        }
        if let Some(Resolution::DuplicateOf { source_key }) = &self.resolution {
            validate_key(source_key)?;
            if source_key == &self.source_key || self.item_id.is_some() {
                return Err(Invalid("a duplicate must name another source, not a bin"));
            }
        }
        if let Some(q) = self.quantity {
            model::quantity(q)?;
        }
        if let Some(id) = &self.item_id {
            model::identifier(id)?;
        }
        if self.name.contains('@') || self.name.contains("://") {
            return Err(Invalid(
                "remove links and personal details from the product name",
            ));
        }
        self.definition().validate()
    }
    // Preserve v0.1.0 line fingerprints when an older purchase is rescanned.
    pub(crate) fn fingerprint(&self) -> Result<String, Error> {
        let mut legacy = self.clone();
        legacy.source = None;
        legacy.resolution = None;
        Ok(crate::digest(serde_json::to_vec(&legacy)?))
    }
    pub fn identity(&self) -> String {
        crate::digest(format!(
            "ramp:identity:v1:{}\n{}\n{}",
            self.name.to_lowercase(),
            self.manufacturer
                .as_deref()
                .unwrap_or_default()
                .to_lowercase(),
            self.part_number
                .as_deref()
                .unwrap_or_default()
                .to_lowercase()
        ))
    }
    pub fn scan_key(&self) -> String {
        crate::digest(format!(
            "ramp:observed:v1:{}:{}",
            self.identity(),
            self.quantity.map(|n| n.to_string()).unwrap_or_default()
        ))
    }
    pub fn definition(&self) -> Product {
        let mut product = Product {
            id: String::new(),
            name: self.name.clone(),
            kind: self.kind,
            manufacturer: self.manufacturer.clone(),
            part_number: self.part_number.clone(),
            description: None,
            geometry: Geometry::default(),
            step_url: None,
            manual_url: None,
            image_url: None,
            reorder_url: None,
        };
        // Only exact manufacturer/part pairs are automatically coalesced.
        // Untagged lines get their own stable ID until explicitly associated.
        let key = product
            .part_key()
            .unwrap_or_else(|| self.source_key.clone());
        product.id = format!("ramp-{}", &crate::digest(key)[..32]);
        product
    }
}
