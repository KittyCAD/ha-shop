use anyhow::{Context as _, Result};
use clap::Parser;
use ha_app_kit_runtime::{ProxyPolicy, Supervisor};
use ha_shop::{
    api::{self, Access},
    store::Store,
};
use std::{
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    path::PathBuf,
    time::Duration,
};

#[derive(Parser)]
#[command(name = "shop-server", version, about = "Local Shop inventory service")]
struct Options {
    #[arg(long, env = "SHOP_BIND", default_value = "127.0.0.1:8080")]
    bind: SocketAddr,
    #[arg(long, env = "SHOP_DATABASE", default_value = "shop.sqlite3")]
    database: PathBuf,
    /// Maximum on-disk bytes for files beside the database; includes staged uploads.
    #[arg(long,env="SHOP_ASSET_BUDGET",default_value_t=ha_shop::assets::DEFAULT_BUDGET)]
    asset_budget: u64,
    /// Operator credential file. Do not put credentials on the command line.
    #[arg(long, env = "SHOP_TOKEN_FILE")]
    token_file: Option<PathBuf>,
    #[arg(long, env = "SHOP_READ_TOKEN_FILE")]
    read_token_file: Option<PathBuf>,
    /// Separate HA bridge credential. Bridge writes require a verified HA actor.
    #[arg(long, env = "SHOP_BRIDGE_TOKEN_FILE")]
    bridge_token_file: Option<PathBuf>,
    /// Read the Haas Stats collector directly instead of through the HA integration.
    #[arg(long, env = "SHOP_HAAS_URL")]
    haas_url: Option<String>,
    #[arg(long, env = "SHOP_HAAS_TOKEN_FILE", requires = "haas_url")]
    haas_token_file: Option<PathBuf>,
    /// Check the database through the running server's local health endpoint.
    #[arg(long)]
    health_check: bool,
    /// Generate the OpenAPI schema offline without opening the database.
    #[arg(long)]
    openapi: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let options = Options::parse();
    if let Some(path) = options.openapi {
        std::fs::write(
            path,
            format!("{}\n", serde_json::to_string_pretty(&api::openapi()?)?),
        )?;
        return Ok(());
    }
    if options.health_check {
        let mut address = options.bind;
        if address.ip().is_unspecified() {
            address.set_ip(if address.is_ipv4() {
                Ipv4Addr::LOCALHOST.into()
            } else {
                Ipv6Addr::LOCALHOST.into()
            });
        }
        let url = format!("http://{address}/health");
        let response = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()?
            .get(url)
            .send()
            .await?;
        anyhow::ensure!(
            response.status() == reqwest::StatusCode::OK
                && response.json::<String>().await? == "ok",
            "unhealthy server"
        );
        return Ok(());
    }
    let supervisor = Supervisor::from_environment("ha_shop", ProxyPolicy::Direct)?;
    let mut store = Store::open_with_budget(&options.database, options.asset_budget)
        .await
        .context("open shop database")?;
    let collector = if let Some(origin) = options.haas_url {
        let token = options
            .haas_token_file
            .map(std::fs::read_to_string)
            .transpose()
            .context("read Haas Stats credential")?
            .map(|s| s.trim().to_owned());
        Some(store.directory_mut().connect(&origin, token)?)
    } else {
        None
    };
    let mut ctx = api::Context::new(store.clone());
    if let Some(path) = options.bridge_token_file {
        let token = std::fs::read_to_string(path).context("read bridge credential file")?;
        ctx = ctx.with_token(token.trim(), Access::Bridge)?;
    }
    for (path, variable, access) in [
        (options.token_file, "SHOP_TOKEN", Access::Operator),
        (options.read_token_file, "SHOP_READ_TOKEN", Access::Reader),
    ] {
        let secret = match path {
            Some(f) => Some(std::fs::read_to_string(f).context("read credential file")?),
            None => std::env::var(variable).ok(),
        };
        if let Some(token) = secret {
            ctx = ctx.with_token(token.trim(), access)?;
        }
    }
    let mut pairing = None;
    if let Some(supervisor) = supervisor {
        let path = options.database.with_extension("integration-token");
        let token = match std::fs::read_to_string(&path) {
            Ok(token) => token,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let mut bytes = [0_u8; 32];
                getrandom::fill(&mut bytes)
                    .map_err(|_| anyhow::anyhow!("generate app pairing credential"))?;
                let token = ha_shop::digest(bytes);
                use std::io::Write;
                let mut create = std::fs::OpenOptions::new();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    create.mode(0o600);
                }
                let mut file = create.write(true).create_new(true).open(path)?;
                file.write_all(token.as_bytes())?;
                file.sync_all()?;
                token
            }
            Err(error) => return Err(error).context("read integration credential"),
        };
        ctx = ctx.with_token(&token, Access::Bridge)?;
        pairing = Some((supervisor, token));
    }
    let server = api::start(options.bind, ctx)?;
    let discovery = pairing.map(|(supervisor, token)| {
        tokio::spawn(async move {
            loop {
                if supervisor.announce(&token).await.is_err() {
                    eprintln!("Home Assistant discovery unavailable; retrying");
                }
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
        })
    });
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! {result=tokio::signal::ctrl_c()=>result?,_=term.recv()=>{}}
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    if let Some(task) = collector {
        task.abort();
    }
    if let Some(task) = discovery {
        task.abort();
    }
    server
        .close()
        .await
        .map_err(|_| anyhow::anyhow!("close listener"))?;
    store.close().await;
    Ok(())
}
