mod support;

use ha_shop::{
    api::{self, Access, Context},
    store::Store,
};
use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Output, Stdio},
};
use tempfile::TempDir;

const CLI: &str = env!("CARGO_BIN_EXE_ha-shop");
const OP: &str = "example-operator-credential-for-test-only";
const READ: &str = "example-reader-credential-for-test-only";

fn cli() -> Command {
    let mut c = Command::new(CLI);
    for name in [
        "SHOP_TRANSPORT",
        "SHOP_URL",
        "SHOP_TOKEN",
        "SHOP_TOKEN_FILE",
        "HOME_ASSISTANT_TOKEN",
        "HOME_ASSISTANT_URL",
        "HOME_ASSISTANT_TOKEN_FILE",
    ] {
        c.env_remove(name);
    }
    c
}
fn run(command: &mut Command, input: &[u8]) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}
fn parse(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}
fn invoke(url: &str, args: &[&str], input: &[u8]) -> Value {
    parse(run(
        cli()
            .env("SHOP_URL", url)
            .env("SHOP_TOKEN", OP)
            .arg("--json")
            .args(args),
        input,
    ))
}
async fn store(dir: &TempDir) -> Store {
    Store::open(&dir.path().join("test.sqlite3")).await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn enroll_place_break_replay_and_undo() {
    let dir = tempfile::tempdir().unwrap();
    let shop = store(&dir).await;
    shop.directory().from_bridge(serde_json::from_value(json!({"machines":[
        {"id":"mill","name":"Sample mill","available":true,"last_seen":support::last_seen(),"tools":{"table_kind":"mill","raw_slot_count":1,"unassigned_tool_count":0,"tools":[{"tool_id":"02","pocket":5,"state":"in_pocket"}]}}
    ]})).unwrap()).await.unwrap();
    let ctx = Context::new(shop)
        .with_token(OP, Access::Operator)
        .unwrap()
        .with_token(READ, Access::Reader)
        .unwrap();
    let server = api::start("127.0.0.1:0".parse().unwrap(), ctx).unwrap();
    let url = format!("http://{}", server.local_addr());
    assert_eq!(invoke(&url, &["system"], b"")["access"], "operator");
    let fleet = invoke(&url, &["machines"], b"");
    assert_eq!(fleet["machines"][0]["tools"][0]["slot"], "T2");
    for (id, kind, name) in [
        ("vise", "vise", "Sample vise"),
        ("drill", "drill", "Stub drill"),
    ] {
        let item = invoke(
            &url,
            &[
                "add", "--id", id, "--kind", kind, "--name", name, "--key", id,
            ],
            b"",
        );
        assert_eq!(item["product"]["name"], name);
    }
    let snapshot = invoke(
        &url,
        &["list", "--kind", "drill", "--available", "stub"],
        b"",
    );
    assert_eq!(snapshot["items"].as_array().unwrap().len(), 1);
    assert_eq!(snapshot["cursor"], 2);
    let mounted = invoke(
        &url,
        &["install", "drill", "--machine", "mill", "--slot", "t2"],
        b"",
    );
    assert_eq!(mounted["mounts"][0]["slot"], "T2");
    assert_eq!(
        invoke(&url, &["tools", "mill"], b"")["paired"],
        json!([mounted])
    );
    let broken = [
        "broke",
        "drill",
        "--machine",
        "mill",
        "--slot",
        "T2",
        "--revision",
        "2",
        "--key",
        "once",
        "--note",
        "Chipped edge",
    ];
    let saved = invoke(&url, &broken, b"");
    assert_eq!(saved["stock"]["broken"], 1);
    assert_eq!(invoke(&url, &broken, b""), saved);
    let changes = invoke(&url, &["changes", "--after", "2"], b"");
    assert_eq!(changes["events"][1]["note"], "Chipped edge");
    let output = run(
        cli()
            .env("SHOP_URL", &url)
            .env("SHOP_TOKEN", READ)
            .args(["repair", "drill"]),
        b"",
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("403"));
    let reversed = invoke(&url, &["undo", "drill", "4"], b"");
    assert_eq!(reversed["mounts"], mounted["mounts"]);
    assert_eq!(
        invoke(&url, &["history", "drill", "--limit", "1"], b"")["has_more"],
        true
    );
    assert_eq!(invoke(&url, &["get", "drill"], b""), reversed);
    assert_eq!(invoke(&url, &["summary"], b"")["broken"], 0);
    server.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn table_fixture_is_not_a_paired_tool_number() {
    let dir = tempfile::tempdir().unwrap();
    let shop = store(&dir).await;
    shop.directory()
        .from_bridge(
            serde_json::from_value(json!({"machines":[{
                "id":"mill","name":"Mill","available":true,"last_seen":support::last_seen(),
                "tools":{"table_kind":"mill","raw_slot_count":1,"unassigned_tool_count":0,
                         "tools":[{"tool_id":"4","pocket":0,"state":"active"}]}
            }]}))
            .unwrap(),
        )
        .await
        .unwrap();
    let context = Context::new(shop)
        .with_token(OP, Access::Operator)
        .unwrap()
        .with_token(READ, Access::Reader)
        .unwrap();
    let server = api::start("127.0.0.1:0".parse().unwrap(), context).unwrap();
    let url = format!("http://{}", server.local_addr());
    for (kind, name) in [("vise", "Fixture vise"), ("drill", "Stub drill")] {
        invoke(
            &url,
            &["add", "--id", kind, "--kind", kind, "--name", name],
            b"",
        );
        invoke(
            &url,
            &["install", kind, "--machine", "mill", "--slot", "4"],
            b"",
        );
        let output = run(
            cli()
                .env("SHOP_URL", &url)
                .env("SHOP_TOKEN", READ)
                .args(["tools", "mill"]),
            b"",
        );
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout).unwrap();
        let slot = text.lines().find(|line| line.starts_with("T4 ")).unwrap();
        assert!(
            slot.contains(if kind == "vise" {
                "unpaired"
            } else {
                "Stub drill"
            }),
            "{text}"
        );
        assert!(!slot.contains("vise"));
        let fixture = text
            .lines()
            .find(|line| line.contains("Fixture vise"))
            .unwrap();
        assert!(fixture.contains("T4") && !fixture.contains("active"));
    }
    server.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reviewed_quantities_are_usable_and_only_unknown_units_need_counting() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::new(store(&dir).await)
        .with_token(OP, Access::Operator)
        .unwrap();
    let server = api::start("127.0.0.1:0".parse().unwrap(), ctx).unwrap();
    let url = format!("http://{}", server.local_addr());
    let input = json!({"data":[{"receipts":[{"receipt_uuid":"PRIVATE-REFERENCE",
        "download_url":"https://example.invalid/private","structured_data":{"merchant_name":"Example supply",
        "merchant_address":"redacted","line_items":[{"item_name":"Stub drill","item_quantity":"3.0","unit_cost":"redacted"},
        {"description":"Mystery text","quantity":2},{"description":"Shipping"},{"description":"End mill","quantity":-2},
        {"item_name":"Vise","item_quantity":"box"},{"item_name":"drill name@example.invalid"},
        {"item_name":"Drill","quantity":0}]}},
        {"receipt_uuid":"credit","structured_data":{"total_amount":"-2.0",
          "line_items":[{"item_name":"Vise","item_quantity":1}]}}]}]});
    let data = serde_json::to_vec(&input).unwrap();
    let scan = || parse(run(cli().args(["ramp", "scan", "--input", "-"]), &data));
    let batch = scan();
    assert_eq!(scan(), batch);
    assert_eq!(batch["lines"].as_array().unwrap().len(), 2);
    let safe = batch.to_string();
    for blocked in [
        "PRIVATE-REFERENCE",
        "https",
        "redacted",
        "unit_cost",
        "@",
        "box",
        "Mystery",
    ] {
        assert!(!safe.contains(blocked));
    }
    let preview = invoke(&url, &["ramp", "preview"], safe.as_bytes());
    assert_eq!(invoke(&url, &["summary"], b"")["records"], 0);
    let applied = invoke(
        &url,
        &[
            "ramp",
            "apply",
            "--key",
            "delivery",
            "--review",
            preview["review"].as_str().unwrap(),
        ],
        safe.as_bytes(),
    );
    assert_eq!(applied, preview);
    let repeated = invoke(&url, &["ramp", "preview"], safe.as_bytes());
    assert_eq!(repeated["lines"][0]["decision"], "duplicate");
    let uncounted = invoke(&url, &["list", "--needs-count"], b"");
    assert_eq!(uncounted["items"].as_array().unwrap().len(), 1);
    assert_eq!(uncounted["items"][0]["product"]["kind"], "vise");
    let snapshot = invoke(&url, &["list", "--available", "--kind", "drill"], b"");
    let drill = &snapshot["items"][0];
    assert_eq!(drill["stock"]["pending"], 0);
    assert_eq!(drill["stock"]["available"], 3);
    assert_eq!(drill["stock"]["needs_count"], false);
    let confirmed = invoke(&url, &["count", drill["id"].as_str().unwrap(), "2"], b"");
    assert_eq!(confirmed["stock"]["available"], 2);
    assert_eq!(confirmed["stock"]["needs_count"], false);
    server.close().await.unwrap();
}

#[test]
fn transport_credentials_do_not_cross_and_insecure_origins_are_rejected() {
    let output = run(
        cli()
            .env("SHOP_TOKEN", OP)
            .env("HOME_ASSISTANT_URL", "http://127.0.0.1:1")
            .args(["--transport", "home-assistant", "list"]),
        b"",
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("set HOME_ASSISTANT_TOKEN"));
    for url in [
        "http://example.invalid",
        "http://example.invalid@localhost/",
        "https://example.invalid/path",
        "http://127.0.0.1:1/?q=sensitive",
    ] {
        let output = run(
            cli()
                .env("SHOP_TOKEN", OP)
                .env("SHOP_URL", url)
                .arg("system"),
            b"",
        );
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success() && text.contains("origin"));
        assert!(!text.contains(OP) && !text.contains("sensitive"));
    }
}

#[cfg(unix)]
#[test]
fn agent_scan_walks_pages_deduplicates_and_drops_unrelated_data() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let ramp = temp.path().join("ramp");
    let shell = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join("sh"))
        .find(|p| p.is_file())
        .unwrap();
    let fake = r#"
set -e
[ "$1 $2 $3 $4 $5 $6" = "--profile $EXPECTED_PROFILE --env production --no-input --agent" ]
[ -z "$SHOP_TOKEN$HOME_ASSISTANT_TOKEN" ]
[ "$9" = "--json" ]
body=$(cat)
case "$7 $8" in
  'transactions list')
    case "$body" in
      *cursor-two*) echo '{"data":[{"transactions":[{"transaction_uuid":"tx","merchant_name":"Sample shop","receipt_uuids":["one","two"]}]}],"pagination":null}' ;;
      *) echo '{"data":[{"transactions":[{"transaction_uuid":"tx","merchant_name":"Example shop","receipt_uuids":["one"]},{"merchant_name":"other","receipt_uuids":["skip"]},{"merchant_name":"Sample shop","amount_value":-1,"receipt_uuids":["refund"]}]}],"pagination":{"next_cursor":"cursor-two"}}' ;;
    esac ;;
  'receipts search')
    echo '{"data":[{"receipts":[{"receipt_uuid":"two","transaction_uuid":"tx"},{"receipt_uuid":"refund","transaction_uuid":"credit"}],"next_offset":null}]}' ;;
  'receipts get')
    case "$body" in
      *'"receipt_uuids":["one","two"]'*'"include_download_links":false'*)
      echo '{"data":[{"receipts":[{"receipt_uuid":"one","structured_data":{"line_items":[{"description":"Example drill","quantity":3,"total":"secret"},{"item_name":"Duty surcharge"},{"item_name":"Returned drill set","item_total_price":-20},{"item_name":"Vise rebate","item_total_price":-5}]}},{"receipt_uuid":"two","structured_data":{"line_items":[{"name":"Example vise","quantity":1}]}}]}]}' ;;
      *) exit 1 ;;
    esac ;;
  *) exit 1 ;;
esac
"#;
    std::fs::write(&ramp, format!("#!{}{}", shell.display(), fake)).unwrap();
    std::fs::set_permissions(&ramp, std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = format!(
        "{}:{}",
        temp.path().display(),
        std::env::var("PATH").unwrap()
    );
    let mut cmd = cli();
    cmd.env("EXPECTED_PROFILE", "agent")
        .env("SHOP_TOKEN", OP)
        .env("HOME_ASSISTANT_TOKEN", READ)
        .env("PATH", &path)
        .args(["ramp", "scan", "--merchant", "shop", "--search", "vise"]);
    let result = parse(run(&mut cmd, b""));
    assert_eq!(result["lines"].as_array().unwrap().len(), 2);
    for line in result["lines"].as_array().unwrap() {
        assert_eq!(line["source"]["purchase_key"], ha_shop::digest("tx"));
    }
    assert!(!result.to_string().contains("secret"));
    let mut google = cli();
    google
        .env("EXPECTED_PROFILE", "human")
        .env("PATH", &path)
        .args([
            "ramp",
            "scan",
            "--profile",
            "human",
            "--merchant",
            "shop",
            "--search",
            "vise",
        ]);
    assert_eq!(parse(run(&mut google, b"")), result);
    std::fs::write(&ramp,format!("#!{}\ncat >/dev/null\necho '{{\"error\":{{\"code\":401,\"message\":\"secret\"}},\"data\":[]}}'\nexit 1\n",shell.display())).unwrap();
    let denied = run(&mut cmd, b"");
    assert!(!denied.status.success() && denied.stdout.is_empty());
    let text = String::from_utf8_lossy(&denied.stderr);
    assert!(text.contains("not signed in") && !text.contains("secret"));
    let denied = run(&mut google, b"");
    assert!(!denied.status.success() && denied.stdout.is_empty());
    let text = String::from_utf8_lossy(&denied.stderr);
    assert!(text.contains("--profile human") && !text.contains("secret"));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn install_and_replace_a_spare_with_no_slot_then_assign_it_once() {
    let dir = tempfile::tempdir().unwrap();
    let shop = store(&dir).await;
    shop.directory()
        .from_bridge(
            serde_json::from_value(json!({"machines":[
                {"id":"mill","name":"Mill","available":false}
            ]}))
            .unwrap(),
        )
        .await
        .unwrap();
    let ctx = Context::new(shop).with_token(OP, Access::Operator).unwrap();
    let server = api::start("127.0.0.1:0".parse().unwrap(), ctx).unwrap();
    let url = format!("http://{}", server.local_addr());
    invoke(
        &url,
        &[
            "add",
            "--id",
            "bit",
            "--kind",
            "drill",
            "--name",
            "Stub drill",
            "--quantity",
            "3",
        ],
        b"",
    );
    let install = [
        "install",
        "bit",
        "--machine",
        "mill",
        "--key",
        "fit",
        "--revision",
        "1",
    ];
    let fitted = invoke(&url, &install, b"");
    assert_eq!(fitted["unslotted"], json!(["mill"]));
    assert_eq!(fitted["stock"]["available"], 2);
    let swapped = invoke(
        &url,
        &[
            "broke",
            "bit",
            "--machine",
            "mill",
            "--unslotted",
            "--replace",
        ],
        b"",
    );
    assert_eq!(swapped["unslotted"], fitted["unslotted"]);
    assert_eq!(swapped["stock"]["available"], 1);
    assert_eq!(swapped["stock"]["broken"], 1);
    let located = invoke(
        &url,
        &["assign-slot", "bit", "--machine", "mill", "--slot", "4"],
        b"",
    );
    assert_eq!(located["stock"], swapped["stock"]);
    assert_eq!(located["mounts"][0]["slot"], "T4");
    assert_eq!(invoke(&url, &install, b""), fitted);
    let spare = invoke(
        &url,
        &[
            "broke",
            "bit",
            "--machine",
            "mill",
            "--slot",
            "t04",
            "--replace",
        ],
        b"",
    );
    assert_eq!(spare["stock"]["available"], 0);
    assert_eq!(spare["stock"]["broken"], 2);
    assert_eq!(spare["mounts"], located["mounts"]);
    let events = invoke(&url, &["history", "bit"], b"");
    assert_eq!(events["events"][4]["action"], "replaced_broken");
    assert_eq!(
        events["events"][4]["target"],
        json!({"machine_id":"mill","slot":"T4"})
    );
    assert_eq!(
        events["events"][2]["target"],
        json!({"machine_id":"mill","slot":null})
    );
    server.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn already_installed_from_ramp_needs_no_invented_count_or_tool_number() {
    let dir = tempfile::tempdir().unwrap();
    let shop = store(&dir).await;
    shop.directory()
        .from_bridge(
            serde_json::from_value(json!({"machines":[
                {"id":"mill","name":"Sample mill","available":false}
            ]}))
            .unwrap(),
        )
        .await
        .unwrap();
    let ctx = Context::new(shop).with_token(OP, Access::Operator).unwrap();
    let server = api::start("127.0.0.1:0".parse().unwrap(), ctx).unwrap();
    let url = format!("http://{}", server.local_addr());
    let batch = scanned(&receipt(
        "new",
        "delivery",
        json!([{"item_name":"Spot drill","quantity":null}]),
    ));
    let imported = apply_batch(&url, "receipt", &batch);
    let id = imported["lines"][0]["item_id"].as_str().unwrap();
    let before = invoke(&url, &["get", id], b"");
    assert_eq!(before["stock"]["available"], 0);
    assert_eq!(before["stock"]["pending"], 0);
    assert_eq!(before["stock"]["needs_count"], true);
    let seen = [
        "install",
        id,
        "--machine",
        "mill",
        "--already-installed",
        "--revision",
        "1",
        "--key",
        "seen",
    ];
    let pending = invoke(&url, &seen, b"");
    assert_eq!(pending["stock"], before["stock"]);
    assert_eq!(pending["mounts"], json!([]));
    assert_eq!(pending["unslotted"], json!(["mill"]));
    assert_eq!(
        invoke(&url, &["tools", "mill"], b"")["paired"],
        json!([pending])
    );
    assert_eq!(invoke(&url, &["summary"], b"")["mounted"], 1);
    let located = invoke(
        &url,
        &["assign-slot", id, "--machine", "mill", "--slot", "t04"],
        b"",
    );
    assert_eq!(located["stock"], before["stock"]);
    assert_eq!(located["mounts"][0]["slot"], "T4");
    assert_eq!(located["unslotted"], json!([]));
    assert_eq!(invoke(&url, &seen, b""), pending);
    assert_eq!(invoke(&url, &["get", id], b""), located);
    assert_eq!(invoke(&url, &["summary"], b"")["mounted"], 1);
    let broken = invoke(
        &url,
        &["broke", id, "--machine", "mill", "--slot", "4"],
        b"",
    );
    assert_eq!(broken["stock"]["broken"], 1);
    assert_eq!(broken["stock"]["available"], 0);
    assert_eq!(broken["stock"]["needs_count"], true);
    let counted = invoke(&url, &["count", id, "2"], b"");
    let present = invoke(
        &url,
        &[
            "install",
            id,
            "--machine",
            "mill",
            "--slot",
            "T1",
            "--already-installed",
        ],
        b"",
    );
    assert_eq!(present["stock"], counted["stock"]);
    let next = invoke(
        &url,
        &["install", id, "--machine", "mill", "--slot", "T2"],
        b"",
    );
    assert_eq!(next["stock"]["available"], 1);
    let events = invoke(&url, &["history", id], b"");
    assert_eq!(events["events"][1]["action"], "already_installed");
    assert_eq!(events["events"][2]["action"], "slot_assigned");
    assert_eq!(events["events"][5]["action"], "already_installed");
    assert_eq!(events["events"][6]["action"], "installed");
    assert_eq!(
        invoke(
            &url,
            &["ramp", "preview"],
            &serde_json::to_vec(&batch).unwrap()
        )["lines"][0]["decision"],
        "duplicate"
    );
    server.close().await.unwrap();
}

fn receipt(id: &str, charge: &str, line_items: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"data":[{"receipts":[{
        "receipt_uuid":id, "transaction_uuid":charge,
        "structured_data":{"merchant_name":"Shop tools","line_items":line_items}
    }]}]}))
    .unwrap()
}
fn scanned(data: &[u8]) -> Value {
    parse(run(cli().args(["ramp", "scan", "--input", "-"]), data))
}
fn apply_batch(url: &str, key: &str, batch: &Value) -> Value {
    let input = serde_json::to_vec(batch).unwrap();
    let preview = invoke(url, &["ramp", "preview"], &input);
    let applied = invoke(
        url,
        &[
            "ramp",
            "apply",
            "--key",
            key,
            "--review",
            preview["review"].as_str().unwrap(),
        ],
        &input,
    );
    assert_eq!(preview, applied);
    applied
}
async fn operator(dir: &TempDir) -> (dropshot::HttpServer<std::sync::Arc<Context>>, String) {
    let ctx = Context::new(store(dir).await)
        .with_token(OP, Access::Operator)
        .unwrap();
    let server = api::start("127.0.0.1:0".parse().unwrap(), ctx).unwrap();
    let url = format!("http://{}", server.local_addr());
    (server, url)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeated_ramp_uploads_do_not_buy_the_same_tools_twice() {
    let dir = tempfile::tempdir().unwrap();
    let (server, url) = operator(&dir).await;
    let order = json!([{"item_name":"Stub drill", "item_quantity":2},
                     {"item_name":"End mill", "item_quantity":1},
                     {"item_name":"Stub drill", "item_quantity":2}]);
    let first = receipt("private-a", "private-charge", order.clone());
    let mut reviewed = scanned(&first);
    reviewed["lines"][0]["name"] = json!("Reviewed tool");
    let result = apply_batch(&url, "initial", &reviewed);
    assert_eq!(invoke(&url, &["summary"], b"")["records"], 3);
    let id = result["lines"][0]["item_id"].as_str().unwrap();
    invoke(&url, &["count", id, "1"], b"");
    server.close().await.unwrap();

    let (server, url) = operator(&dir).await;
    let copy = receipt(
        "private-b",
        "private-charge",
        json!([
            {"item_name":"End mill", "item_quantity":1},
            {"item_name":"Stub drill","item_quantity":2},
            {"item_name":"Stub drill","item_quantity":2}
        ]),
    );
    let second = scanned(&copy);
    assert!(!second.to_string().contains("private-"));
    let repeated = apply_batch(&url, "another-scan", &second);
    assert!(
        repeated["lines"]
            .as_array()
            .unwrap()
            .iter()
            .all(|x| x["decision"] == "duplicate")
    );
    assert_eq!(invoke(&url, &["summary"], b"")["records"], 3);
    let current = invoke(&url, &["get", id], b"");
    assert_eq!(current["stock"]["needs_count"], false);
    assert_eq!(current["stock"]["pending"], 0);
    for raw in [&first, &copy] {
        let new = invoke(&url, &["ramp", "scan", "--new-only", "--input", "-"], raw);
        assert_eq!(new["lines"], json!([]));
    }
    let other = receipt("another", "separate-charge", order);
    let new = invoke(
        &url,
        &["ramp", "scan", "--new-only", "--input", "-"],
        &other,
    );
    assert_eq!(new["lines"].as_array().unwrap().len(), 3);
    let next = apply_batch(&url, "legitimate", &new);
    assert!(
        next["lines"]
            .as_array()
            .unwrap()
            .iter()
            .all(|x| x["decision"] == "new")
    );
    server.close().await.unwrap();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changed_ocr_split_charges_and_distinct_deliveries_are_reviewed() {
    let dir = tempfile::tempdir().unwrap();
    let (server, url) = operator(&dir).await;
    let delivery = |id: &str, charge: &str, name: &str, n: u32| {
        receipt(id, charge, json!([{"item_name":name, "item_quantity":n}]))
    };
    let first = scanned(&delivery("a", "card-1", "End mill", 2));
    let original = apply_batch(&url, "initial", &first);
    let id = original["lines"][0]["item_id"].as_str().unwrap();
    let preview = |batch: &Value| {
        invoke(
            &url,
            &["ramp", "preview"],
            &serde_json::to_vec(batch).unwrap(),
        )
    };
    for raw in [
        delivery("a", "card-1", "End mill", 9),
        delivery("b", "card-1", "End mill", 3),
        delivery("c", "card-1", "Face mill", 1),
    ] {
        let batch = invoke(&url, &["ramp", "scan", "--new-only", "--input", "-"], &raw);
        assert_eq!(preview(&batch)["lines"][0]["decision"], "conflict");
    }
    let mut split = scanned(&delivery("split", "card-2", "Carbide end mill", 2));
    split["lines"][0]["resolution"] =
        json!({"action":"duplicate_of","source_key":first["lines"][0]["source_key"]});
    assert_eq!(
        apply_batch(&url, "alias", &split)["lines"][0]["decision"],
        "duplicate"
    );
    assert_eq!(invoke(&url, &["get", id], b"")["stock"]["available"], 2);
    let mut separate = scanned(&delivery("c", "card-1", "Face mill", 1));
    separate["lines"][0]["resolution"] = json!({"action":"distinct"});
    assert_eq!(
        apply_batch(&url, "different", &separate)["lines"][0]["decision"],
        "new"
    );
    assert_eq!(invoke(&url, &["summary"], b"")["records"], 2);
    server.close().await.unwrap();
    let (server, url) = operator(&dir).await;
    let raw = delivery("split", "card-2", "Carbide end mill", 2);
    let pending = invoke(&url, &["ramp", "scan", "--new-only", "--input", "-"], &raw);
    assert_eq!(pending["lines"], json!([]));
    let copy = scanned(&delivery(
        "duplicate-split",
        "card-2",
        "Carbide end mill",
        2,
    ));
    assert_eq!(
        invoke(
            &url,
            &["ramp", "preview"],
            &serde_json::to_vec(&copy).unwrap()
        )["lines"][0]["decision"],
        "duplicate"
    );
    server.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn baseline_receipt_keys_survive_the_source_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let (server, url) = operator(&dir).await;
    let upgraded = scanned(&receipt(
        "legacy",
        "payment",
        json!([{"item_name":"Spot drill","quantity":1}]),
    ));
    let mut legacy = upgraded.clone();
    legacy["lines"][0].as_object_mut().unwrap().remove("source");
    apply_batch(&url, "old", &legacy);
    let replay = apply_batch(&url, "new", &upgraded);
    assert_eq!(replay["lines"][0]["decision"], "duplicate");
    let rescan = receipt(
        "legacy-upload",
        "payment",
        json!([{"item_name":"Spot drill","quantity":1}]),
    );
    assert_eq!(
        invoke(
            &url,
            &["ramp", "scan", "--new-only", "--input", "-"],
            &rescan
        )["lines"],
        json!([])
    );
    assert_eq!(invoke(&url, &["summary"], b"")["records"], 1);
    server.close().await.unwrap();
}
#[test]
fn inventory_names_do_not_get_lost_as_fees_or_misread_as_cutters() {
    let products = [
        ("Feeder roll", "accessory"),
        ("Clamping\u{99} jaw pair", "jaw"),
        (
            "Centering vise base for 80 mm jaws (does not include jaws)",
            "vise",
        ),
        ("Quick-Point clamping studs", "fixture"),
        ("Probe calibration kit with ring gauge", "measuring_tool"),
        ("1/4 inch hydraulic chuck collet", "collet"),
        ("ER16 collet chuck", "holder"),
        ("End mill holder", "holder"),
        ("Collet set, 4 pieces", "tool_set"),
        ("Drill chuck spanner wrench", "hand_tool"),
        ("Drill set", "tool_set"),
        ("Digital caliper", "measuring_tool"),
        ("Cordless drill", "power_tool"),
        ("Coolant-fed carbide drill", "drill"),
        ("Chip-free tap", "tap"),
        ("Thread mill", "thread_mill"),
        ("Carbide chamfering end mill", "chamfer_mill"),
        ("Tap wrench", "hand_tool"),
    ];
    let items = products
        .iter()
        .map(|(name, _)| json!({"item_name":name}))
        .chain([
            json!({"item_name":"Fee: processing"}),
            json!({"item_name":"Shipping cost"}),
            json!({"item_name":"Fees"}),
            json!({"item_name":"Sales tax"}),
        ])
        .collect::<Vec<_>>();
    let batch = scanned(&receipt("test", "charge", json!(items)));
    let lines = batch["lines"].as_array().unwrap();
    assert_eq!(lines.len(), products.len());
    for (index, (line, (name, kind))) in lines.iter().zip(products).enumerate() {
        assert_eq!(line["source"]["line_index"], index, "{name}");
        assert_eq!(line["kind"], kind, "{name}");
    }
    assert_eq!(lines[1]["name"], "Clamping™ jaw pair");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_charge_link_is_reviewable_and_links_copies_in_either_order() {
    for reverse in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (server, url) = operator(&dir).await;
        let lines = json!([{"item_name":"Stub drill","quantity":3,"part_number":"EX-3","manufacturer":"Fixture"}]);
        let live = receipt("original", "one", lines.clone());
        let copy = receipt("copy", "one", lines.clone());
        let mut saved = scanned(&live);
        saved["lines"][0]["source"]["purchase_key"] = Value::Null;
        let first = apply_batch(&url, "saved", &saved);
        let id = first["lines"][0]["item_id"].as_str().unwrap();
        let mut together = scanned(&copy);
        together["lines"]
            .as_array_mut()
            .unwrap()
            .push(scanned(&live)["lines"][0].clone());
        if reverse {
            together["lines"].as_array_mut().unwrap().reverse();
        }
        let preview = invoke(
            &url,
            &["ramp", "preview"],
            &serde_json::to_vec(&together).unwrap(),
        );
        assert!(
            preview["lines"]
                .as_array()
                .unwrap()
                .iter()
                .all(|l| l["decision"] == "duplicate")
        );
        let scan =
            |input: &[u8]| invoke(&url, &["ramp", "scan", "--new-only", "--input", "-"], input);
        // Preview rolled back, so the original still needs its metadata attached.
        assert_eq!(scan(&live)["lines"].as_array().unwrap().len(), 1);
        let bound = apply_batch(&url, "bind", &together);
        assert_eq!(bound, preview);
        assert_eq!(scan(&live)["lines"], json!([]));
        assert_eq!(scan(&copy)["lines"], json!([]));
        assert_eq!(invoke(&url, &["get", id], b"")["stock"]["available"], 3);
        assert_eq!(invoke(&url, &["list"], b"")["cursor"], 1);
        let wrong = scan(&receipt("original", "changed-payment", lines));
        let check = invoke(
            &url,
            &["ramp", "preview"],
            &serde_json::to_vec(&wrong).unwrap(),
        );
        assert_eq!(check["lines"][0]["decision"], "conflict");
        server.close().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn partial_attachment_overlap_never_hides_a_repeat_order() {
    let dir = tempfile::tempdir().unwrap();
    let (server, url) = operator(&dir).await;
    let items = |second: &str| json!([{"item_name":"Stub drill","quantity":3},{"item_name":second,"quantity":1}]);
    let first = scanned(&receipt("original", "one", items("Vise")));
    apply_batch(&url, "one", &first);
    for products in [
        json!([{"item_name":"Stub drill","quantity":3}]),
        items("Collet"),
    ] {
        let raw = receipt("second", "one", products.clone());
        let mut kept = invoke(&url, &["ramp", "scan", "--new-only", "--input", "-"], &raw);
        assert_eq!(
            kept["lines"].as_array().unwrap().len(),
            products.as_array().unwrap().len()
        );
        let batch = serde_json::to_vec(&kept).unwrap();
        let preview = invoke(&url, &["ramp", "preview"], &batch);
        assert_eq!(preview["lines"][0]["decision"], "conflict");
        if products.as_array().unwrap().len() == 2 {
            for line in kept["lines"].as_array_mut().unwrap() {
                line["resolution"] = json!({"action":"distinct"});
            }
            assert_eq!(
                apply_batch(&url, "second", &kept)["lines"][0]["decision"],
                "new"
            );
        }
    }
    server.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interleaved_uploads_match_whole_receipts_in_input_order() {
    let a = json!({"item_name":"Stub drill","quantity":3});
    let b = json!({"item_name":"Vise","quantity":1});
    let original = scanned(&receipt("original", "one", json!([a, b])));
    let copy = scanned(&receipt("copy", "one", json!([b, a])));
    let lines = [
        &original["lines"][0],
        &original["lines"][1],
        &copy["lines"][0],
        &copy["lines"][1],
    ];
    for order in [[0, 2, 1, 3], [2, 1, 3, 0], [0, 3, 2, 1], [3, 0, 1, 2]] {
        let dir = tempfile::tempdir().unwrap();
        let (server, url) = operator(&dir).await;
        let batch = json!({"lines":order.map(|i|lines[i])});
        let preview = invoke(
            &url,
            &["ramp", "preview"],
            &serde_json::to_vec(&batch).unwrap(),
        );
        for (i, row) in order.iter().enumerate() {
            let proposal = &preview["lines"][i];
            assert_eq!(proposal["index"], i);
            let expected = if *row / 2 == order[0] / 2 {
                "new"
            } else {
                "duplicate"
            };
            assert_eq!(proposal["decision"], expected, "{order:?} at {i}");
        }
        assert_eq!(apply_batch(&url, "both", &batch), preview);
        assert_eq!(invoke(&url, &["list"], b"")["cursor"], 2);
        server.close().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expanded_original_does_not_hide_a_shorter_upload() {
    let dir = tempfile::tempdir().unwrap();
    let (server, url) = operator(&dir).await;
    let a = json!({"item_name":"Stub drill","quantity":3});
    let b = json!({"item_name":"Vise","quantity":1});
    apply_batch(
        &url,
        "first",
        &scanned(&receipt("original", "one", json!([a]))),
    );
    let both = serde_json::to_vec(&json!({"data":[{"receipts":[
        {"receipt_uuid":"original","transaction_uuid":"one","structured_data":{"line_items":[a,b]}},
        {"receipt_uuid":"copy","transaction_uuid":"one","structured_data":{"line_items":[a]}}
    ]}]}))
    .unwrap();
    let kept = invoke(&url, &["ramp", "scan", "--new-only", "--input", "-"], &both);
    assert_eq!(kept["lines"].as_array().unwrap().len(), 2);
    let key = &scanned(&receipt("copy", "one", json!([a])))["lines"][0]["source_key"];
    for mut batch in [kept, scanned(&both)] {
        for _ in 0..2 {
            let lines = batch["lines"].as_array().unwrap();
            let index = lines.iter().position(|l| &l["source_key"] == key).unwrap();
            let preview = invoke(
                &url,
                &["ramp", "preview"],
                &serde_json::to_vec(&batch).unwrap(),
            );
            assert_eq!(preview["lines"][index]["decision"], "conflict");
            batch["lines"].as_array_mut().unwrap().reverse();
        }
    }
    server.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn payment_spanning_check_limit_is_kept_for_review_as_a_whole() {
    let dir = tempfile::tempdir().unwrap();
    let (server, url) = operator(&dir).await;
    let line = json!({"item_name":"Stub drill","quantity":3});
    apply_batch(
        &url,
        "first",
        &scanned(&receipt("original", "large", json!([line]))),
    );
    let batch = serde_json::to_vec(&json!({"data":[{"receipts":[
        {"receipt_uuid":"original","transaction_uuid":"large","structured_data":{"line_items":vec![line.clone();500]}},
        {"receipt_uuid":"copy","transaction_uuid":"large","structured_data":{"line_items":[line]}},
        {"receipt_uuid":"other","transaction_uuid":"small","structured_data":{"line_items":[line]}}
    ]}]})).unwrap();
    apply_batch(
        &url,
        "other",
        &scanned(&receipt("other", "small", json!([line]))),
    );
    let pending = invoke(
        &url,
        &["ramp", "scan", "--new-only", "--input", "-"],
        &batch,
    );
    let lines = pending["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 501);
    assert!(
        lines
            .iter()
            .all(|l| l["source"]["purchase_key"] == ha_shop::digest("large"))
    );
    server.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn known_alias_cannot_hide_a_change_to_the_original() {
    for (a, b) in [("first", "copy"), ("copy", "first")] {
        let dir = tempfile::tempdir().unwrap();
        let (server, url) = operator(&dir).await;
        let bit = json!({"item_name":"Stub drill","quantity":3});
        let vise = json!({"item_name":"Vise","quantity":1});
        for id in [a, b] {
            apply_batch(&url, id, &scanned(&receipt(id, "one", json!([bit]))));
        }
        let batch = serde_json::to_vec(&json!({"data":[{"receipts":[
            {"receipt_uuid":a,"transaction_uuid":"one","structured_data":{"line_items":[bit,vise]}},
            {"receipt_uuid":b,"transaction_uuid":"one","structured_data":{"line_items":[bit]}},
            {"receipt_uuid":"third","transaction_uuid":"one","structured_data":{"line_items":[bit]}}
        ]}]}))
        .unwrap();
        let pending = invoke(
            &url,
            &["ramp", "scan", "--new-only", "--input", "-"],
            &batch,
        );
        assert_eq!(
            pending["lines"].as_array().unwrap().len(),
            2,
            "original {a}"
        );
        assert_eq!(invoke(&url, &["list"], b"")["cursor"], 1);
        server.close().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catalog_roundtrip_and_offline_inspection_never_overwrite_downloads() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::new(store(&dir).await)
        .with_token(OP, Access::Operator)
        .unwrap()
        .with_token(READ, Access::Reader)
        .unwrap();
    let server = api::start("127.0.0.1:0".parse().unwrap(), ctx).unwrap();
    let url = format!("http://{}", server.local_addr());
    let model = dir.path().join("fixture.STP");
    let bytes = b"ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\nENDSEC;\nEND-ISO-10303-21;";
    std::fs::write(&model, bytes).unwrap();
    let descriptor = parse(run(cli().args(["catalog", "inspect"]).arg(&model), b""));
    assert_eq!(descriptor["sha256"], ha_shop::digest(bytes));
    invoke(
        &url,
        &[
            "add",
            "--id",
            "fixture",
            "--kind",
            "vise",
            "--name",
            "Vise",
            "--part-number",
            "V33",
        ],
        b"",
    );
    let mut sheet = invoke(&url, &["catalog", "init", "fixture"], b"");
    sheet["sources"] = json!([{"title":"Sample vise","authority":"manufacturer","part_number":"V33","url":"https://example.com/vise","retrieved_at":"2026-01-10T11:20:00Z"}]);
    sheet["profile"]["measurements"] = json!([{"dimension":"clamping_min_mm","value":0.0,"source":0},
        {"dimension":"clamping_max_mm","value":35.5,"source":0}]);
    sheet["files"] =
        json!([{"name":"fixture.STP","label":"Model","scope":"part","file":descriptor,"source":0}]);
    let data = serde_json::to_vec(&sheet).unwrap();
    let args = [
        "catalog",
        "publish",
        "--key",
        "publish",
        "--revision",
        "0",
        "--files",
        dir.path().to_str().unwrap(),
    ];
    for _ in 0..2 {
        assert_eq!(invoke(&url, &args, &data)["revision"], 1);
    }
    assert_eq!(
        invoke(&url, &["catalog", "get", "fixture"], b"")["entry"]["sheet"]["files"],
        sheet["files"]
    );
    assert_eq!(
        invoke(&url, &["catalog", "fit", "--stock-mm", "35.5"], b"")["candidates"][0]["product"]["id"],
        "fixture"
    );
    assert_eq!(invoke(&url, &["catalog", "changes"], b"")["next_cursor"], 1);
    let raw = reqwest::Client::builder().no_gzip().build().unwrap();
    let sheet_url = format!("{url}/v1/products/fixture/catalog");
    let sheet_read = |encoding: &str| {
        raw.get(&sheet_url)
            .bearer_auth(READ)
            .header("Accept-Encoding", encoding)
    };
    let plain = sheet_read("gzip;q=0, identity").send().await.unwrap();
    assert!(!plain.headers().contains_key("content-encoding"));
    let zipped = sheet_read("gzip").send().await.unwrap();
    assert_eq!(
        zipped
            .headers()
            .get("content-encoding")
            .and_then(|v| v.to_str().ok()),
        Some("gzip")
    );
    assert!(
        zipped.headers()["vary"]
            .to_str()
            .unwrap()
            .eq_ignore_ascii_case("accept-encoding")
    );
    assert!(zipped.bytes().await.unwrap().len() < plain.bytes().await.unwrap().len());
    let out = dir.path().join("saved.step");
    let download = || {
        run(
            cli()
                .env("SHOP_URL", &url)
                .env("SHOP_TOKEN", READ)
                .args(["catalog", "download", &ha_shop::digest(bytes), "--output"])
                .arg(&out),
            b"",
        )
    };
    assert_eq!(parse(download()), descriptor);
    assert_eq!(std::fs::read(&out).unwrap(), bytes);
    std::fs::write(&out, b"existing").unwrap();
    assert!(!download().status.success());
    assert_eq!(std::fs::read(&out).unwrap(), b"existing");
    std::fs::write(&model, b"not the same file").unwrap();
    assert!(
        !run(
            cli().env("SHOP_URL", &url).env("SHOP_TOKEN", OP).args(args),
            &data
        )
        .status
        .success()
    );
    server.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fusion_scan_cli_replays_and_reviews_whole_products() {
    let dir = tempfile::tempdir().unwrap();
    let db = store(&dir).await;
    let ctx = Context::new(db)
        .with_token(OP, Access::Operator)
        .unwrap()
        .with_token(READ, Access::Reader)
        .unwrap();
    let server = api::start("127.0.0.1:0".parse().unwrap(), ctx).unwrap();
    let url = format!("http://{}", server.local_addr());
    for (id, kind) in [("D6", "drill"), ("H1", "holder")] {
        invoke(
            &url,
            &[
                "add",
                "--id",
                id,
                "--name",
                "Sample product",
                "--kind",
                kind,
                "--part-number",
                id,
                "--manufacturer",
                "Acme",
            ],
            b"",
        );
    }
    let before = invoke(&url, &["list"], b"");
    let mut file: Value = serde_json::from_str(include_str!("support/example-cam.json")).unwrap();
    let mut input = format!("{file}\r\n");
    file["file_id"] = json!("second");
    file["version_id"] = json!("second:version");
    input.push_str(&file.to_string());
    let args = ["fusion", "import"];
    assert!(
        !run(
            cli()
                .env("SHOP_URL", &url)
                .env("SHOP_TOKEN", READ)
                .args(args),
            input.as_bytes()
        )
        .status
        .success()
    );
    for _ in 0..2 {
        assert_eq!(
            invoke(&url, &args, input.as_bytes()),
            json!({"documents":2,"setups":2,"operations":4})
        );
    }
    let idx = invoke(&url, &["fusion", "list"], b"");
    assert_eq!(idx["documents"].as_array().unwrap().len(), 2);
    let id = idx["documents"][0]["summary"]["id"].as_str().unwrap();
    let review = invoke(&url, &["fusion", "review"], b"");
    assert_eq!(review.as_array().unwrap().len(), 1);
    let key = review[0]["id"].as_str().unwrap();
    let args = [
        "fusion",
        "match",
        key,
        "H1",
        "--key",
        "yes",
        "--revision",
        "0",
    ];
    assert_eq!(invoke(&url, &args, b"")["revision"], 1);
    assert_eq!(invoke(&url, &args, b"")["revision"], 1);
    let detail = invoke(&url, &["fusion", "show", id, "--version", "1"], b"");
    assert_eq!(detail["matches"][1]["product"]["id"], "H1");
    assert_eq!(
        invoke(&url, &["fusion", "unmatch", key], b"")["revision"],
        2
    );
    assert_eq!(invoke(&url, &["fusion", "review"], b""), json!([]));
    assert_eq!(invoke(&url, &["fusion", "reset", key], b"")["revision"], 3);
    assert_eq!(invoke(&url, &["fusion", "review"], b"")[0]["id"], key);
    assert_eq!(invoke(&url, &["list"], b""), before);
    let bad = run(
        cli()
            .env("SHOP_URL", &url)
            .env("SHOP_TOKEN", OP)
            .args(["fusion", "import"]),
        b"{\"bad\":\"redacted-sample\"}\n",
    );
    assert!(!bad.status.success());
    let error = String::from_utf8_lossy(&bad.stderr);
    assert!(error.contains("line 1") && !error.contains("redacted-sample"));
    server.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fusion_review_excludes_kit_only_holders_but_all_keeps_the_parent() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::new(store(&dir).await)
        .with_token(OP, Access::Operator)
        .unwrap();
    let server = api::start("127.0.0.1:0".parse().unwrap(), ctx).unwrap();
    let url = format!("http://{}", server.local_addr());
    invoke(
        &url,
        &[
            "add",
            "--id",
            "set",
            "--name",
            "Chuck set",
            "--kind",
            "tool_set",
            "--part-number",
            "SET-1",
            "--manufacturer",
            "Haas Tooling",
        ],
        b"",
    );
    let before = invoke(&url, &["list"], b"");
    let mut file: Value = serde_json::from_str(include_str!("support/example-cam.json")).unwrap();
    file["components"][1]["vendor"] = json!("Haas Automation");
    invoke(
        &url,
        &["fusion", "import"],
        &serde_json::to_vec(&file).unwrap(),
    );
    assert_eq!(
        invoke(&url, &["fusion", "review"], b"")
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let mut sheet = invoke(&url, &["catalog", "init", "set"], b"");
    sheet["sources"] = json!([
        {"title":"Example set","authority":"manufacturer","part_number":"SET-1",
         "url":"https://example.com/set","retrieved_at":"2026-01-10T11:20:00Z"},
        {"title":"Example holder","authority":"manufacturer","part_number":"H1",
         "cross_reference":{"inventory_part_number":"SET-1","basis":"Included holder"},
         "url":"https://example.com/holder","retrieved_at":"2026-01-10T11:20:00Z"}
    ]);
    sheet["profile"]["kit_holders"] = json!([{"source":1,"gauge_length_mm":64,"part_number":"H1"}]);
    invoke(
        &url,
        &["catalog", "publish", "--revision", "0"],
        &serde_json::to_vec(&sheet).unwrap(),
    );
    let pending = invoke(&url, &["fusion", "review"], b"");
    assert_eq!(pending.as_array().unwrap().len(), 1);
    assert_eq!(pending[0]["component"]["role"], "cutter");
    let all = invoke(&url, &["fusion", "review", "--all"], b"");
    let m = all
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["state"] == "kit")
        .unwrap();
    assert_eq!(m["kit_references"][0]["id"], "set");
    assert_eq!(m["product"], Value::Null);
    assert_eq!(invoke(&url, &["list"], b""), before);
    server.close().await.unwrap();
}
