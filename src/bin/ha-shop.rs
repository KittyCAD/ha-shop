use anyhow::{Context as _, Result, bail, ensure};
use clap::{Args, Parser, Subcommand, ValueEnum};
use ha_shop::{
    api::System,
    haas::{Feed, Fleet, MachineTools, TableKind},
    model::{
        self, Action, Changes, CreateItem, Details, Filter, Geometry, Item, Kind, Location, Mount,
        Product, RecordEvent, Snapshot, Summary,
    },
    ramp::{Apply, Preview},
};
use reqwest::{
    Client, Method, RequestBuilder, Url,
    header::{AUTHORIZATION, HeaderValue},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

#[path = "cli/catalog.rs"]
mod catalog;
#[path = "cli/fusion.rs"]
mod fusion;
#[path = "cli/intake.rs"]
mod intake;

#[derive(Parser)]
#[command(version, about = "Shop inventory, placement and condition")]
struct Cli {
    /// Native uses SHOP_URL/TOKEN. Home Assistant uses HOME_ASSISTANT_URL/TOKEN.
    #[arg(
        long,
        value_enum,
        env = "SHOP_TRANSPORT",
        default_value = "native",
        global = true
    )]
    transport: Transport,
    /// Override the selected service origin. No credentials, path or query.
    #[arg(long, global = true)]
    url: Option<String>,
    /// Print the complete JSON snapshot instead of a table for list and tools.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}
#[derive(Clone, Copy, ValueEnum)]
enum Transport {
    Native,
    HomeAssistant,
}

#[derive(Args)]
struct ItemId {
    #[arg(value_parser=valid_id)]
    id: String,
}

#[derive(Args)]
struct Target {
    #[command(flatten)]
    item: ItemId,
    /// Require this revision instead of reading the current one.
    #[arg(long,value_parser=clap::value_parser!(i64).range(1..))]
    revision: Option<i64>,
    /// A stable retry key. Reuse it only with the same explicit revision and body.
    #[arg(long,requires="revision",value_parser=valid_id)]
    key: Option<String>,
}
#[derive(Args)]
struct Change {
    #[command(flatten)]
    target: Target,
    #[arg(long)]
    note: Option<String>,
}
#[derive(Args)]
struct Input {
    /// JSON file, or - for standard input.
    #[arg(long, default_value = "-")]
    input: PathBuf,
}
#[derive(Args)]
struct Key {
    /// Reuse this key when retrying the same request.
    #[arg(long,value_parser=valid_id)]
    key: Option<String>,
}
#[derive(Args, Serialize)]
struct Page {
    #[arg(long,default_value_t=0,value_parser=clap::value_parser!(i64).range(0..))]
    after: i64,
    #[arg(long,default_value_t=100,value_parser=clap::value_parser!(u32).range(1..=200))]
    limit: u32,
}

#[derive(Subcommand)]
enum Command {
    /// Service version and access level.
    System,
    /// Totals for active stock.
    Summary,
    /// Find stock by name, category, ID, location, part, serial or machine.
    List {
        search: Option<String>,
        #[arg(long)]
        kind: Option<Kind>,
        #[arg(long)]
        manufacturer: Option<String>,
        #[arg(long)]
        available: bool,
        #[arg(long)]
        needs_count: bool,
        #[arg(long)]
        include_retired: bool,
    },
    /// Look up a stock record by its stable ID.
    Get(ItemId),
    /// Read a shared product definition.
    Product(ItemId),
    /// Product specifications, CAD, drawings and nominal fit checks.
    Catalog {
        #[command(subcommand)]
        action: catalog::Command,
    },
    /// Saved Fusion setups, toolpaths and cutter or holder matches.
    Fusion {
        #[command(subcommand)]
        action: fusion::Command,
    },
    /// List read-only enrollments and availability from Haas Stats.
    Machines,
    /// Inspect reported slots alongside their paired inventory.
    Tools(ItemId),
    /// Register a new product and its first bin or unit.
    Add {
        #[arg(long,value_parser=valid_id)]
        id: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        kind: Kind,
        #[arg(long)]
        manufacturer: Option<String>,
        #[arg(long)]
        part_number: Option<String>,
        #[arg(long)]
        location: Option<String>,
        #[arg(long)]
        serial: Option<String>,
        #[arg(long)]
        minimum: Option<u32>,
        #[arg(long, default_value_t = 1)]
        quantity: u32,
        #[command(flatten)]
        write: Key,
    },
    /// Create a stock record with a full CreateItem JSON document.
    Create {
        #[command(flatten)]
        body: Input,
        #[command(flatten)]
        write: Key,
    },
    /// Replace a shared product with a Product document, not a partial patch.
    Revise {
        #[command(flatten)]
        target: Target,
        #[command(flatten)]
        body: Input,
    },
    /// Mark one spare or one specific mounted piece broken.
    #[command(alias = "break")]
    Broke {
        #[command(flatten)]
        change: Change,
        #[arg(long,value_parser=valid_id)]
        machine: Option<String>,
        #[arg(long,requires="machine",value_parser=valid_id)]
        slot: Option<String>,
        /// An identical spare has already replaced this mounted piece.
        #[arg(long, requires = "machine")]
        replace: bool,
        /// Break the observed piece with no known tool number, not a spare.
        #[arg(long, requires = "machine", conflicts_with = "slot")]
        unslotted: bool,
    },
    /// Move one repaired piece back into usable stock.
    Repair(Change),
    /// Confirm usable, unmounted stock and clear any pending Ramp quantity.
    Count {
        #[command(flatten)]
        change: Change,
        quantity: u32,
    },
    /// Record a received delivery, outside of a pending receipt count.
    Receive {
        #[command(flatten)]
        change: Change,
        quantity: u32,
    },
    /// Move one spare to a machine. Omit --slot to add the position later.
    Install {
        #[command(flatten)]
        placement: Placement,
        /// Record a physical observation without changing spares. Slot optional.
        #[arg(long)]
        already_installed: bool,
    },
    /// Attach an existing unslotted piece to its confirmed position.
    AssignSlot {
        #[command(flatten)]
        placement: Placement,
    },
    /// Return a mounted piece to available stock.
    Remove {
        #[command(flatten)]
        placement: Placement,
        /// Return the piece with no known tool number.
        #[arg(long, conflicts_with = "slot")]
        unslotted: bool,
    },
    /// Flag an item for replenishment. Never places an order.
    Reorder(Change),
    /// Reverse the latest operator change by its event sequence.
    Undo {
        #[command(flatten)]
        change: Change,
        sequence: i64,
    },
    /// Submit any RecordEvent JSON document, including move, discard and retire.
    Event {
        #[command(flatten)]
        target: Target,
        #[command(flatten)]
        body: Input,
    },
    /// Read one page of the durable change feed after a snapshot cursor.
    Changes(Page),
    /// Read one page of an item's history.
    History {
        #[command(flatten)]
        item: ItemId,
        #[command(flatten)]
        page: Page,
    },
    /// Read the Ramp agent CLI locally or review and apply an inventory-only batch.
    Ramp {
        #[command(subcommand)]
        action: Ramp,
    },
}
#[derive(Args)]
struct Placement {
    #[command(flatten)]
    change: Change,
    #[arg(long,value_parser=valid_id)]
    machine: String,
    #[arg(long,value_parser=valid_id)]
    slot: Option<String>,
}
#[derive(Subcommand)]
enum Ramp {
    /// Read receipts with the local Ramp CLI in agent mode. No Shop writes.
    Scan(intake::Scan),
    /// Propose changes from a sanitized batch without modifying inventory.
    Preview(Input),
    /// Credit reviewed quantities once. Only unknown quantities need counting.
    Apply {
        #[command(flatten)]
        body: Input,
        #[arg(long)]
        review: String,
        #[command(flatten)]
        write: Key,
    },
}

fn valid_id(s: &str) -> Result<String, String> {
    model::identifier(s).map_err(|e| e.to_string())?;
    Ok(s.into())
}

fn read<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let mut data = Vec::new();
    let file: Box<dyn Read> = if path == Path::new("-") {
        Box::new(std::io::stdin())
    } else {
        Box::new(std::fs::File::open(path).context("open input")?)
    };
    file.take(1024 * 1024 + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() <= 1024 * 1024,
        "use a smaller batch (maximum 1 MiB)"
    );
    serde_json::from_slice(&data).map_err(|e| {
        anyhow::anyhow!(
            "invalid input at line {}, column {} (expected {})",
            e.line(),
            e.column(),
            std::any::type_name::<T>()
        )
    })
}
fn output(value: &impl Serialize) -> Result<()> {
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, value)?;
    writeln!(stdout)?;
    Ok(())
}
fn list_machines(fleet: &Fleet) -> Result<()> {
    let mut out = std::io::stdout().lock();
    match fleet.status {
        Feed::NotConnected => writeln!(out, "Haas Stats is not connected.")?,
        Feed::Unavailable => writeln!(
            out,
            "Haas Stats unavailable. Showing last known enrollments."
        )?,
        Feed::Current if fleet.machines.is_empty() => {
            writeln!(out, "No machines enrolled in Haas Stats.")?
        }
        Feed::Current => (),
    }
    for machine in &fleet.machines {
        let state = if fleet.status != Feed::Current {
            "unknown"
        } else if machine.available {
            "online"
        } else {
            "offline"
        };
        let count = machine
            .tools
            .as_ref()
            .map_or_else(|| "-".to_owned(), |t| t.len().to_string());
        writeln!(
            out,
            "{:<20} {:<8} {:>3} reported   {}  {}",
            machine.id,
            state,
            count,
            machine.name,
            machine.model.as_deref().unwrap_or("")
        )?;
    }
    Ok(())
}
fn list_tools(id: &str, tools: &MachineTools) -> Result<()> {
    let mut out = std::io::stdout().lock();
    let reported = tools.machine.as_ref().and_then(|m| m.tools.as_ref());
    let lathe = tools
        .machine
        .as_ref()
        .is_some_and(|m| m.table_kind == Some(TableKind::Lathe));
    let mut slots = std::collections::BTreeMap::<&str, Vec<String>>::new();
    for item in &tools.paired {
        if item.unslotted.contains(id) {
            writeln!(out, "Position pending: {} ({})", item.product.name, item.id)?;
        }
        for p in &item.mounts {
            if p.machine_id != id {
                continue;
            }
            let role = item.product.kind.role()?;
            // Table positions and Haas tool numbers are independent namespaces.
            if role == "fixture" {
                writeln!(
                    out,
                    "Workholding at {}: {} ({})",
                    p.slot, item.product.name, item.id
                )?;
                continue;
            }
            slots
                .entry(&p.slot)
                .or_default()
                .push(format!("{role}: {} ({})", item.product.name, item.id));
        }
    }
    match reported {
        None => writeln!(
            out,
            "Tool table unavailable. Only physical pairings are shown."
        )?,
        Some(rows) if rows.is_empty() => writeln!(out, "All tool numbers reported unassigned.")?,
        Some(rows) => {
            for t in rows {
                let state = if t.active {
                    "active".to_owned()
                } else {
                    format!(
                        "{} {}",
                        if lathe { "station" } else { "pocket" },
                        t.pocket.unwrap_or_default()
                    )
                };
                let pairs = slots.remove(t.slot.as_str()).unwrap_or_default();
                writeln!(
                    out,
                    "{:<7} {:<13} {:<12} {}{}",
                    t.slot,
                    state,
                    t.tool_type.as_deref().unwrap_or("-"),
                    if pairs.is_empty() {
                        "unpaired".to_owned()
                    } else {
                        pairs.join(" + ")
                    },
                    if tools.needs_review.contains(&t.slot) {
                        " [review]"
                    } else {
                        ""
                    }
                )?;
            }
        }
    }
    for (slot, pairs) in slots {
        writeln!(
            out,
            "{slot:<7} {:<26} {}",
            if tools.needs_review.contains(slot) {
                "[review]"
            } else {
                "paired only"
            },
            pairs.join(" + ")
        )?;
    }
    Ok(())
}

fn list(rows: &[Item]) -> Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(
        out,
        "{:<24} {:>5} {:>5} {:>6} {:>7}  {:<15} NAME",
        "ID", "FREE", "IN USE", "BROKEN", "REVIEW", "LOCATION"
    )?;
    for item in rows {
        let s = &item.stock;
        let pending = if s.needs_count {
            if s.pending > 0 {
                s.pending.to_string()
            } else {
                "?".into()
            }
        } else {
            "-".into()
        };
        writeln!(
            out,
            "{:<24} {:>5} {:>6} {:>6} {:>7}  {:<15} {}{}{}",
            item.id,
            s.available,
            item.mounted(),
            s.broken,
            pending,
            s.details.location.as_deref().unwrap_or("-"),
            item.product.name,
            if s.retired { " [retired]" } else { "" },
            if s.reorder_requested {
                " [reorder]"
            } else {
                ""
            }
        )?;
    }
    Ok(())
}

struct Api {
    base: String,
    client: Client,
    authorization: HeaderValue,
}
impl Api {
    fn new(cli: &Cli) -> Result<Self> {
        let (url_var, token_var, prefix) = match cli.transport {
            Transport::Native => ("SHOP_URL", "SHOP_TOKEN", ""),
            Transport::HomeAssistant => {
                ("HOME_ASSISTANT_URL", "HOME_ASSISTANT_TOKEN", "/api/ha_shop")
            }
        };
        let raw = cli
            .url
            .clone()
            .or_else(|| std::env::var(url_var).ok())
            .or_else(|| {
                matches!(cli.transport, Transport::Native).then(|| "http://127.0.0.1:8080".into())
            })
            .with_context(|| format!("set {url_var}"))?;
        let url = Url::parse(&raw).context("invalid service origin")?;
        let local = url.host_str().is_some_and(|h| {
            matches!(h, "localhost" | "[::1]")
                || h.parse::<std::net::Ipv4Addr>()
                    .is_ok_and(|a| a.is_loopback())
        });
        ensure!(
            url.has_host()
                && (url.scheme() == "https" || (url.scheme() == "http" && local))
                && url.path() == "/"
                && url.query().is_none()
                && url.fragment().is_none()
                && url.password().is_none()
                && url.username().is_empty(),
            "use an HTTPS origin without a path or credentials (HTTP is allowed on loopback)"
        );
        let token = if let Some(file) = std::env::var_os(format!("{token_var}_FILE")) {
            std::fs::read_to_string(file).context("read credential file")?
        } else {
            std::env::var(token_var)
                .with_context(|| format!("set {token_var} or {token_var}_FILE"))?
        };
        ensure!(!token.trim().is_empty(), "empty credential");
        let mut authorization = HeaderValue::from_str(&format!("Bearer {}", token.trim()))
            .context("invalid credential")?;
        authorization.set_sensitive(true);
        Ok(Self {
            base: format!("{}{prefix}/v1", url.origin().ascii_serialization()),
            authorization,
            client: Client::builder()
                .timeout(Duration::from_secs(30))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
        })
    }
    fn request(&self, method: Method, route: &str) -> RequestBuilder {
        self.client
            .request(method, format!("{}{route}", self.base))
            .header(AUTHORIZATION, self.authorization.clone())
    }
    fn get(&self, route: &str) -> RequestBuilder {
        self.request(Method::GET, route)
    }
    async fn change(&self, change: Change, action: Action) -> Result<()> {
        self.modify(
            change.target,
            "events",
            &RecordEvent {
                change: action,
                note: change.note,
                expected_tool: None,
            },
        )
        .await
    }
    async fn modify(&self, target: Target, endpoint: &str, body: &impl Serialize) -> Result<()> {
        let path = format!("/inventory/{}", target.item.id);
        let revision = match target.revision {
            Some(number) => number,
            None => send::<Item>(self.get(&path)).await?.revision,
        };
        let method = if endpoint == "events" {
            Method::POST
        } else {
            Method::PUT
        };
        let request = self
            .request(method, &format!("{path}/{endpoint}"))
            .header("If-Match", format!("\"{revision}\""));
        commit::<Item>(request.json(body), target.key, Some(revision)).await
    }
    async fn create(&self, body: CreateItem, key: Key) -> Result<()> {
        commit::<Item>(
            self.request(Method::POST, "/inventory").json(&body),
            key.key,
            None,
        )
        .await
    }
}

async fn commit<T: DeserializeOwned + Serialize>(
    request: RequestBuilder,
    key: Option<String>,
    revision: Option<i64>,
) -> Result<()> {
    let key = key.unwrap_or_else(|| Uuid::now_v7().to_string());
    let result = send::<T>(request.header("Idempotency-Key", &key)).await;
    if result.is_err() {
        let version = revision
            .map(|v| format!(" --revision {v}"))
            .unwrap_or_default();
        eprintln!("For an identical retry: --key {key}{version}");
    }
    output(&result?)
}
async fn send<T: DeserializeOwned>(request: RequestBuilder) -> Result<T> {
    let mut response = request
        .send()
        .await
        .map_err(|e| e.without_url())
        .context("contact Shop")?;
    let status = response.status();
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.without_url())? {
        ensure!(
            data.len() + chunk.len() <= 32 * 1024 * 1024,
            "response exceeds 32 MiB"
        );
        data.extend(chunk);
    }
    if !status.is_success() {
        #[derive(Deserialize)]
        struct ApiError {
            error_code: String,
        }
        let code = serde_json::from_slice::<ApiError>(&data)
            .ok()
            .map(|err| err.error_code)
            .filter(|s| {
                matches!(
                    s.as_str(),
                    "invalid_input"
                        | "asset_limit"
                        | "conflict"
                        | "not_found"
                        | "revision_conflict"
                        | "revision_required"
                )
            });
        bail!(
            "Shop API {status}: {}",
            code.as_deref().unwrap_or("request failed")
        );
    }
    serde_json::from_slice(&data).map_err(|_| anyhow::anyhow!("unexpected Shop response"))
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Command::Catalog {
        action: catalog::Command::Inspect { file },
    } = &cli.command
    {
        return catalog::inspect(file).await;
    }
    if let Command::Ramp {
        action: Ramp::Scan(options),
    } = &cli.command
        && !options.new_only
    {
        return intake::scan(options, None).await;
    }
    let api = Api::new(&cli)?;
    match cli.command {
        Command::Catalog { action } => catalog::run(&api, action, cli.json).await,
        Command::Fusion { action } => fusion::run(&api, action, cli.json).await,
        Command::System => output(&send::<System>(api.get("/system")).await?),
        Command::Summary => output(&send::<Summary>(api.get("/summary")).await?),
        Command::List {
            search,
            kind,
            manufacturer,
            available,
            needs_count,
            include_retired,
        } => {
            let snapshot = send::<Snapshot>(api.get("/inventory").query(&Filter {
                search,
                kind,
                manufacturer,
                available: available.then_some(true),
                needs_count: needs_count.then_some(true),
                include_retired,
            }))
            .await?;
            if cli.json {
                output(&snapshot)
            } else {
                list(&snapshot.items)
            }
        }
        Command::Get(item) => {
            output(&send::<Item>(api.get(&format!("/inventory/{}", item.id))).await?)
        }
        Command::Product(item) => {
            output(&send::<Product>(api.get(&format!("/products/{}", item.id))).await?)
        }
        Command::Machines => {
            let fleet = send::<Fleet>(api.get("/machines")).await?;
            if cli.json {
                output(&fleet)
            } else {
                list_machines(&fleet)
            }
        }
        Command::Tools(item) => {
            let tools =
                send::<MachineTools>(api.get(&format!("/machines/{}/tools", item.id))).await?;
            if cli.json {
                output(&tools)
            } else {
                list_tools(&item.id, &tools)
            }
        }
        Command::Add {
            id,
            name,
            kind,
            manufacturer,
            part_number,
            location,
            serial,
            minimum,
            quantity,
            write,
        } => {
            let product = Product {
                id: id.clone(),
                name,
                kind,
                manufacturer,
                part_number,
                description: None,
                geometry: Geometry::default(),
                step_url: None,
                image_url: None,
                manual_url: None,
                reorder_url: None,
            };
            api.create(
                CreateItem {
                    id,
                    product,
                    details: Details {
                        location,
                        serial,
                        minimum,
                    },
                    quantity,
                },
                write,
            )
            .await
        }
        Command::Create { body, write } => api.create(read(&body.input)?, write).await,
        Command::Revise { target, body } => {
            api.modify(target, "product", &read::<Product>(&body.input)?)
                .await
        }
        Command::Broke {
            change,
            machine,
            slot,
            unslotted,
            replace,
        } => {
            ensure!(
                machine.is_none() || slot.is_some() || unslotted,
                "specify --slot or --unslotted with --machine"
            );
            let mount = machine.map(|machine_id| Location { machine_id, slot });
            let action = if replace {
                Action::ReplaceBroken {
                    mount: mount.context("replacement requires a machine")?,
                }
            } else {
                Action::Break { mount }
            };
            api.change(change, action).await
        }
        Command::Count { change, quantity } => api.change(change, Action::Count { quantity }).await,
        Command::Receive { change, quantity } => {
            api.change(change, Action::Receive { quantity }).await
        }
        Command::Reorder(change) => api.change(change, Action::Reorder).await,
        Command::Repair(change) => api.change(change, Action::Repair).await,
        Command::Undo { change, sequence } => api.change(change, Action::Undo { sequence }).await,
        Command::Install {
            placement: p,
            already_installed,
        } => {
            let mount = Location {
                machine_id: p.machine,
                slot: p.slot,
            };
            let action = if already_installed {
                Action::AlreadyInstalled { mount }
            } else {
                Action::Install { mount }
            };
            api.change(p.change, action).await
        }
        Command::AssignSlot { placement: p } => {
            api.change(
                p.change,
                Action::AssignSlot {
                    mount: Mount {
                        machine_id: p.machine,
                        slot: p.slot.context("specify --slot")?,
                    },
                },
            )
            .await
        }
        Command::Remove {
            placement: p,
            unslotted,
        } => {
            ensure!(
                p.slot.is_some() || unslotted,
                "specify --slot or --unslotted"
            );
            api.change(
                p.change,
                Action::Remove {
                    mount: Location {
                        machine_id: p.machine,
                        slot: p.slot,
                    },
                },
            )
            .await
        }
        Command::Event { target, body } => {
            api.modify(target, "events", &read::<RecordEvent>(&body.input)?)
                .await
        }
        Command::History { item, page } => output(
            &send::<Changes>(
                api.get(&format!("/inventory/{}/events", item.id))
                    .query(&page),
            )
            .await?,
        ),
        Command::Changes(page) => output(&send::<Changes>(api.get("/changes").query(&page)).await?),
        Command::Ramp { action } => match action {
            Ramp::Scan(scan) => intake::scan(&scan, Some(&api)).await,
            Ramp::Preview(input) => output(
                &send::<Preview>(api.request(Method::POST, "/imports/preview").json(&read::<
                    ha_shop::ramp::RampBatch,
                >(
                    &input.input,
                )?))
                .await?,
            ),
            Ramp::Apply {
                body,
                review,
                write,
            } => {
                commit::<Preview>(
                    api.request(Method::POST, "/imports").json(&Apply {
                        batch: read(&body.input)?,
                        review,
                    }),
                    write.key,
                    None,
                )
                .await
            }
        },
    }
}
