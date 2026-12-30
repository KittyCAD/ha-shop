//! Read-only adapter. Raw receipts stay in this process and never go to Shop.
//! Production only. Never retry under a different Ramp identity.
use anyhow::{Context as _, Result, bail, ensure};
use clap::{Args, ValueEnum};
use ha_shop::{
    digest,
    model::Kind,
    ramp::{Checked, Decision, RampBatch, RampLine, Source, SourceCheck, SourceChecks},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Profile {
    Agent,
    Human,
}
impl Profile {
    fn name(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::Human => "human",
        }
    }
}

#[derive(Args)]
pub(crate) struct Scan {
    /// Explicit Ramp identity. Use human for a read-only Google/SSO login.
    #[arg(long, value_enum, default_value = "agent", conflicts_with = "input")]
    profile: Profile,
    /// Check only opaque keys against Shop. Omit confirmed duplicates, keep conflicts.
    #[arg(long)]
    pub(super) new_only: bool,
    /// Use a private Ramp receipts get JSON response instead of calling Ramp.
    #[arg(long,conflicts_with_all=["start_at","end_at","search","merchant","all_receipts"])]
    input: Option<PathBuf>,
    /// Inclusive ISO 8601 transaction time (paired with --end-at).
    #[arg(long, requires = "end_at")]
    start_at: Option<String>,
    /// Exclusive ISO 8601 transaction time.
    #[arg(long, requires = "start_at")]
    end_at: Option<String>,
    /// Additional shop supplier or spend-allocation substring. Repeatable.
    #[arg(long)]
    merchant: Vec<String>,
    /// Also inspect attached receipts from unrecognized suppliers for tool lines.
    #[arg(long)]
    all_receipts: bool,
    /// Supplement card purchases with a bounded Ramp OCR search, including reimbursements.
    #[arg(long)]
    search: Vec<String>,
}

#[derive(Deserialize)]
struct Envelope<T> {
    data: Vec<T>,
    error: Option<RampError>,
    pagination: Option<Pagination>,
}
#[derive(Deserialize)]
struct Pagination {
    next_cursor: Option<String>,
}
#[derive(Deserialize)]
struct RampError {
    code: u16,
}
#[derive(Deserialize)]
struct Page {
    transactions: Vec<Transaction>,
    next_page_cursor: Option<String>,
}
#[derive(Deserialize)]
struct Transaction {
    transaction_uuid: Option<String>,
    merchant_name: Option<String>,
    spend_allocation_name: Option<String>,
    receipt_uuids: Option<Vec<String>>,
    state: Option<String>,
    amount_value: Option<Amount>,
}
#[derive(Deserialize)]
struct ReceiptPage {
    receipts: Vec<Receipt>,
    next_offset: Option<usize>,
}
#[derive(Deserialize)]
struct Receipt {
    receipt_uuid: String,
    structured_data: Option<Structured>,
    transaction_uuid: Option<String>,
    reimbursement_uuid: Option<String>,
}
#[derive(Deserialize)]
struct Structured {
    merchant_name: Option<String>,
    total_amount: Option<Amount>,
    line_items: Option<Vec<Option<Line>>>,
}
#[derive(Deserialize)]
struct Line {
    item_name: Option<String>,
    description: Option<String>,
    name: Option<String>,
    item_quantity: Option<Amount>,
    item_total_price: Option<Amount>,
    quantity: Option<Amount>,
    manufacturer: Option<String>,
    part_number: Option<String>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Amount {
    Text(String),
    Number(f64),
}

impl Amount {
    fn number(self) -> Option<f64> {
        match self {
            Self::Text(raw) => raw.trim().parse().ok(),
            Self::Number(number) => Some(number),
        }
    }
}

const PURPOSE: &str = "Find shop tools and workholding on receipts for a physical inventory review";
#[derive(Serialize)]
struct PurchaseQuery<'a> {
    rationale: &'static str,
    transactions_to_retrieve: &'static str,
    state: &'static str,
    page_size: u16,
    details_to_include_in_response: [&'static str; 1],
    #[serde(skip_serializing_if = "Option::is_none")]
    start_at: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end_at: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_page_cursor: Option<&'a str>,
}
#[derive(Serialize)]
struct Search<'a> {
    rationale: &'static str,
    scope: &'static str,
    query: &'a str,
    offset: usize,
    page_size: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    received_after: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    received_before: Option<&'a str>,
}
#[derive(Serialize)]
struct Lookup<'a> {
    rationale: &'static str,
    receipt_uuids: &'a [String],
    include_download_links: bool,
}

fn ramp<T: DeserializeOwned>(
    profile: Profile,
    resource: &str,
    operation: &str,
    body: &impl Serialize,
) -> Result<Envelope<T>> {
    let bytes = serde_json::to_vec(body)?;
    let mut child = Command::new("ramp")
        .args([
            "--profile",
            profile.name(),
            "--env",
            "production",
            "--no-input",
            "--agent",
            resource,
            operation,
            "--json",
            "-",
        ])
        .env_remove("RAMP_ACCESS_TOKEN")
        .env_remove("HOME_ASSISTANT_TOKEN")
        .env_remove("HOME_ASSISTANT_TOKEN_FILE")
        .env_remove("SHOP_TOKEN")
        .env_remove("SHOP_TOKEN_FILE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("start the Ramp CLI")?;
    let input = child
        .stdin
        .take()
        .context("open Ramp CLI input")?
        .write_all(&bytes);
    let output = child.wait_with_output().context("read Ramp CLI response")?;
    let envelope: Envelope<T> = serde_json::from_slice(&output.stdout).map_err(|_| {
        anyhow::anyhow!(
            "Ramp {resource} {operation}: unexpected response; check the CLI version, selected profile and receipt permissions"
        )
    })?;
    if let Some(error) = envelope.error {
        if error.code == 401 {
            bail!(
                "Ramp production profile {} is not signed in; check ramp --profile {} --env production auth status",
                profile.name(),
                profile.name()
            );
        }
        bail!(
            "Ramp {resource} {operation} failed ({}); no batch emitted",
            error.code
        );
    }
    ensure!(
        input.is_ok() && output.status.success() && !envelope.data.is_empty(),
        "Ramp did not return a complete response; no batch emitted"
    );
    Ok(envelope)
}

fn supplier(name: &str, extra: &[String]) -> bool {
    let name = name.to_lowercase();
    name.trim() == "msc"
        || [
            "lang technik",
            "lang technovation",
            "haas tooling",
            "haas automation",
            "haas tool",
            "msc industrial",
            "industrial supply",
            "mscdirect",
            "mcmaster",
            "grainger",
            "harvey tool",
            "helical solutions",
            "sandvik",
            "kennametal",
            "iscar",
            "maritool",
            "shars",
            "tormach",
            "travers tool",
            "ab tools",
            "datron",
            "guhring",
            "haimer",
            "hennig",
            "lyndex",
            "glacern",
            "schunk",
            "5th axis",
            "auto cribs",
            "machine shop",
            "machine tools",
            "machining",
            "shop tool",
            "workholding",
            "cutting tool",
            "tooling",
            "cnc shop",
            "harbor freight",
            "littlemachineshop",
            "osg usa",
            "orange vise",
            "kurt workholding",
            "seco tools",
        ]
        .into_iter()
        .any(|s| name.contains(s))
        || extra
            .iter()
            .any(|s| !s.trim().is_empty() && name.contains(&s.trim().to_lowercase()))
}

fn classify(label: &str) -> Kind {
    let words = format!(
        " {} ",
        label
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    );
    let has = |term: &str| words.contains(&format!(" {term} "));
    // These compound names have a different role than the nouns in them.
    // A tap wrench is not a tap and a tool set never goes into one pocket.
    for (kind, terms) in [
        (Kind::Vise, &["vise base"][..]),
        (
            Kind::Fixture,
            &[
                "clamping stud",
                "clamping studs",
                "spacer studs",
                "workpiece end stop",
                "workpiece stop",
                "boring ring",
                "parallel set",
                "set of parallels",
                "setup blocks",
                "t slot nut",
            ],
        ),
        (
            Kind::MeasuringTool,
            &[
                "caliper",
                "calipers",
                "micrometer",
                "micrometers",
                "pin gauge",
                "pin gage",
                "plug gauge",
                "plug gage",
                "ring gauge",
                "indicator holder",
                "dial indicator",
                "test indicator",
                "combination square",
                "ruler",
                "tape measure",
                "angle block",
            ],
        ),
        (
            Kind::ToolSet,
            &[
                "drill set",
                "drill bit set",
                "bit set",
                "collet set",
                "collet kit",
                "toolholder kit",
                "tooling starter kit",
                "tool set",
                "wrench set",
                "hex key set",
                "file set",
                "socket set",
                "screwdriver set",
                "tool kit",
            ],
        ),
        (
            Kind::PowerTool,
            &[
                "cordless drill",
                "power drill",
                "hammer drill",
                "drill driver",
                "impact driver",
                "angle grinder",
                "soldering iron",
                "chop saw",
                "ultrasonic cleaner",
                "power saw",
                "circular saw",
                "jigsaw",
            ],
        ),
        (
            Kind::HandTool,
            &[
                "wrench",
                "wrenches",
                "pliers",
                "crimper",
                "screwdriver",
                "snips",
                "mallet",
                "scriber",
                "center punch",
                "punch down tool",
                "wire cutters",
                "tube cutter",
                "scissors",
                "deburr tool",
                "deburring tool",
                "hex key",
                "grease gun",
                "caulk gun",
            ],
        ),
        (
            Kind::Accessory,
            &[
                "feeder roll",
                "insert screw",
                "pull stud",
                "pull studs",
                "replacement stylus",
                "chip clearing fan",
                "chuck support",
                "reduction sleeve",
                "tool cabinet",
                "pegboard",
                "coolant tank",
            ],
        ),
        (Kind::Jaw, &["jaw", "jaws", "topjaw", "softjaws"]),
        (
            Kind::Plate,
            &[
                "quick point",
                "quickpoint",
                "fixture plate",
                "base plate",
                "zero point plate",
            ],
        ),
        (Kind::Vise, &["vise", "vises", "makro grip", "makrogrip"]),
        (
            Kind::Fixture,
            &[
                "fixture",
                "workholding",
                "clamping spigot",
                "clamping device",
            ],
        ),
        (
            Kind::Extension,
            &["tool extension", "extended collet chuck"],
        ),
        (Kind::Collet, &["chuck collet"]),
        (
            Kind::Holder,
            &[
                "holder",
                "toolholder",
                "toolholders",
                "holders",
                "chuck",
                "arbor",
            ],
        ),
        (Kind::Collet, &["collet", "collets"]),
        (Kind::Insert, &["insert", "inserts"]),
        (Kind::Reamer, &["reamer", "reamers"]),
        (Kind::Tap, &["tap", "taps"]),
        (
            Kind::SpotDrill,
            &["spot drill", "spotting drill", "center drill"],
        ),
        (Kind::Drill, &["drill", "drills", "drillbit", "drillbits"]),
        (Kind::FaceMill, &["face mill", "facemill", "shell mill"]),
        (Kind::ThreadMill, &["thread mill", "threadmill"]),
        (
            Kind::ChamferMill,
            &[
                "chamfer mill",
                "chamfermill",
                "chamfer end mill",
                "chamfering end mill",
            ],
        ),
        (
            Kind::EndMill,
            &["endmill", "end mill", "endmills", "end mills", "ball nose"],
        ),
        (
            Kind::Consumable,
            &["coolant", "cutting fluid", "cutting oil"],
        ),
    ] {
        if terms.iter().any(|t| has(t)) {
            return kind;
        }
    }
    Kind::Other
}
fn clean(value: Option<String>, maximum: usize) -> Option<String> {
    // Legacy receipt OCR sometimes exposes the Windows-1252 trademark byte
    // as U+0099. Normalize just that mark; reject other control characters.
    let s = value?
        .replace('\u{99}', "™")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    (!s.is_empty()
        && s.len() <= maximum
        && !s.contains(['@', '$', '€', '£'])
        && !s.contains("://")
        && !s.chars().any(char::is_control)
        && !s.starts_with(['=', '+', '-']))
    .then_some(s)
}
fn candidate(receipt: &str, index: usize, line: Line, known_supplier: bool) -> Option<RampLine> {
    if line
        .item_total_price
        .and_then(Amount::number)
        .is_some_and(|n| n < 0.)
    {
        return None;
    }
    let name = clean(line.item_name.or(line.description).or(line.name), 220)?;
    let normalized = name.to_lowercase();
    if [
        "ship",
        "shipping",
        "handling",
        "sales tax",
        "tax",
        "freight",
        "postage",
        "discount",
        "service charge",
        "delivery",
        "subtotal",
        "total",
        "credit",
        "refund",
        "return",
        "payment",
        "invoice",
        "order #",
        "bill to",
        "sold to",
        "customer",
        "balance",
        "fee",
        "fees",
        "surcharge",
        "duty",
        "tariff",
    ]
    .iter()
    .any(|s| {
        normalized
            .strip_prefix(s)
            .is_some_and(|rest| rest.chars().next().is_none_or(|ch| !ch.is_alphanumeric()))
    }) {
        return None;
    }
    let kind = classify(&name);
    if kind == Kind::Other && !known_supplier {
        return None;
    }
    let units = line
        .item_quantity
        .or(line.quantity)
        .and_then(Amount::number);
    if units.is_some_and(|n| n <= 0.) {
        return None;
    }
    let quantity = units
        .filter(|n| n.fract() == 0. && (1.0..=1_000_000.).contains(n))
        .map(|n| n as u32);
    let source_key = digest(format!("ramp:receipt:v1:{receipt}:{index}"));
    Some(RampLine {
        source_key,
        name,
        kind,
        quantity,
        manufacturer: clean(line.manufacturer, 128),
        part_number: clean(line.part_number, 128),
        item_id: None,
        source: None,
        resolution: None,
    })
}

// Receipts get does not include the parent card transaction. Carry that
// association from the ledger walk without copying the provider's UUID.
#[derive(Default)]
struct Reference {
    known: bool,
    purchases: BTreeSet<String>,
}
impl Reference {
    fn observe(&mut self, known: bool, purchase: Option<String>) {
        self.known |= known;
        self.purchases.extend(purchase);
    }
    fn purchase(&self) -> Option<String> {
        if self.purchases.len() == 1 {
            self.purchases.first().cloned()
        } else {
            None
        }
    }
}

impl Receipt {
    fn purchase(&self) -> Option<String> {
        self.transaction_uuid
            .as_deref()
            .filter(|id| !id.is_empty())
            .map(digest)
            .or_else(|| {
                self.reimbursement_uuid
                    .as_deref()
                    .filter(|id| !id.is_empty())
                    .map(|id| digest(format!("ramp:reimbursement:v1:{id}")))
            })
    }
}

#[derive(Default)]
struct Review {
    lines: Vec<RampLine>,
    receipts: BTreeSet<String>,
    missing_lines: usize,
    skipped: usize,
}
impl Review {
    fn read(
        &mut self,
        receipt: Receipt,
        reference: Option<&Reference>,
        extra: &[String],
    ) -> Result<()> {
        ensure!(
            !receipt.receipt_uuid.is_empty(),
            "Ramp returned a receipt without an ID"
        );
        if !self.receipts.insert(receipt.receipt_uuid.clone()) {
            return Ok(());
        }
        let purchase_key = reference
            .filter(|r| !r.purchases.is_empty())
            .map_or_else(|| receipt.purchase(), Reference::purchase);
        let receipt_key = digest(format!("ramp:document:v1:{}", receipt.receipt_uuid));
        let Some(doc) = receipt.structured_data else {
            self.missing_lines += 1;
            return Ok(());
        };
        let known = reference.is_some_and(|r| r.known)
            || doc
                .merchant_name
                .as_deref()
                .is_some_and(|s| supplier(s, extra));
        let refund = doc
            .total_amount
            .and_then(Amount::number)
            .is_some_and(|n| n < 0.);
        let Some(lines) = doc.line_items.filter(|v| !v.is_empty()) else {
            self.missing_lines += 1;
            return Ok(());
        };
        if refund {
            self.skipped += lines.len();
            return Ok(());
        }
        let mut occurrences = BTreeMap::new();
        for (index, line) in lines.into_iter().enumerate() {
            if let Some(mut line) =
                line.and_then(|l| candidate(&receipt.receipt_uuid, index, l, known))
            {
                let identity = line.identity();
                let count = occurrences.entry(identity.clone()).or_insert(0_usize);
                line.source = Some(Source {
                    receipt_key: receipt_key.clone(),
                    line_index: u32::try_from(index)?,
                    purchase_key: purchase_key.clone(),
                    line_key: digest(format!("ramp:row:v1:{identity}:{count}")),
                    scan_key: line.scan_key(),
                });
                *count += 1;
                self.lines.push(line);
            } else {
                self.skipped += 1;
            }
        }
        Ok(())
    }
}

fn references(scan: &Scan) -> Result<BTreeMap<String, Reference>> {
    let mut ids: BTreeMap<String, Reference> = BTreeMap::new();
    let mut excluded_receipts = BTreeSet::new();
    let mut visited = BTreeSet::new();
    let mut cursor = None;
    let (mut transactions, mut missing, mut excluded) = (0, 0, 0);
    loop {
        let page = ramp::<Page>(
            scan.profile,
            "transactions",
            "list",
            &PurchaseQuery {
                rationale: PURPOSE,
                transactions_to_retrieve: "all_transactions_across_entire_business",
                state: "cleared",
                page_size: 200,
                details_to_include_in_response: ["transaction_documentation_and_missing_items"],
                start_at: scan.start_at.as_deref(),
                end_at: scan.end_at.as_deref(),
                next_page_cursor: cursor.as_deref(),
            },
        )?;
        let next = page
            .pagination
            .and_then(|p| p.next_cursor)
            .or_else(|| page.data.last()?.next_page_cursor.clone());
        for tx in page.data.into_iter().flat_map(|p| p.transactions) {
            transactions += 1;
            let relevant = [tx.merchant_name, tx.spend_allocation_name]
                .iter()
                .flatten()
                .any(|name| supplier(name, &scan.merchant));
            if tx.state.is_some_and(|s| !s.eq_ignore_ascii_case("cleared"))
                || tx
                    .amount_value
                    .and_then(Amount::number)
                    .is_some_and(|n| n <= 0.)
            {
                excluded_receipts.extend(tx.receipt_uuids.unwrap_or_default());
                excluded += 1;
                continue;
            }
            if !relevant && !scan.all_receipts {
                excluded += 1;
                continue;
            }
            let Some(references) = tx.receipt_uuids else {
                missing += 1;
                continue;
            };
            let purchase = tx.transaction_uuid.filter(|id| !id.is_empty()).map(digest);
            for id in references {
                ids.entry(id)
                    .or_default()
                    .observe(relevant, purchase.clone());
            }
        }
        let Some(next) = next.filter(|s| !s.is_empty()) else {
            break;
        };
        ensure!(
            visited.insert(next.clone()),
            "Ramp transaction pagination repeated; no batch emitted"
        );
        cursor = Some(next);
    }
    eprintln!(
        "{transactions} transactions examined; {excluded} outside selection; {missing} missing receipt metadata."
    );
    for query in &scan.search {
        let mut offset = 0;
        let mut matches = 0;
        loop {
            let response = ramp::<ReceiptPage>(
                scan.profile,
                "receipts",
                "search",
                &Search {
                    rationale: PURPOSE,
                    scope: "accessible",
                    query,
                    offset,
                    page_size: 50,
                    received_after: scan.start_at.as_deref(),
                    received_before: scan.end_at.as_deref(),
                },
            )?;
            let next = response.data.last().and_then(|p| p.next_offset);
            for receipt in response.data.into_iter().flat_map(|p| p.receipts) {
                matches += 1;
                if let Some(purchase) = receipt.purchase()
                    && !excluded_receipts.contains(&receipt.receipt_uuid)
                {
                    ids.entry(receipt.receipt_uuid)
                        .or_default()
                        .observe(false, Some(purchase));
                }
            }
            let Some(next) = next else {
                break;
            };
            ensure!(
                next > offset && next <= 100,
                "unexpected Ramp search offset"
            );
            offset = next;
        }
        eprintln!(
            "{matches} OCR candidates. Search covers indexed receipts only (top 100); narrow dates if needed."
        );
    }
    Ok(ids)
}

pub(crate) async fn scan(scan: &Scan, api: Option<&super::Api>) -> Result<()> {
    let mut review = Review::default();
    if let Some(file) = &scan.input {
        let response: Envelope<ReceiptPage> = super::read(file)?;
        ensure!(
            response.error.is_none() && !response.data.is_empty(),
            "expected a successful Ramp receipts get response"
        );
        for page in response.data {
            for receipt in page.receipts {
                review.read(receipt, None, &scan.merchant)?;
            }
        }
    } else {
        let ids = references(scan)?;
        let keys = ids.keys().cloned().collect::<Vec<_>>();
        for chunk in keys.chunks(25) {
            let response = ramp::<ReceiptPage>(
                scan.profile,
                "receipts",
                "get",
                &Lookup {
                    rationale: PURPOSE,
                    receipt_uuids: chunk,
                    include_download_links: false,
                },
            )?;
            for receipt in response.data.into_iter().flat_map(|p| p.receipts) {
                ensure!(
                    chunk.contains(&receipt.receipt_uuid),
                    "unexpected Ramp receipt ID"
                );
                let reference = ids.get(&receipt.receipt_uuid);
                review.read(receipt, reference, &scan.merchant)?;
            }
            ensure!(
                chunk.iter().all(|id| review.receipts.contains(id)),
                "incomplete receipt response; no batch emitted"
            );
        }
    }
    eprintln!(
        "{} receipts; {} not itemized; {} excluded lines; {} candidates. Review names, quantities, classifications and duplicates before preview.",
        review.receipts.len(),
        review.missing_lines,
        review.skipped,
        review.lines.len()
    );
    review
        .lines
        .sort_by(|a, b| scan_order(a).cmp(&scan_order(b)));
    if let Some(api) = api {
        review.lines = pending(api, review.lines).await?;
    }
    if review.lines.len() > 500 {
        eprintln!("Split the reviewed batch into groups of at most 500 lines.");
    }
    super::output(&RampBatch {
        lines: review.lines,
    })
}

fn payment(source: &Source) -> &str {
    source
        .purchase_key
        .as_deref()
        .unwrap_or(&source.receipt_key)
}

fn scan_order(line: &RampLine) -> Option<(&str, &str, u32)> {
    line.source
        .as_ref()
        .map(|s| (payment(s), s.receipt_key.as_str(), s.line_index))
}

async fn pending(api: &super::Api, lines: Vec<RampLine>) -> Result<Vec<RampLine>> {
    let mut already_seen = 0;
    let mut uncertain = 0;
    let mut keep = Vec::new();
    // Keep all attachments for one payment in the same source check. A
    // prefix at a request boundary cannot prove an entire order is identical.
    let mut remaining = lines.as_slice();
    while !remaining.is_empty() {
        let mut end = remaining.len().min(500);
        if let Some(next) = remaining.get(end).and_then(|line| line.source.as_ref()) {
            let same_payment = |line: &RampLine| {
                line.source
                    .as_ref()
                    .is_some_and(|source| payment(source) == payment(next))
            };
            while end > 0 && same_payment(&remaining[end - 1]) {
                end -= 1;
            }
            if end == 0 {
                let count = remaining
                    .iter()
                    .take_while(|line| same_payment(line))
                    .count();
                uncertain += count;
                keep.extend_from_slice(&remaining[..count]);
                remaining = &remaining[count..];
                continue;
            }
        }
        let (chunk, rest) = remaining.split_at(end);
        remaining = rest;
        let queries = chunk
            .iter()
            .map(|line| {
                Ok(SourceCheck {
                    source_key: line.source_key.clone(),
                    source: line.source.clone().context("missing Ramp source")?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let checked = super::send::<Checked>(
            api.request(reqwest::Method::POST, "/imports/check")
                .json(&SourceChecks { lines: queries }),
        )
        .await?;
        ensure!(
            checked.decisions.len() == chunk.len(),
            "incomplete source check; no batch emitted"
        );
        for (line, decision) in chunk.iter().zip(checked.decisions) {
            if decision == Decision::Duplicate {
                already_seen += 1;
            } else {
                uncertain += usize::from(decision == Decision::Conflict);
                keep.push(line.clone());
            }
        }
    }
    eprintln!(
        "{already_seen} confirmed duplicates omitted; {uncertain} possible conflicts kept for review."
    );
    Ok(keep)
}
