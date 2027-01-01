mod support;

use ha_shop::{
    api::{self, Access, Context},
    store::Store,
};
use reqwest::{
    Client, StatusCode,
    header::{CACHE_CONTROL, ETAG},
};
use serde_json::{Value, json};

#[tokio::test]
async fn roles_preconditions_content_boundaries_and_visibility() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(&temp.path().join("inventory.db"))
        .await
        .unwrap();
    let local = "127.0.0.1:0".parse().unwrap();
    assert!(api::start(local, Context::new(store.clone())).is_err());
    let bridge = "ha-bridge-credential-integration-test";
    let reader = "read-only-credential-integration-test";
    let operator = "operator-credential-integration-test";
    let context = Context::new(store)
        .with_token(operator, Access::Operator)
        .unwrap()
        .with_token(bridge, Access::Bridge)
        .unwrap()
        .with_token(reader, Access::Reader)
        .unwrap();
    assert!(
        context
            .clone()
            .with_token(reader, Access::Operator)
            .is_err()
    );
    let server = api::start(local, context).unwrap();
    let root = format!("http://{}", server.local_addr());
    let inventory = format!("{root}/v1/inventory");
    let client = Client::new();
    for path in [
        "/",
        "/assets/shop.js",
        "/assets/assembly.js",
        "/assets/catalog.js",
        "/assets/fusion.js",
        "/assets/machines.js",
        "/assets/search.js",
        "/assets/kit.js",
        "/assets/shop.css",
        "/assets/kit.css",
        "/health",
        "/openapi.json",
    ] {
        let response = client.get(format!("{root}{path}")).send().await.unwrap();
        assert!(response.status().is_success());
        let content = response.text().await.unwrap();
        assert!(!content.is_empty() && !content.contains(bridge));
    }
    for path in [
        "inventory",
        "fusion/documents",
        "fusion/documents/example",
        "summary",
        "system",
        "products/example",
        "machines",
        "machines/example/tools",
        "changes",
    ] {
        let response = client
            .get(format!("{root}/v1/{path}"))
            .bearer_auth("loopback")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 401);
    }
    let request = json!({"id":"mill","product":{"id":"mill","name":"Sample mill","kind":"machine"},"quantity":1});
    let illegal = client
        .post(&inventory)
        .bearer_auth(bridge)
        .json(&request)
        .header("x-shop-actor", "ha:test")
        .header("idempotency-key", "nomachine")
        .send()
        .await
        .unwrap();
    assert_eq!(illegal.status(), 400);
    let report = json!({"machines":[{"id":"acme","name":"Sample","available":false}]});
    let url = format!("{root}/v1/machines");
    for method in [
        reqwest::Method::POST,
        reqwest::Method::PUT,
        reqwest::Method::DELETE,
    ] {
        let response = client
            .request(method, &url)
            .bearer_auth(bridge)
            .json(&report)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 405);
    }
    let relay = format!("{root}/v1/internal/haas");
    assert_eq!(
        client
            .post(&relay)
            .bearer_auth(reader)
            .json(&report)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .post(&relay)
            .bearer_auth(bridge)
            .json(&report)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let fleet = client
        .get(&url)
        .bearer_auth(reader)
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(fleet["machines"][0]["id"], "acme");
    let request = json!({"id":"mill","product":{"id":"mill","name":"Sample end mill","kind":"end_mill"},"quantity":1});
    let add = || client.post(&inventory).bearer_auth(bridge).json(&request);
    assert_eq!(
        add()
            .header("idempotency-key", "a")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        add()
            .header("x-shop-actor", "ha:op")
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    let added = add()
        .header("x-shop-actor", "ha:op")
        .header("idempotency-key", "a")
        .send()
        .await
        .unwrap();
    assert_eq!(added.status(), 200);
    assert_eq!(added.headers()[ETAG], "\"1\"");
    assert_eq!(added.headers()[CACHE_CONTROL], "no-store");
    for path in ["preview", "check"] {
        let denied = client
            .post(format!("{root}/v1/imports/{path}"))
            .bearer_auth(reader)
            .json(&json!({"lines":[]}))
            .send()
            .await
            .unwrap();
        assert_eq!(denied.status(), 403);
    }
    let summary = client
        .get(format!("{root}/v1/summary"))
        .bearer_auth(reader)
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(summary["records"], 1);
    let events = format!("{inventory}/mill/events");
    let post = || {
        client
            .post(&events)
            .bearer_auth(bridge)
            .header("x-shop-actor", "ha:op")
            .header("idempotency-key", "b")
    };
    let invalid = post()
        .header("if-match", "\"1\"")
        .json(&json!({"change":{"action":"break","amount":10}}))
        .send()
        .await
        .unwrap();
    assert!(invalid.status().is_client_error());
    let mutating = || post().json(&json!({"change":{"action":"break"}}));
    // Even the bridge has to supply a real, current precondition for a
    // first write. Its lookup marker is not a general-purpose wildcard.
    let lookup = "x-shop-revision-source";
    assert_eq!(
        mutating()
            .header(lookup, "bridge")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::PRECONDITION_REQUIRED
    );
    assert_eq!(
        mutating()
            .header(lookup, "bridge")
            .header("if-match", "\"2\"")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::PRECONDITION_FAILED
    );
    assert_eq!(
        post()
            .header(lookup, "bridge")
            .header("if-match", "\"1\"")
            .json(&json!({"change":{"action":"discard"}}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        client
            .post(&events)
            .bearer_auth(operator)
            .header("x-shop-actor", "ha:op")
            .header("idempotency-key", "forged")
            .header(lookup, "bridge")
            .header("if-match", "\"1\"")
            .json(&json!({"change":{"action":"break"}}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        mutating().send().await.unwrap().status(),
        StatusCode::PRECONDITION_REQUIRED
    );
    assert_eq!(
        mutating()
            .header("if-match", "\"2\"")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::PRECONDITION_FAILED
    );
    assert_eq!(
        mutating()
            .header("if-match", "\"1\"")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let history = client
        .get(&events)
        .bearer_auth(reader)
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(history["events"][1]["actor"], "ha:op");
    assert_eq!(history["events"][1]["item"]["stock"]["broken"], 1);
    server.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn health_check_uses_the_configured_listener_family() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("probe.db")).await.unwrap();
    for (ip, wildcard) in [("127.0.0.1", "0.0.0.0"), ("[::1]", "[::]")] {
        let context = Context::new(store.clone())
            .with_token("probe-only-integration-test-reader", Access::Reader)
            .unwrap();
        let server = api::start(format!("{ip}:0").parse().unwrap(), context).unwrap();
        for host in [ip, wildcard] {
            let bind = format!("{host}:{}", server.local_addr().port());
            let status = std::process::Command::new(env!("CARGO_BIN_EXE_shop-server"))
                .env_clear()
                .args(["--health-check", "--bind", &bind])
                .status()
                .unwrap();
            assert!(status.success(), "health check failed for {bind}");
        }
        server.close().await.unwrap();
    }
}

#[test]
fn generated_contract_matches_the_shipped_spec() {
    let expected: Value = serde_json::from_str(include_str!("../openapi/api.json")).unwrap();
    assert_eq!(api::openapi().unwrap(), expected);
    assert_eq!(
        expected["paths"]["/v1/inventory/{id}/events"]["post"]["parameters"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[tokio::test]
async fn the_report_seen_during_pairing_must_still_be_current() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(&temp.path().join("pairing.db")).await.unwrap();
    let context = Context::new(store.clone());
    let token = "fixture-only-inventory-operator-credential";
    let server = api::start(
        "127.0.0.1:0".parse().unwrap(),
        context.with_token(token, Access::Operator).unwrap(),
    )
    .unwrap();
    let client = Client::new();
    let inventory = format!("http://{}/v1/inventory", server.local_addr());
    let added=client.post(&inventory).bearer_auth(token).header("idempotency-key","add")
        .json(&json!({"id":"bit","product":{"id":"bit","name":"Spot drill","kind":"spot_drill"},"quantity":1}))
        .send().await.unwrap();
    assert_eq!(added.status(), 200);
    let report = |kind: &str, pocket: i32, available: bool| {
        serde_json::from_value(json!({"machines":[
        {"id":"mill","name":"Mill","available":available,"last_seen":support::last_seen(),"tools":{"table_kind":"mill","raw_slot_count":1,"unassigned_tool_count":0,
            "tools":[{"tool_id":"4","state":if pocket==0 {"active"} else {"in_pocket"},"pocket":pocket,"tool_type":kind}]}}
    ]})).unwrap()
    };
    let source = store.directory();
    source
        .from_bridge(report("Spot drill", 3, true))
        .await
        .unwrap();
    let change = |action: &str| {
        client
            .post(format!("{inventory}/bit/events"))
            .bearer_auth(token)
            .header("idempotency-key", "pair")
            .header("if-match", "\"1\"")
            .json(
                &json!({"change":{"action":action,"mount":{"machine_id":"mill","slot":"T4"}},
            "expected_tool":{"tool_type":"Spot drill"}}),
            )
    };
    for next in [report("Tap", 3, true), report("Spot drill", 3, false)] {
        source.from_bridge(next).await.unwrap();
        for mode in ["install", "already_installed"] {
            assert_eq!(change(mode).send().await.unwrap().status(), 409);
        }
    }
    assert_eq!(store.summary().await.unwrap().mounted, 0);
    source
        .from_bridge(report("Spot drill", 0, true))
        .await
        .unwrap();
    let success = change("already_installed").send().await.unwrap();
    assert_eq!(success.status(), 200);
    let saved = success.json::<Value>().await.unwrap();
    assert_eq!(saved["stock"]["available"], 1);
    assert_eq!(saved["mounts"][0]["paired_type"], "Spot drill");
    source.from_bridge(report("Tap", 3, true)).await.unwrap();
    assert_eq!(
        change("already_installed")
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap(),
        saved
    );
    assert_eq!(change("install").send().await.unwrap().status(), 409);
    assert!(
        store
            .tools("mill")
            .await
            .unwrap()
            .needs_review
            .contains("T4")
    );
    server.close().await.unwrap();
}

#[tokio::test]
async fn catalog_auth_quota_digest_repair_and_historical_retention() {
    use std::{fs, time::SystemTime};
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("inventory.db");
    let asset_dir = temp.path().join("inventory.db.assets");
    let bytes = b"%PDF-1.7\n% catalog test\n%%EOF\n";
    let digest = ha_shop::digest(bytes);
    let limit = bytes.len() as u64;
    let store = Store::open_with_budget(&db, limit).await.unwrap();
    let operator = "test-catalog-operator-example-token";
    let bridge = "test-catalog-bridge-example-token-only";
    let reader = "test-catalog-reader-example-token-only";
    let context = Context::new(store.clone())
        .with_token(operator, Access::Operator)
        .unwrap()
        .with_token(reader, Access::Reader)
        .unwrap()
        .with_token(bridge, Access::Bridge)
        .unwrap();
    let server = api::start("127.0.0.1:0".parse().unwrap(), context).unwrap();
    let root = format!("http://{}/v1", server.local_addr());
    let client = Client::new();
    let upload = |hash: &str, token: &str, data: &[u8]| {
        client
            .put(format!("{root}/assets/{hash}"))
            .bearer_auth(token)
            .header("Content-Type", "application/octet-stream")
            .header("Idempotency-Key", hash)
            .body(data.to_owned())
    };
    let get = || {
        client
            .get(format!("{root}/assets/{digest}"))
            .bearer_auth(reader)
    };
    for (token, code) in [("wrong", 401), (reader, 403), (bridge, 403)] {
        assert_eq!(
            upload(&digest, token, bytes).send().await.unwrap().status(),
            code
        );
    }
    for (hash, data, code) in [
        ("bad".into(), bytes.as_slice(), 400),
        (ha_shop::digest("wrong"), bytes.as_slice(), 400),
        (ha_shop::digest("<html>"), b"<html>".as_slice(), 400),
        (ha_shop::digest("oversize"), &[1; 100], 413),
    ] {
        assert_eq!(
            upload(&hash, operator, data).send().await.unwrap().status(),
            code
        );
    }
    assert_eq!(fs::read_dir(&asset_dir).unwrap().count(), 0);
    let (a, b) = tokio::join!(
        upload(&digest, operator, bytes).send(),
        upload(&digest, operator, bytes).send()
    );
    assert_eq!(a.unwrap().status(), 200);
    assert_eq!(b.unwrap().status(), 200);
    assert_eq!(fs::read_dir(&asset_dir).unwrap().count(), 1);
    assert_eq!(get().send().await.unwrap().status(), 404);
    assert_eq!(
        get()
            .header("If-None-Match", "*")
            .send()
            .await
            .unwrap()
            .status(),
        404,
        "staged data is private even on a conditional request"
    );
    assert_eq!(
        upload(&ha_shop::digest("%PDF-new"), operator, b"%PDF-new")
            .send()
            .await
            .unwrap()
            .status(),
        413
    );
    let product = json!({"id":"vise","name":"Sample","part_number":"V1","kind":"vise"});
    let create = json!({"id":"box","quantity":1,"product":product});
    assert_eq!(
        client
            .post(format!("{root}/inventory"))
            .bearer_auth(operator)
            .header("Idempotency-Key", "seed")
            .json(&create)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let mut sheet = json!({
        "product":product,"sources":[{"authority":"manufacturer","part_number":"V1","title":"Vise",
        "url":"https://example.com/fixture","retrieved_at":"2026-02-02T00:00:00Z"}],
        "files":[{"label":"Drawing","name":"drawing.pdf","scope":"part","source":0,
            "file":{"sha256":digest,"bytes":limit,"format":"pdf"}}]
    });
    let publish = |key: &str, rev: &str| {
        client
            .put(format!("{root}/products/vise/catalog"))
            .bearer_auth(operator)
            .header("Idempotency-Key", key)
            .header("If-Match", rev)
    };
    assert_eq!(
        publish("bad", "\"1\"")
            .json(&sheet)
            .send()
            .await
            .unwrap()
            .status(),
        412
    );
    assert_eq!(get().send().await.unwrap().status(), 404);
    assert_eq!(
        publish("initial", "\"0\"")
            .json(&sheet)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    sheet["files"] = json!([]);
    assert_eq!(
        publish("withdraw", "\"1\"")
            .json(&sheet)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let file = asset_dir.join(&digest);
    let mut damaged = bytes.to_vec();
    damaged[11] = 0;
    fs::write(&file, damaged).unwrap();
    assert_eq!(get().send().await.unwrap().status(), 409);
    assert_eq!(
        get()
            .header("If-None-Match", "*")
            .send()
            .await
            .unwrap()
            .status(),
        409,
        "a checksum failure must never look like a cache hit"
    );
    assert_eq!(
        upload(&digest, operator, bytes)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        get().send().await.unwrap().bytes().await.unwrap().as_ref(),
        bytes
    );
    let etag = format!("\"{digest}\"");
    let response = get()
        .header("Accept-Encoding", "identity")
        .send()
        .await
        .unwrap();
    assert_eq!(
        response.headers().get(ETAG).and_then(|h| h.to_str().ok()),
        Some(etag.as_str())
    );
    assert_eq!(response.headers()["accept-ranges"], "bytes");
    for validator in [
        "*".to_string(),
        etag.clone(),
        format!("\"other\", W/{etag}"),
    ] {
        let cached = get()
            .header("If-None-Match", validator)
            .header("Range", "bytes=2-4")
            .send()
            .await
            .unwrap();
        assert_eq!(cached.status(), 304);
        assert_eq!(cached.headers()[ETAG], etag);
        assert_eq!(cached.headers()[CACHE_CONTROL], "no-store");
        assert!(cached.bytes().await.unwrap().is_empty());
    }
    for (range, start, end) in [
        ("bytes=0-0", 0, 1),
        ("bytes=4-11", 4, 12),
        ("bytes=5-", 5, bytes.len()),
        ("bytes=-4", bytes.len() - 4, bytes.len()),
        ("bytes=13-9999", 13, bytes.len()),
    ] {
        let partial = get()
            .header("Accept-Encoding", "gzip")
            .header("Range", range)
            .header("If-Range", &etag)
            .send()
            .await
            .unwrap();
        assert_eq!(partial.status(), 206);
        assert_eq!(
            partial.headers()["content-range"],
            format!("bytes {start}-{}/{}", end - 1, bytes.len())
        );
        assert_eq!(partial.content_length(), Some((end - start) as u64));
        assert!(!partial.headers().contains_key("content-encoding"));
        assert_eq!(partial.bytes().await.unwrap().as_ref(), &bytes[start..end]);
    }
    for range in ["bytes=9000-", "bytes=-0"] {
        let invalid = get().header("Range", range).send().await.unwrap();
        assert_eq!(invalid.status(), 416);
        assert_eq!(
            invalid.headers()["content-range"],
            format!("bytes */{limit}")
        );
    }
    for (key, value) in [
        ("If-Range", "\"elsewhere\""),
        ("Range", "bytes=0-2,8-9"),
        ("Range", "pages=1-2"),
    ] {
        let mut req = get();
        if key == "If-Range" {
            req = req.header("Range", "bytes=0-1");
        }
        let full = req.header(key, value).send().await.unwrap();
        assert_eq!(full.status(), 200);
        assert_eq!(full.bytes().await.unwrap().as_ref(), bytes);
    }
    assert_eq!(
        client
            .get(format!("{root}/assets/{digest}"))
            .header("If-None-Match", &etag)
            .header("Range", "bytes=0-1")
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    server.close().await.unwrap();
    store.close().await;
    let expired = asset_dir.join(ha_shop::digest("orphan"));
    let recent = asset_dir.join(ha_shop::digest("recent"));
    fs::write(&expired, b"staged").unwrap();
    fs::write(&recent, b"staged").unwrap();
    for path in [&expired, &file] {
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH)
            .unwrap();
    }
    let other = Store::open(&temp.path().join("other.db")).await.unwrap();
    other.close().await;
    assert!(expired.exists());
    let reopened = Store::open_with_budget(&db, limit).await.unwrap();
    assert!(!expired.exists() && recent.exists());
    assert!(reopened.download(&digest).await.is_ok());
    assert_eq!(
        reopened
            .catalog_changes(0, 100)
            .await
            .unwrap()
            .entries
            .len(),
        2
    );
    reopened.close().await;
}
