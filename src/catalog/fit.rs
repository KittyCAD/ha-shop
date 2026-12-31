//! Nominal screening, never a setup approval. No interpolation of clamp
//! force, flute-length-as-depth, guessed machine options or fuzzy part joins.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    catalog::{Dimension, Identity, Interface, Measurement, Profile},
    error::Error::{self, Invalid},
    haas::{Feed, Fleet},
    model::{self, Geometry, Kind},
};

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema, clap::Args)]
#[serde(default, deny_unknown_fields)]
pub struct FitQuery {
    /// Nominal stock width between jaws.
    #[arg(long)]
    pub stock_mm: Option<f64>,
    /// Exact nominal drill diameter. Does not include spot drills.
    #[arg(long)]
    pub drill_mm: Option<f64>,
    /// Require a documented maximum drilling depth, not just flute length.
    #[arg(long, requires = "drill_mm")]
    pub depth_mm: Option<f64>,
    /// Product ID to find mating interfaces for.
    #[arg(long)]
    pub with_product: Option<String>,
    /// Haas Stats ID. Match manufacturer-supported models only.
    #[arg(long)]
    pub machine_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Candidate {
    pub product: Identity,
    pub revision: i64,
    pub available: i64,
    pub needs_count: bool,
    pub measurements: Vec<Measurement>,
    pub matched_interfaces: Vec<Interface>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ModelCandidate {
    pub id: String,
    pub name: String,
    pub model: String,
    pub available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Fit {
    pub target_revision: Option<i64>,
    pub candidates: Vec<Candidate>,
    pub machines: Vec<ModelCandidate>,
    pub directory_status: Feed,
    pub unchecked: usize,
    pub notice: String,
}

impl FitQuery {
    pub fn validate(&self) -> Result<(), Error> {
        if [
            self.stock_mm.is_some(),
            self.drill_mm.is_some(),
            self.with_product.is_some(),
            self.machine_id.is_some(),
        ]
        .into_iter()
        .filter(|&set| set)
        .count()
            != 1
            || (self.depth_mm.is_some() && self.drill_mm.is_none())
        {
            return Err(Invalid(
                "specify one of stock_mm, drill_mm, with_product or machine_id; depth_mm requires drill_mm",
            ));
        }
        for n in [self.stock_mm, self.drill_mm, self.depth_mm]
            .into_iter()
            .flatten()
        {
            if !n.is_finite() || n <= 0.0 || n > 1e6 {
                return Err(Invalid("expected positive millimeters"));
            }
        }
        for id in [&self.with_product, &self.machine_id].into_iter().flatten() {
            model::identifier(id)?;
        }
        Ok(())
    }

    pub(crate) fn includes(&self, kind: Kind) -> bool {
        if self.stock_mm.is_some() {
            kind == Kind::Vise
        } else if self.drill_mm.is_some() {
            kind == Kind::Drill
        } else {
            true
        }
    }

    pub(crate) fn screen(
        &self,
        rows: Vec<(Candidate, Profile)>,
        mut unchecked: usize,
        fleet: Fleet,
    ) -> Result<Fit, Error> {
        let (target_revision, target) = if let Some(id) = &self.with_product {
            let (row, profile) = rows
                .iter()
                .find(|(r, _)| &r.product.id == id)
                .ok_or(Error::Conflict("product has no current catalog profile"))?;
            (Some(row.revision), Some(profile.clone()))
        } else {
            (None, None)
        };
        let mut machines = Vec::new();
        let mut model = None;
        if let Some(id) = &self.machine_id {
            let machine = fleet.enrolled(id)?;
            model = Some(
                machine
                    .model
                    .as_deref()
                    .ok_or(Error::Conflict("machine model unavailable"))?,
            );
        }
        if let Some(profile) = &target
            && fleet.status == Feed::Current
        {
            for machine in &fleet.machines {
                if let Some(model) = &machine.model
                    && profile.supports(model)
                {
                    machines.push(ModelCandidate {
                        id: machine.id.clone(),
                        name: machine.name.clone(),
                        model: model.clone(),
                        available: machine.available,
                    });
                }
            }
        }
        let mut candidates = Vec::new();
        for (mut row, profile) in rows {
            let matches = if let Some(stock) = self.stock_mm {
                profile
                    .value(Dimension::ClampingMinMm)
                    .zip(profile.value(Dimension::ClampingMaxMm))
                    .map(|(min, max)| (min..=max).contains(&stock))
            } else if let Some(drill) = self.drill_mm {
                profile.value(Dimension::CuttingDiameterMm).and_then(|d| {
                    if d != drill {
                        return Some(false);
                    }
                    if let Some(depth) = self.depth_mm {
                        profile
                            .value(Dimension::MaxDrillingDepthMm)
                            .map(|max| depth <= max)
                    } else {
                        Some(true)
                    }
                })
            } else if let Some(model) = model {
                (!profile.supported_models.is_empty()).then(|| profile.supports(model))
            } else if let Some(other) = &target {
                if self.with_product.as_ref() == Some(&row.product.id) {
                    continue;
                }
                for input in &profile.connections {
                    if other
                        .connections
                        .iter()
                        .any(|c| c.side != input.side && c.interface == input.interface)
                        && !row.matched_interfaces.contains(&input.interface)
                    {
                        row.matched_interfaces.push(input.interface.clone());
                    }
                }
                (!profile.connections.is_empty() && !other.connections.is_empty())
                    .then_some(!row.matched_interfaces.is_empty())
            } else {
                None
            };
            match matches {
                Some(true) => {
                    row.measurements = profile.measurements;
                    candidates.push(row);
                }
                Some(false) => {}
                None => unchecked += 1,
            }
        }
        candidates.sort_by_key(|c| {
            (
                c.available == 0,
                c.product.name.clone(),
                c.product.id.clone(),
            )
        });
        Ok(Fit {
            target_revision, candidates, machines, directory_status:fleet.status, unchecked,
            notice:"Nominal matches only. Verify the exact setup, options, clearances, load limits and condition before use.".into(),
        })
    }
}

impl Profile {
    pub(crate) fn agrees_with(&self, g: &Geometry) -> bool {
        use Dimension::*;
        if !g.verified {
            return true;
        }
        [
            (g.diameter_mm, CuttingDiameterMm),
            (g.shank_mm, ShankDiameterMm),
            (g.cutting_length_mm, CuttingLengthMm),
            (g.length_mm, LengthMm),
            (g.tip_angle_deg, TipAngleDeg),
            (g.flutes.map(f64::from), Flutes),
            (g.jaw_width_mm, JawWidthMm),
            (g.clamping_range_mm, ClampingMaxMm),
        ]
        .into_iter()
        .all(|(verified, dimension)| {
            verified
                .zip(self.value(dimension))
                .is_none_or(|(a, b)| a == b)
        }) && self.connections.iter().all(|c| match c.interface {
            Interface::RoundShank { diameter_mm } if c.side == crate::catalog::Side::Presents => {
                g.shank_mm.is_none_or(|shank| shank == diameter_mm)
            }
            _ => true,
        })
    }
    fn value(&self, dimension: Dimension) -> Option<f64> {
        self.measurements
            .iter()
            .find(|m| m.dimension == dimension)
            .map(|m| m.value)
    }
    fn supports(&self, model: &str) -> bool {
        self.supported_models
            .iter()
            .any(|s| s.model.eq_ignore_ascii_case(model))
    }
}
