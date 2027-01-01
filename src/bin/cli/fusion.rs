use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
};

use anyhow::{Context as _, Result, ensure};
use clap::{Args, Subcommand};
use ha_shop::{
    assets::check_hash,
    catalog::Identity,
    fusion::{
        CamDocument, Choice, ComponentMatch, DecisionRecord, DocumentView, Library, MAX_DOCUMENT,
        SavedDocument,
    },
    model::Product,
};
use reqwest::Method;
use serde::Serialize;

use crate::{Api, Input, commit, output, send, valid_id};

const DOCUMENTS: &str = "/fusion/documents";

fn digest(value: &str) -> Result<String, String> {
    check_hash(value).map_err(|e| e.to_string())?;
    Ok(value.into())
}

#[derive(Args)]
pub(crate) struct Component {
    /// Component ID from fusion review (not the T number).
    #[arg(value_parser=digest)]
    id: String,
    /// Require the decision version displayed by fusion review.
    #[arg(long,value_parser=clap::value_parser!(i64).range(0..))]
    revision: Option<i64>,
    #[arg(long,requires="revision",value_parser=valid_id)]
    key: Option<String>,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Import a Shop Sync scan (one JSON document per line). Safe to repeat.
    Import(Input),
    /// List the latest saved designs, or the complete index with --json.
    List,
    /// Show one design, ordered operations, programs and current product matches.
    Show {
        #[arg(value_parser=digest)]
        id: String,
        #[arg(long,value_parser=clap::value_parser!(i64).range(1..))]
        version: Option<i64>,
    },
    /// List unresolved cutters and holders once across all current designs.
    Review {
        /// Include resolved models, including kit-only holders, and rejected matches.
        #[arg(long)]
        all: bool,
    },
    /// Confirm a product, not a physical bin or machine placement.
    Match {
        #[command(flatten)]
        component: Component,
        #[arg(value_parser=valid_id)]
        product: String,
    },
    /// Reject a match without substituting anything.
    Unmatch(Component),
    /// Restore automatic matching for one component.
    Reset(Component),
}

#[derive(Default, Serialize)]
struct Counts {
    documents: usize,
    setups: usize,
    operations: usize,
}

async fn import(api: &Api, input: &Path) -> Result<()> {
    let source: Box<dyn Read> = if input == Path::new("-") {
        Box::new(std::io::stdin())
    } else {
        Box::new(std::fs::File::open(input).context("open Fusion scan")?)
    };
    let mut input = BufReader::new(source);
    let mut line = Vec::new();
    let mut counts = Counts::default();
    let mut index = 0;
    loop {
        line.clear();
        if input
            .by_ref()
            .take((MAX_DOCUMENT + 2) as u64)
            .read_until(b'\n', &mut line)?
            == 0
        {
            break;
        }
        index += 1;
        if line.last() == Some(&b'\n') {
            line.pop();
        }
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        ensure!(
            line.len() <= MAX_DOCUMENT,
            "document exceeds 1 MiB at line {index}"
        );
        if line.is_empty() {
            continue;
        }
        let data: CamDocument = serde_json::from_slice(&line)
            .map_err(|e| anyhow::anyhow!("invalid scan at line {index}, column {}", e.column()))?;
        data.validate()
            .with_context(|| format!("invalid scan at line {index}"))?;
        let key = ha_shop::digest(serde_json::to_vec(&("fusion_document", &data))?);
        let saved: SavedDocument = send(
            api.request(Method::POST, DOCUMENTS)
                .header("Idempotency-Key", key)
                .json(&data),
        )
        .await
        .with_context(|| {
            format!(
                "line {index} failed after {} documents; retry the same scan",
                counts.documents
            )
        })?;
        counts.documents += 1;
        counts.setups += saved.summary.setups.len();
        counts.operations += saved
            .summary
            .setups
            .iter()
            .map(|s| s.operations)
            .sum::<usize>();
    }
    ensure!(counts.documents > 0, "no Fusion documents in scan");
    output(&counts)
}

async fn decide(api: &Api, part: Component, choice: Choice) -> Result<()> {
    let revision = if let Some(rev) = part.revision {
        rev
    } else {
        send::<Library>(api.get(DOCUMENTS))
            .await?
            .components
            .into_iter()
            .find(|c| c.id == part.id)
            .context("not a current Fusion component")?
            .revision
    };
    let req = api
        .request(
            Method::PUT,
            &format!("/fusion/components/{}/match", part.id),
        )
        .header("If-Match", format!("\"{revision}\""))
        .json(&choice);
    commit::<DecisionRecord>(req, part.key, Some(revision)).await
}

pub(crate) async fn run(api: &Api, command: Command, json: bool) -> Result<()> {
    match command {
        Command::Import(body) => import(api, &body.input).await,
        Command::Show { id, version } => {
            let mut request = api.get(&format!("{DOCUMENTS}/{id}"));
            if let Some(v) = version {
                request = request.query(&[("version", v)]);
            }
            output(&send::<DocumentView>(request).await?)
        }
        Command::List => {
            let library: Library = send(api.get(DOCUMENTS)).await?;
            if json {
                return output(&library);
            }
            let mut out = std::io::stdout().lock();
            for d in library.documents {
                let s = d.summary;
                writeln!(
                    out,
                    "{}\tv{}\t{} setups\t{}\t{}",
                    s.id,
                    s.version,
                    s.setups.len(),
                    s.project,
                    s.name
                )?;
            }
            Ok(())
        }
        Command::Review { all } => {
            let mut library: Library = send(api.get(DOCUMENTS)).await?;
            if !all {
                library.components.retain(ComponentMatch::needs_review);
            }
            if json {
                return output(&library.components);
            }
            let mut out = std::io::stdout().lock();
            for c in library.components {
                let p = c.component;
                writeln!(
                    out,
                    "{}\t{}\t{:?}\t{:?}\t{}\t{}\t{}\t{}",
                    c.id,
                    c.revision,
                    p.role,
                    c.state,
                    p.vendor.as_deref().unwrap_or("-"),
                    p.part_number.as_deref().unwrap_or("-"),
                    p.name.as_deref().unwrap_or("-"),
                    c.product.map_or_else(|| "-".into(), |p| p.id)
                )?;
            }
            Ok(())
        }
        Command::Match { component, product } => {
            let p: Product = send(api.get(&format!("/products/{product}"))).await?;
            decide(
                api,
                component,
                Choice::Link {
                    product: Identity::from(&p),
                },
            )
            .await
        }
        Command::Unmatch(component) => decide(api, component, Choice::Unmatch).await,
        Command::Reset(component) => decide(api, component, Choice::Reset).await,
    }
}
