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

impl RampLine {
    pub fn validate(&self) -> Result<(), Error> {
        if self.source_key.len() != 64
            || !self
                .source_key
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            return Err(Invalid("expected a hashed Ramp source key"));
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
