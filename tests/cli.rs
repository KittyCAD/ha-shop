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
        {"id":"mill","name":"Sample mill","available":true,"tools":{"table_kind":"mill","raw_slot_count":1,"unassigned_tool_count":0,"tools":[{"tool_id":"02","pocket":5,"state":"in_pocket"}]}}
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
async fn imports_are_reviewed_and_not_usable_until_counted() {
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
        {"item_name":"Drill","quantity":0}]}}]}]});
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
    let snapshot = invoke(&url, &["list", "--needs-count", "--kind", "drill"], b"");
    let drill = &snapshot["items"][0];
    assert_eq!(drill["stock"]["pending"], 3);
    assert_eq!(drill["stock"]["available"], 0);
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
[ "$1 $2 $3 $4 $5 $6" = "--profile agent --env production --no-input --agent" ]
[ -z "$SHOP_TOKEN$HOME_ASSISTANT_TOKEN" ]
[ "$9" = "--json" ]
body=$(cat)
case "$7 $8" in
  'transactions list')
    case "$body" in
      *cursor-two*) echo '{"data":[{"transactions":[{"merchant_name":"Sample shop","receipt_uuids":["one","two"]}]}],"pagination":null}' ;;
      *) echo '{"data":[{"transactions":[{"merchant_name":"Example shop","receipt_uuids":["one"]},{"merchant_name":"other","receipt_uuids":["skip"]}]}],"pagination":{"next_cursor":"cursor-two"}}' ;;
    esac ;;
  'receipts search')
    echo '{"data":[{"receipts":[{"receipt_uuid":"two","transaction_uuid":"tx"}],"next_offset":null}]}' ;;
  'receipts get')
    case "$body" in
      *'"receipt_uuids":["one","two"]'*'"include_download_links":false'*)
      echo '{"data":[{"receipts":[{"receipt_uuid":"one","structured_data":{"line_items":[{"description":"Example drill","quantity":3,"total":"secret"}]}},{"receipt_uuid":"two","structured_data":{"line_items":[{"name":"Example vise","quantity":1}]}}]}]}' ;;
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
    cmd.env("SHOP_TOKEN", OP)
        .env("HOME_ASSISTANT_TOKEN", READ)
        .env("PATH", &path)
        .args(["ramp", "scan", "--merchant", "shop", "--search", "vise"]);
    let result = parse(run(&mut cmd, b""));
    assert_eq!(result["lines"].as_array().unwrap().len(), 2);
    assert!(!result.to_string().contains("secret"));
    std::fs::write(&ramp,format!("#!{}\ncat >/dev/null\necho '{{\"error\":{{\"code\":401,\"message\":\"secret\"}},\"data\":[]}}'\nexit 1\n",shell.display())).unwrap();
    let denied = run(&mut cmd, b"");
    assert!(!denied.status.success() && denied.stdout.is_empty());
    let text = String::from_utf8_lossy(&denied.stderr);
    assert!(text.contains("not signed in") && !text.contains("secret"));
}
