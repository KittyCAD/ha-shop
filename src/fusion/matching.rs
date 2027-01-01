use std::collections::{BTreeMap, BTreeSet};

use crate::{
    catalog::{Authority, Dimension, Identity, Profile, Sheet},
    error::Error::{self, Conflict, NotFound},
    fusion::{Choice, Component, ComponentMatch, DecisionRecord, MatchState, Role},
    model::{Kind, Product},
};

type Code = (String, String);
// Only allow for round-off in decimal inch conversions.
const TOLERANCE_MM: f64 = 0.001;

pub(super) fn normalize(value: Option<&str>) -> Option<String> {
    let value = value?.trim().to_lowercase();
    match value.as_str() {
        "" | "-" | "?" | "none" | "unknown" | "n/a" | "generic" | "default" | "0" => None,
        _ => Some(value),
    }
}

pub(super) fn maker(value: Option<&str>) -> Option<String> {
    // The product page, supplied .json library and Fusion's older
    // library use different names for the same manufacturer. No substring
    // matching or punctuation stripping on vendors or order codes.
    let value = normalize(value)?;
    Some(match value.as_str() {
        "haas automation" | "haas tooling" => "haas".into(),
        "helical" => "helical solutions".into(),
        _ => value,
    })
}

fn code(vendor: Option<&str>, number: Option<&str>) -> Option<Code> {
    Some((maker(vendor)?, normalize(number)?))
}

struct Candidate {
    identity: Identity,
    dimensions: Vec<(Dimension, f64)>,
}

impl Candidate {
    fn agrees(&self, c: &Component) -> bool {
        use Dimension::*;
        if !c.role.accepts(&self.identity) {
            return false;
        }
        // A tool number is local to a program. Neither T nor the name, GUID,
        // diameter or a familiar-looking part number proves interchangeability.
        let kind = match c.kind.as_deref() {
            Some("flat end mill" | "ball end mill" | "bull nose end mill") => Some(Kind::EndMill),
            Some("face mill") => Some(Kind::FaceMill),
            Some("chamfer mill") => Some(Kind::ChamferMill),
            Some("drill") => Some(Kind::Drill),
            Some("spot drill") => Some(Kind::SpotDrill),
            Some("reamer") => Some(Kind::Reamer),
            Some("tap left hand" | "tap right hand") => Some(Kind::Tap),
            Some("thread mill") => Some(Kind::ThreadMill),
            _ => None,
        };
        if kind.is_some_and(|k| self.identity.kind != k) {
            return false;
        }
        self.dimensions.iter().all(|(dimension, nominal)| {
            let observed = match dimension {
                CuttingDiameterMm => c.diameter_mm,
                ShankDiameterMm => c.shank_mm,
                LengthMm if c.role == Role::Cutter => c.length_mm,
                GaugeLengthMm if c.role == Role::Holder => c.length_mm,
                Flutes => c.flutes.map(f64::from),
                _ => None,
            };
            observed.is_none_or(|v| (nominal - v).abs() <= TOLERANCE_MM)
        })
    }
}

#[derive(Default)]
struct Kits {
    // One entry per parent product, independent of bins, receipts and quantities.
    related: BTreeMap<String, Identity>,
    holder_gauges: BTreeMap<String, f64>,
}

impl Kits {
    fn identify(&self, c: &Component) -> MatchState {
        let Some(gauge) = c.length_mm else {
            return MatchState::Review;
        };
        if c.role != Role::Holder
            || c.kind.as_deref() != Some("holder")
            || self.holder_gauges.is_empty()
        {
            return MatchState::Review;
        }
        // Check every parent, including those beyond the display limit.
        let (min, max) = self
            .holder_gauges
            .values()
            .fold((gauge, gauge), |(lo, hi), &g| (lo.min(g), hi.max(g)));
        if max - min <= TOLERANCE_MM {
            MatchState::Kit
        } else {
            MatchState::Conflict
        }
    }
}

#[derive(Default)]
pub(crate) struct Matcher {
    products: BTreeMap<String, Candidate>,
    exact: BTreeMap<Code, BTreeSet<String>>,
    aliases: BTreeMap<Code, BTreeSet<String>>,
    numbers: BTreeMap<String, BTreeSet<String>>,
    kits: BTreeMap<Code, Kits>,
}

impl Matcher {
    /// A documented alternate order code can put a catalog item in the
    /// picker. It cannot confirm an identity without stronger evidence.
    pub(crate) fn reference_numbers(&mut self, sheet: &Sheet) {
        for source in &sheet.sources {
            if source.authority != Authority::Inventory
                && source.cross_reference.is_some()
                && let Some(number) = normalize(source.part_number.as_deref())
            {
                self.numbers
                    .entry(number)
                    .or_default()
                    .insert(sheet.product.id.clone());
            }
        }
    }

    pub(crate) fn reference_kit(&mut self, sheet: &Sheet) {
        if sheet.product.kind != Kind::ToolSet {
            return;
        }
        let vendor = sheet.product.manufacturer.as_deref();
        for source in &sheet.sources {
            if source.authority == Authority::Manufacturer
                && source.cross_reference.is_some()
                && let Some(key) = code(vendor, source.part_number.as_deref())
            {
                self.kits
                    .entry(key)
                    .or_default()
                    .related
                    .insert(sheet.product.id.clone(), sheet.product.clone());
            }
        }
        // A cross-reference alone can also be an accessory or alternate SKU.
        // Only explicitly documented membership can identify a holder.
        for holder in &sheet.profile.kit_holders {
            if let Some(key) = code(vendor, Some(&holder.part_number))
                && let Some(kits) = self.kits.get_mut(&key)
            {
                kits.holder_gauges
                    .insert(sheet.product.id.clone(), holder.gauge_length_mm);
            }
        }
    }
    pub(crate) fn insert(&mut self, p: Product, profile: Option<Profile>, aliases: Vec<Code>) {
        let id = &p.id;
        if let Some(number) = normalize(p.part_number.as_deref()) {
            self.numbers.entry(number).or_default().insert(id.clone());
        }
        if let Some(key) = code(p.manufacturer.as_deref(), p.part_number.as_deref()) {
            self.exact.entry(key).or_default().insert(id.clone());
        }
        for (vendor, part) in aliases {
            if let Some(key) = code(Some(&vendor), Some(&part)) {
                self.numbers
                    .entry(key.1.clone())
                    .or_default()
                    .insert(id.clone());
                self.aliases.entry(key).or_default().insert(id.clone());
            }
        }
        let g = &p.geometry;
        let mut dimensions: Vec<_> = [
            (Dimension::CuttingDiameterMm, g.diameter_mm),
            (Dimension::ShankDiameterMm, g.shank_mm),
            (Dimension::LengthMm, g.length_mm),
            (Dimension::Flutes, g.flutes.map(f64::from)),
        ]
        .into_iter()
        .filter_map(|(d, value)| value.map(|v| (d, v)))
        .collect();
        if let Some(profile) = profile {
            dimensions.extend(
                profile
                    .measurements
                    .into_iter()
                    .map(|m| (m.dimension, m.value)),
            );
        }
        self.products.insert(
            id.clone(),
            Candidate {
                identity: Identity::from(&p),
                dimensions,
            },
        );
    }

    pub(crate) fn check(&self, part: &Component, chosen: &Identity) -> Result<(), Error> {
        let product = self.products.get(&chosen.id).ok_or(NotFound)?;
        if product.identity != *chosen {
            return Err(Conflict("the product has changed, review it again"));
        }
        if !product.agrees(part) {
            return Err(Conflict(
                "tool type or dimensions disagree with the selected product",
            ));
        }
        Ok(())
    }

    pub(crate) fn resolve(
        &self,
        id: String,
        component: Component,
        decision: Option<DecisionRecord>,
    ) -> ComponentMatch {
        let mut result = ComponentMatch {
            id,
            revision: decision.as_ref().map_or(0, |d| d.revision),
            component,
            state: MatchState::Review,
            product: None,
            candidates: Vec::new(),
            kit_references: Vec::new(),
            decision,
        };
        let c = &result.component;
        let key = code(c.vendor.as_deref(), c.part_number.as_deref());
        let kits = key.as_ref().and_then(|k| self.kits.get(k));
        match result.decision.as_ref().map(|d| &d.choice) {
            Some(Choice::Link { product }) => {
                if self.check(c, product).is_ok() {
                    result.product = Some(product.clone());
                    result.state = MatchState::Confirmed;
                } else {
                    result.state = MatchState::Stale;
                }
            }
            Some(Choice::Unmatch) => result.state = MatchState::Unmatched,
            Some(Choice::Reset) | None => {
                if let Some(key) = key {
                    let direct = self.exact.get(&key);
                    let ids: BTreeSet<_> = direct
                        .into_iter()
                        .chain(self.aliases.get(&key))
                        .flatten()
                        .collect();
                    let mut products = ids
                        .iter()
                        .filter_map(|id| self.products.get(*id))
                        .filter(|p| c.role.accepts(&p.identity));
                    if let Some(p) = products.next() {
                        result.state = if products.next().is_some() {
                            MatchState::Ambiguous
                        } else if !p.agrees(c) {
                            MatchState::Conflict
                        } else {
                            result.product = Some(p.identity.clone());
                            if direct.is_some_and(|d| d.contains(&p.identity.id)) {
                                MatchState::Exact
                            } else {
                                MatchState::Catalog
                            }
                        };
                    } else if ids.is_empty()
                        && let Some(kits) = kits
                    {
                        // Never use a kit to bypass a direct match or conflict.
                        result.state = kits.identify(c);
                    }
                }
            }
        }
        if let Some(kits) = kits {
            result.kit_references = kits
                .related
                .values()
                .filter(|p| {
                    result.state != MatchState::Kit || kits.holder_gauges.contains_key(&p.id)
                })
                .take(8)
                .cloned()
                .collect();
        }
        if result.product.is_none()
            && result.state != MatchState::Kit
            && let Some(number) = normalize(c.part_number.as_deref())
            && let Some(ids) = self.numbers.get(&number)
        {
            result.candidates = ids
                .iter()
                .filter_map(|id| self.products.get(id))
                .filter(|p| p.agrees(c))
                .take(8)
                .map(|p| p.identity.clone())
                .collect();
        }
        result
    }
}
