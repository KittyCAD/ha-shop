//! Read-only adapter. Raw receipts stay in this process and never go to Shop.
//! The live path is deliberately fixed to Ramp's production agent profile.
use anyhow::{Context as _, Result, bail, ensure};
use clap::Args;
use ha_shop::{
    digest,
    model::Kind,
    ramp::{RampBatch, RampLine},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

#[derive(Args)]
pub(crate) struct Scan {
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
    merchant_name: Option<String>,
    spend_allocation_name: Option<String>,
    receipt_uuids: Option<Vec<String>>,
    state: Option<String>,
    amount_value: Option<String>,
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
    line_items: Option<Vec<Option<Line>>>,
}
#[derive(Deserialize)]
struct Line {
    item_name: Option<String>,
    description: Option<String>,
    name: Option<String>,
    item_quantity: Option<Amount>,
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

fn agent<T: DeserializeOwned>(
    resource: &str,
    operation: &str,
    body: &impl Serialize,
) -> Result<Envelope<T>> {
    let bytes = serde_json::to_vec(body)?;
    let mut child = Command::new("ramp")
        .args([
            "--profile",
            "agent",
            "--env",
            "production",
            "--no-input",
            "--agent",
            resource,
            operation,
            "--json",
            "-",
        ])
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
    let envelope:Envelope<T>=serde_json::from_slice(&output.stdout).map_err(|_|anyhow::anyhow!(
        "Ramp {resource} {operation}: unexpected response; check the CLI version, agent profile and receipt permissions"
    ))?;
    if let Some(error) = envelope.error {
        if error.code == 401 {
            bail!("Ramp production agent is not signed in; check ramp --profile agent auth status");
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
    [
        "lang technik",
        "lang technovation",
        "haas tooling",
        "haas automation",
        "haas tool",
        "msc industrial",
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
    for (kind, terms) in [
        (Kind::Jaw, &["jaw", "jaws", "topjaw", "softjaws"][..]),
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
                "clamping stud",
                "clamping spigot",
                "clamping device",
            ],
        ),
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
        (Kind::Extension, &["tool extension"]),
        (Kind::Insert, &["insert", "inserts"]),
        (Kind::Reamer, &["reamer", "reamers"]),
        (Kind::Tap, &["tap", "taps"]),
        (
            Kind::SpotDrill,
            &["spot drill", "spotting drill", "center drill"],
        ),
        (Kind::Drill, &["drill", "drills", "drillbit", "drillbits"]),
        (Kind::FaceMill, &["face mill", "facemill", "shell mill"]),
        (Kind::ChamferMill, &["chamfer mill", "chamfermill"]),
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
    let s = value?.split_whitespace().collect::<Vec<_>>().join(" ");
    (!s.is_empty()
        && s.len() <= maximum
        && !s.contains(['@', '$', '€', '£'])
        && !s.contains("://")
        && !s.chars().any(char::is_control)
        && !s.starts_with(['=', '+', '-']))
    .then_some(s)
}
fn candidate(receipt: &str, index: usize, line: Line, known_supplier: bool) -> Option<RampLine> {
    let name = clean(line.item_name.or(line.description).or(line.name), 220)?;
    let normalized = name.to_lowercase();
    if [
        "ship",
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
        "surcharge",
    ]
    .iter()
    .any(|s| normalized.starts_with(s))
    {
        return None;
    }
    let kind = classify(&name);
    if kind == Kind::Other && !known_supplier {
        return None;
    }
    let units = match line.item_quantity.or(line.quantity) {
        Some(Amount::Number(number)) => Some(number),
        Some(Amount::Text(raw)) => raw.trim().parse::<f64>().ok(),
        None => None,
    };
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
    })
}

#[derive(Default)]
struct Review {
    lines: Vec<RampLine>,
    receipts: BTreeSet<String>,
    missing_lines: usize,
    skipped: usize,
}
impl Review {
    fn read(&mut self, receipt: Receipt, supplier_hint: bool, extra: &[String]) -> Result<()> {
        ensure!(
            !receipt.receipt_uuid.is_empty(),
            "Ramp returned a receipt without an ID"
        );
        if !self.receipts.insert(receipt.receipt_uuid.clone()) {
            return Ok(());
        }
        let known = supplier_hint
            || receipt
                .structured_data
                .as_ref()
                .and_then(|d| d.merchant_name.as_deref())
                .is_some_and(|s| supplier(s, extra));
        let Some(lines) = receipt
            .structured_data
            .and_then(|d| d.line_items)
            .filter(|v| !v.is_empty())
        else {
            self.missing_lines += 1;
            return Ok(());
        };
        for (index, line) in lines.into_iter().enumerate() {
            if let Some(line) = line.and_then(|l| candidate(&receipt.receipt_uuid, index, l, known))
            {
                self.lines.push(line);
            } else {
                self.skipped += 1;
            }
        }
        Ok(())
    }
}

fn references(scan: &Scan) -> Result<BTreeMap<String, bool>> {
    let mut ids = BTreeMap::new();
    let mut visited = BTreeSet::new();
    let mut cursor = None;
    let (mut transactions, mut missing, mut excluded) = (0, 0, 0);
    loop {
        let page = agent::<Page>(
            "transactions",
            "list",
            &PurchaseQuery {
                rationale: PURPOSE,
                transactions_to_retrieve: "all_transactions_across_entire_business",
                state: "cleared",
                page_size: 100,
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
            if (!relevant && !scan.all_receipts)
                || tx.state.is_some_and(|s| !s.eq_ignore_ascii_case("cleared"))
                || tx
                    .amount_value
                    .and_then(|s| s.parse::<f64>().ok())
                    .is_some_and(|n| n <= 0.)
            {
                excluded += 1;
                continue;
            }
            let Some(references) = tx.receipt_uuids else {
                missing += 1;
                continue;
            };
            for id in references {
                ids.entry(id)
                    .and_modify(|value| *value |= relevant)
                    .or_insert(relevant);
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
            let response = agent::<ReceiptPage>(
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
                if receipt.transaction_uuid.is_some() || receipt.reimbursement_uuid.is_some() {
                    ids.entry(receipt.receipt_uuid).or_insert(false);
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

pub(crate) fn scan(scan: &Scan) -> Result<()> {
    let mut review = Review::default();
    if let Some(file) = &scan.input {
        let response: Envelope<ReceiptPage> = super::read(file)?;
        ensure!(
            response.error.is_none() && !response.data.is_empty(),
            "expected a successful Ramp receipts get response"
        );
        for page in response.data {
            for receipt in page.receipts {
                review.read(receipt, false, &scan.merchant)?;
            }
        }
    } else {
        let ids = references(scan)?;
        let keys = ids.keys().cloned().collect::<Vec<_>>();
        for chunk in keys.chunks(10) {
            let response = agent::<ReceiptPage>(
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
                let known = ids.get(&receipt.receipt_uuid).copied().unwrap_or_default();
                review.read(receipt, known, &scan.merchant)?;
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
    review.lines.sort_by(|a, b| a.source_key.cmp(&b.source_key));
    if review.lines.len() > 500 {
        eprintln!("Split the reviewed batch into groups of at most 500 lines.");
    }
    super::output(&RampBatch {
        lines: review.lines,
    })
}
