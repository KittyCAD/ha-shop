//! Read-only projection of Haas Stats. Controller IDs, not inventory IDs,
//! identify machines. A report describes tool *numbers*, never physical assets.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context as _, Result, ensure};
use reqwest::{Client, Url};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

use crate::{
    error::Error,
    model::{ExpectedTool, Item, Mount, Placement, identifier, text},
};

const MAX_AGE: Duration = Duration::from_secs(75);
const MAX_BODY: usize = 8 * 1024 * 1024;

// Haas Stats emits UTC with millisecond precision. The HA adapter uses the
// equivalent +00:00 suffix. Reject unspecified local times or malformed dates.
fn observation_time(raw: &str) -> Option<SystemTime> {
    let utc = raw
        .strip_suffix('Z')
        .or_else(|| raw.strip_suffix("+00:00"))?;
    fn digits(value: &str) -> Option<u64> {
        if !value.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        value.parse().ok()
    }
    fn fields(value: &str, separator: char, first: usize) -> Option<(u64, u64, u64)> {
        let (a, rest) = value.split_once(separator)?;
        let (b, c) = rest.split_once(separator)?;
        if a.len() != first || b.len() != 2 || c.len() != 2 {
            return None;
        }
        Some((digits(a)?, digits(b)?, digits(c)?))
    }
    let (date, clock) = utc.split_once('T')?;
    let (whole, fraction) = clock.split_once('.').unwrap_or((clock, "0"));
    if !(1..=9).contains(&fraction.len()) {
        return None;
    }
    let (year, month, day) = fields(date, '-', 4)?;
    let month = month as usize;
    let (hour, minute, second) = fields(whole, ':', 2)?;
    if year < 1970 || !(1..=12).contains(&month) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let leaps = |y: u64| y / 4 - y / 100 + y / 400;
    let february = 28 + leaps(year) - leaps(year - 1);
    let lengths = [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if day == 0 || day > lengths[month - 1] {
        return None;
    }
    let days = (year - 1970) * 365 + leaps(year - 1) - leaps(1969)
        + lengths[..month - 1].iter().sum::<u64>()
        + day
        - 1;
    let nanos = digits(fraction)? * 10_u64.pow(9 - fraction.len() as u32);
    let seconds = ((days * 24 + hour) * 60 + minute) * 60 + second;
    SystemTime::UNIX_EPOCH.checked_add(Duration::new(seconds, nanos as u32))
}

// Only deserialize the fields we use. Do not relay machine serial numbers,
// addresses, event history, offsets, alarms, etc. through the Shop API.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct Telemetry {
    #[serde(default)]
    unavailable: bool,
    machines: Vec<Enrollment>,
}
#[derive(Debug, Deserialize, JsonSchema)]
struct Enrollment {
    id: String,
    name: String,
    model: Option<String>,
    available: bool,
    #[schemars(with = "Option<String>")]
    last_seen: Option<LastSeen>,
    tools: Option<Table>,
}
// A bad timestamp invalidates one observation, not the other enrollments.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum LastSeen {
    Timestamp(String),
    Invalid(serde::de::IgnoredAny),
}
#[derive(Debug, Deserialize, JsonSchema)]
struct Table {
    table_kind: TableKind,
    station_count: Option<u32>,
    raw_slot_count: u32,
    unassigned_tool_count: u32,
    tools: Vec<Entry>,
}
#[derive(Debug, Deserialize, JsonSchema)]
struct Entry {
    tool_id: String,
    pocket: Option<i32>,
    state: State,
    tool_type: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TableKind {
    Mill,
    Lathe,
    #[serde(other)]
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum State {
    Active,
    InPocket,
    #[serde(other)]
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Feed {
    NotConnected,
    Current,
    Unavailable,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Fleet {
    pub status: Feed,
    pub machines: Vec<Machine>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Machine {
    pub id: String,
    pub name: String,
    pub model: Option<String>,
    pub available: bool,
    pub table_kind: Option<TableKind>,
    pub station_count: Option<u32>,
    /// Null means no credible current table. An empty array means all unassigned.
    pub tools: Option<Vec<Tool>>,
    pub table_complete: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Tool {
    /// Stable within a machine even when a tool moves to or from the spindle.
    pub slot: String,
    pub tool_id: String,
    pub active: bool,
    pub pocket: Option<i32>,
    pub tool_type: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MachineTools {
    pub status: Feed,
    /// Missing when Haas no longer lists a machine that still has pairings.
    pub machine: Option<Machine>,
    pub paired: Vec<Item>,
    /// A number disappeared from a complete table or its reported type changed.
    pub needs_review: BTreeSet<String>,
}

pub fn number(raw: &str) -> Option<u32> {
    let digits = raw.strip_prefix(['T', 't']).unwrap_or(raw);
    if !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u32>().ok().filter(|n| *n > 0)
}

impl From<Enrollment> for Machine {
    fn from(e: Enrollment) -> Self {
        let mut m = Machine {
            id: e.id,
            name: e.name,
            model: e.model,
            available: e.available,
            table_kind: e.tools.as_ref().map(|t| t.table_kind),
            station_count: e
                .tools
                .as_ref()
                .and_then(|t| t.station_count)
                .filter(|n| *n > 0),
            tools: None,
            table_complete: false,
        };
        let Some(table) = e.tools.filter(|_| m.available) else {
            return m;
        };
        if table.raw_slot_count == 0 || table.table_kind == TableKind::Unknown {
            return m;
        }
        let mut rows = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut mill_pockets = BTreeMap::new();
        let mut ambiguous = false;
        for entry in table.tools {
            let number = number(&entry.tool_id);
            // An invalid second location still makes the first T number ambiguous.
            let unique_number = number.is_some_and(|n| seen.insert(n));
            if !unique_number {
                ambiguous = true;
                if let Some(n) = number {
                    rows.remove(&n);
                }
            }
            let (active, pocket) = match (entry.state, entry.pocket) {
                (State::Active, Some(0)) => (true, None),
                (State::InPocket, Some(p)) if p > 0 => (false, Some(p)),
                _ => {
                    ambiguous = true;
                    continue;
                }
            };
            // Neither the first nor the last conflicting report can be trusted.
            // On a mill the spindle (pocket zero) is also a unique position.
            let previous = if table.table_kind == TableKind::Mill {
                mill_pockets.insert(pocket.unwrap_or_default(), number)
            } else {
                None
            };
            if let Some(other) = previous {
                ambiguous = true;
                if let Some(n) = other {
                    rows.remove(&n);
                }
                continue;
            }
            let Some(n) = number.filter(|_| unique_number) else {
                continue;
            };
            rows.insert(
                n,
                Tool {
                    slot: format!("T{n}"),
                    tool_id: entry.tool_id,
                    active,
                    pocket,
                    tool_type: entry.tool_type.filter(|t| t != "0" && text(t, 128).is_ok()),
                },
            );
        }
        // A lathe with all zero entries or a missing array is not empty.
        m.table_complete = !ambiguous
            && (rows.len() as u64 + u64::from(table.unassigned_tool_count))
                == u64::from(table.raw_slot_count);
        if !rows.is_empty() || m.table_complete {
            m.tools = Some(rows.into_values().collect());
        }
        m
    }
}

impl Machine {
    fn reported(&self, slot: &str) -> Option<&Tool> {
        self.tools.as_ref()?.iter().find(|t| t.slot == slot)
    }
    fn changed(&self, p: &Placement, role: &str) -> bool {
        match self.reported(&p.slot) {
            Some(t) => role == "cutter" && t.tool_type.is_some() && t.tool_type != p.paired_type,
            None => self.table_complete,
        }
    }
}

impl Fleet {
    pub fn enrolled(&self, id: &str) -> Result<&Machine, Error> {
        if self.status != Feed::Current {
            return Err(Error::Conflict("Haas Stats enrollment is unavailable"));
        }
        self.machines
            .iter()
            .find(|m| m.id == id)
            .ok_or(Error::Conflict("select a machine enrolled in Haas Stats"))
    }

    pub fn placement_type(
        &self,
        position: &Mount,
        role: &str,
        expected: Option<&ExpectedTool>,
    ) -> Result<Option<String>, Error> {
        let m = self.enrolled(&position.machine_id)?;
        if role == "fixture" {
            return if expected.is_some() {
                Err(Error::Invalid("a fixture has no reported tool"))
            } else {
                Ok(None)
            };
        }
        if number(&position.slot).is_none() {
            return Err(Error::Invalid("select a positive tool number, e.g. T7"));
        }
        let reported = m.reported(&position.slot);
        if let Some(expected) = expected
            && reported.is_none_or(|tool| tool.tool_type != expected.tool_type)
        {
            return Err(Error::Conflict(
                "the reported tool changed; refresh the machine",
            ));
        }
        if reported.is_none() && m.tools.is_some() {
            return Err(Error::Conflict(
                "tool number not reported by Haas Stats; refresh the machine",
            ));
        }
        // A physical observation with no table never fabricates a live report.
        // The reported cutter type is not a property of the holder.
        Ok(reported
            .filter(|_| role == "cutter")
            .and_then(|tool| tool.tool_type.clone()))
    }

    pub fn with_pairings(self, id: &str, paired: Vec<Item>) -> Result<MachineTools, Error> {
        let machine = self.machines.into_iter().find(|m| m.id == id);
        if machine.is_none() && paired.is_empty() {
            return Err(Error::NotFound);
        }
        let mut needs_review = BTreeSet::new();
        if let Some(m) = &machine {
            for item in &paired {
                let role = item.product.kind.role()?;
                if role == "fixture" {
                    continue;
                }
                for p in &item.mounts {
                    if p.machine_id == id && m.changed(p, role) {
                        needs_review.insert(p.slot.clone());
                    }
                }
            }
        }
        Ok(MachineTools {
            status: self.status,
            machine,
            paired,
            needs_review,
        })
    }
}

/// One authoritative source per server. Never persist the machine directory.
#[derive(Clone, Default)]
pub struct Directory {
    cache: Arc<RwLock<Cache>>,
    direct: bool,
}

#[derive(Default)]
struct Cache {
    updated: Option<Instant>,
    failed: bool,
    machines: Vec<CachedMachine>,
}

struct CachedMachine {
    machine: Machine,
    observed: Option<Instant>,
}

impl CachedMachine {
    fn new(entry: Enrollment, now: SystemTime, updated: Instant) -> Self {
        // Polling the same sample can't renew its lease. Convert the sample's
        // age to monotonic time once and keep aging it between directory reads.
        let observed = match &entry.last_seen {
            Some(LastSeen::Timestamp(raw)) => observation_time(raw)
                .and_then(|seen| now.duration_since(seen).ok())
                .filter(|age| *age <= MAX_AGE)
                .and_then(|age| updated.checked_sub(age)),
            _ => None,
        };
        Self {
            machine: entry.into(),
            observed,
        }
    }

    fn snapshot(&self, status: Feed) -> Machine {
        let mut machine = self.machine.clone();
        if status != Feed::Current || self.observed.is_none_or(|seen| seen.elapsed() > MAX_AGE) {
            machine.available = false;
            machine.tools = None;
            machine.table_complete = false;
        }
        machine
    }
}

impl Directory {
    pub async fn snapshot(&self) -> Fleet {
        let cache = self.cache.read().await;
        let status = match cache.updated {
            Some(updated) if !cache.failed && updated.elapsed() <= MAX_AGE => Feed::Current,
            None if !self.direct && !cache.failed => Feed::NotConnected,
            _ => Feed::Unavailable,
        };
        let machines = cache.machines.iter().map(|m| m.snapshot(status)).collect();
        Fleet { status, machines }
    }
    pub async fn from_bridge(&self, data: Telemetry) -> Result<(), Error> {
        if self.direct {
            return Err(Error::Conflict("Haas Stats collector already configured"));
        }
        if data.unavailable {
            self.cache.write().await.failed = true;
            return Ok(());
        }
        self.replace(data).await
    }
    async fn replace(&self, data: Telemetry) -> Result<(), Error> {
        let mut ids = BTreeSet::new();
        for m in &data.machines {
            identifier(&m.id)?;
            text(&m.name, 256)?;
            if let Some(model) = &m.model {
                text(model, 256)?;
            }
            if !ids.insert(&m.id) {
                return Err(Error::Invalid("duplicate Haas machine ID"));
            }
        }
        let updated = Instant::now();
        let now = SystemTime::now();
        let machines = data
            .machines
            .into_iter()
            .map(|entry| CachedMachine::new(entry, now, updated))
            .collect();
        *self.cache.write().await = Cache {
            updated: Some(updated),
            failed: false,
            machines,
        };
        Ok(())
    }

    pub fn connect(
        &mut self,
        origin: &str,
        token: Option<String>,
    ) -> Result<tokio::task::JoinHandle<()>> {
        let source = Source::new(origin, token)?;
        self.direct = true;
        let cache = self.clone();
        Ok(tokio::spawn(async move {
            loop {
                let ok = match source.read().await {
                    Ok(report) => cache.replace(report).await.is_ok(),
                    Err(_) => false,
                };
                if !ok {
                    cache.cache.write().await.failed = true;
                }
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        }))
    }
}

struct Source {
    url: Url,
    client: Client,
    token: Option<String>,
}
impl Source {
    fn new(origin: &str, token: Option<String>) -> Result<Self> {
        let mut url = Url::parse(origin).context("invalid Haas Stats origin")?;
        let local = url.host_str().is_some_and(|s| {
            s.trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
        });
        ensure!(
            url.host().is_some()
                && (url.scheme() == "https" || (url.scheme() == "http" && local))
                && url.path() == "/"
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "use a bare HTTPS or loopback Haas Stats origin"
        );
        if let Some(s) = &token {
            ensure!(
                !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic()),
                "invalid Haas Stats token file"
            );
        }
        url.set_path("/v1/telemetry");
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(4))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self { url, client, token })
    }
    async fn read(&self) -> Result<Telemetry> {
        let mut request = self.client.get(self.url.clone());
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        let mut response = request.send().await?;
        ensure!(
            response.status() == reqwest::StatusCode::OK,
            "Haas Stats unavailable"
        );
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                bytes.len() + chunk.len() <= MAX_BODY,
                "Haas Stats response too large"
            );
            bytes.extend_from_slice(&chunk);
        }
        Ok(serde_json::from_slice(&bytes)?)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn observation_time_is_strictly_utc() {
        for (timestamp, epoch_millis) in [
            ("1970-01-01T00:00:00Z", 0),
            ("2000-02-29T12:34:56.789Z", 951827696789),
            ("2024-01-01T00:00:00.123000+00:00", 1704067200123),
        ] {
            assert_eq!(
                observation_time(timestamp),
                Some(SystemTime::UNIX_EPOCH + Duration::from_millis(epoch_millis))
            );
        }
        for invalid in [
            "2099-02-29T01:00:00Z",
            "2100-02-29T01:00:00Z",
            "2024-01-01T00:00:00",
            "2024-04-31T00:01:00Z",
            "2024-01-01T24:00:00Z",
            "2024-00-01T00:00:00Z",
            "2024-01-01T00:00:00.Z",
            "2024-01-01T00:00:00.0000000001Z",
            "2024-01-01T00:00:00.+01Z",
            "2024-01-01T00:00:00.009-02:00",
        ] {
            assert_eq!(observation_time(invalid), None);
        }
    }

    fn sample(tools: Value, raw: u32, unassigned: u32, available: bool) -> Telemetry {
        serde_json::from_value(json!({"machines":[{
            "id":"lathe","name":"Sample lathe","serial_number":"private-serial",
            "available":available,"last_seen":crate::support::last_seen(),
            "tools":{"table_kind":"lathe","station_count":12,"raw_slot_count":raw,
                     "unassigned_tool_count":unassigned,"tools":tools}
        }]}))
        .unwrap()
    }
    #[tokio::test]
    async fn fetching_an_old_controller_observation_never_refreshes_its_table() {
        let dir = Directory::default();
        for seen in [
            json!("2001-01-01T00:00:00.000Z"),
            json!("not a timestamp"),
            json!(null),
            json!(17),
            json!("2099-01-01T00:00:00Z"),
        ] {
            let sample: Telemetry = serde_json::from_value(json!({"machines":[{
                "id":"mill","name":"Demo","available":true,"last_seen":seen,
                "tools":{"table_kind":"mill","raw_slot_count":1,"unassigned_tool_count":0,
                         "tools":[{"tool_id":"4","state":"active","pocket":0,"tool_type":"Drill"}]}
            }]}))
            .unwrap();
            dir.from_bridge(sample).await.unwrap();
            let fleet = dir.snapshot().await;
            let machine = fleet.enrolled("mill").unwrap();
            assert!(!machine.available && !machine.table_complete && machine.tools.is_none());
            let slot = Mount {
                machine_id: "mill".into(),
                slot: "T4".into(),
            };
            let expected = ExpectedTool {
                tool_type: Some("Drill".into()),
            };
            assert!(
                fleet
                    .placement_type(&slot, "cutter", Some(&expected))
                    .is_err()
            );
            assert_eq!(fleet.placement_type(&slot, "cutter", None).unwrap(), None);
        }
    }

    #[tokio::test]
    async fn machines_age_independently_between_directory_refreshes() {
        let dir = Directory::default();
        let rows = json!([{"tool_id":"8","state":"in_pocket","pocket":3}]);
        let mut fleet = sample(rows.clone(), 1, 0, true);
        let mut neighbor = sample(rows, 1, 0, true).machines.remove(0);
        neighbor.id = "neighbor".into();
        fleet.machines.push(neighbor);
        dir.from_bridge(fleet).await.unwrap();
        assert!(dir.snapshot().await.machines.iter().all(|m| m.available));
        dir.cache.write().await.machines[0].observed =
            Some(Instant::now() - MAX_AGE - Duration::from_secs(1));
        let fleet = dir.snapshot().await;
        let old = fleet.enrolled("lathe").unwrap();
        assert!(!old.available && old.tools.is_none() && !old.table_complete);
        let live = fleet.enrolled("neighbor").unwrap();
        assert!(live.available && live.table_complete);
        assert_eq!(live.tools.as_ref().unwrap()[0].slot, "T8");
    }

    #[tokio::test]
    async fn unknown_is_not_empty_and_offline_is_not_current() {
        let dir = Directory::default();
        assert_eq!(dir.snapshot().await.status, Feed::NotConnected);
        dir.from_bridge(sample(json!([]), 12, 0, true))
            .await
            .unwrap();
        let fleet = dir.snapshot().await;
        assert!(fleet.machines[0].tools.is_none());
        assert!(
            !serde_json::to_string(&fleet)
                .unwrap()
                .contains("private-serial")
        );
        dir.from_bridge(sample(json!([]), 12, 12, true))
            .await
            .unwrap();
        assert!(
            dir.snapshot().await.machines[0]
                .tools
                .as_ref()
                .unwrap()
                .is_empty()
        );
        let reports = json!([{"tool_id":"08","state":"in_pocket","pocket":3}]);
        dir.from_bridge(sample(reports.clone(), 1, 0, false))
            .await
            .unwrap();
        assert!(dir.snapshot().await.machines[0].tools.is_none());
        dir.from_bridge(sample(reports, 1, 0, true)).await.unwrap();
        let fleet = dir.snapshot().await;
        assert_eq!(fleet.machines[0].tools.as_ref().unwrap()[0].slot, "T8");
        dir.cache.write().await.updated = Some(Instant::now() - MAX_AGE);
        let expired = dir.snapshot().await;
        assert_eq!(expired.status, Feed::Unavailable);
        assert_eq!(expired.machines[0].name, "Sample lathe");
        assert!(expired.machines[0].tools.is_none());
    }
    #[tokio::test]
    async fn ambiguous_slots_and_unknown_pockets_are_not_synthesized() {
        let dir = Directory::default();
        dir.from_bridge(sample(
            json!([
                {"tool_id":"8","pocket":0,"state":"active"},
                {"tool_id":"T08","pocket":1,"state":"in_pocket"},
                {"tool_id":"10","pocket":2,"state":"in_pocket"},
                {"tool_id":"T010","pocket":-4,"state":"unknown"},
                {"tool_id":"0","pocket":0,"state":"active"},
                {"tool_id":"12","pocket":3,"state":"in_pocket","tool_type":"0"}
            ]),
            6,
            0,
            true,
        ))
        .await
        .unwrap();
        let m = dir.snapshot().await.machines.remove(0);
        assert!(!m.table_complete);
        let rows = m.tools.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].slot, "T12");
        assert!(rows[0].tool_type.is_none());
    }
    #[tokio::test]
    async fn conflicting_mill_pockets_are_not_reported_as_known_slots() {
        for pocket in [0, 7] {
            let state = if pocket == 0 { "active" } else { "in_pocket" };
            let mut telemetry = sample(
                json!([
                    {"tool_id":"1","state":state,"pocket":pocket},
                    {"tool_id":"2","state":state,"pocket":pocket},
                    {"tool_id":"3","state":"in_pocket","pocket":8}
                ]),
                3,
                0,
                true,
            );
            telemetry.machines[0].tools.as_mut().unwrap().table_kind = TableKind::Mill;
            let dir = Directory::default();
            dir.from_bridge(telemetry).await.unwrap();
            let mill = dir.snapshot().await.machines.remove(0);
            assert!(!mill.table_complete);
            let tools = mill.tools.unwrap();
            assert_eq!(tools.len(), 1);
            assert_eq!(tools[0].slot, "T3");
        }
    }
    #[tokio::test]
    async fn a_malformed_mill_number_cannot_double_claim_a_pocket() {
        for (first, second) in [("4", "0"), ("0", "4")] {
            let mut data = sample(
                json!([
                    {"tool_id":first,"state":"in_pocket","pocket":2},
                    {"tool_id":second,"state":"in_pocket","pocket":2},
                    {"tool_id":"6","state":"in_pocket","pocket":3}
                ]),
                3,
                0,
                true,
            );
            data.machines[0].tools.as_mut().unwrap().table_kind = TableKind::Mill;
            let directory = Directory::default();
            directory.from_bridge(data).await.unwrap();
            let machine = directory.snapshot().await.machines.remove(0);
            assert!(!machine.table_complete);
            let rows = machine.tools.unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].slot, "T6");
        }
    }
    #[tokio::test]
    async fn origin_is_fixed_and_a_configured_collector_cannot_be_replaced() {
        for url in [
            "http://example.org",
            "https://example.org/path",
            "https://example.org/?x=1",
            "https://bad@example.org",
            "file:///etc",
        ] {
            assert!(Source::new(url, None).is_err());
        }
        let mut dir = Directory::default();
        let task = dir.connect("http://127.0.0.1:1", None).unwrap();
        assert!(
            dir.from_bridge(sample(json!([]), 12, 0, true))
                .await
                .is_err()
        );
        task.abort();
    }
}
