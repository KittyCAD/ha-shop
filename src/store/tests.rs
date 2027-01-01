use super::*;
use crate::{
    model::{Details, Geometry, Kind, Mount},
    ramp::RampLine,
};
use sqlx::{QueryBuilder, Row, Sqlite};
use tempfile::TempDir;

async fn setup() -> (TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("shop.db")).await.unwrap();
    (dir, store)
}
fn write(key: &str) -> Write<'_> {
    Write {
        actor: "operator",
        key,
    }
}
fn stock(id: &str, kind: Kind, n: u32) -> CreateItem {
    CreateItem {
        id: id.into(),
        product: Product {
            id: id.into(),
            name: format!("Sample {id}"),
            kind,
            manufacturer: Some("Acme".into()),
            part_number: Some(id.into()),
            description: None,
            geometry: Geometry::default(),
            image_url: None,
            manual_url: None,
            step_url: None,
            reorder_url: None,
        },
        details: Details::default(),
        quantity: n,
    }
}
fn change(action: Action) -> RecordEvent {
    RecordEvent {
        change: action,
        note: None,
        expected_tool: None,
    }
}
async fn act(store: &Store, item: &Item, key: &str, action: Action) -> Result<Item, Error> {
    store
        .record(write(key), &item.id, item.revision, &change(action))
        .await
}
async fn create(store: &Store, id: &str, kind: Kind, n: u32) -> Item {
    store.create(write(id), &stock(id, kind, n)).await.unwrap()
}
fn position(machine: &str, slot: &str) -> Mount {
    Mount {
        machine_id: machine.into(),
        slot: slot.into(),
    }
}
fn install(machine: &str, slot: &str) -> Action {
    Action::Install {
        mount: position(machine, slot).into(),
    }
}
fn broken() -> Action {
    Action::Break { mount: None }
}
fn line(index: u32) -> RampLine {
    RampLine {
        source_key: crate::digest(index.to_string()),
        name: "Spot drill".into(),
        kind: Kind::SpotDrill,
        manufacturer: Some("Acme".into()),
        part_number: Some("SP-05".into()),
        quantity: Some(5),
        item_id: None,
        source: None,
        resolution: None,
    }
}

#[tokio::test]
async fn break_in_spindle_preserves_holder_and_spares_even_when_another_machine_is_down() {
    let (_dir, store) = setup().await;
    store.directory().from_bridge(serde_json::from_value(serde_json::json!({"machines":[
        {"id":"mill","name":"Mill","available":true,"last_seen":crate::support::last_seen(),"tools":{"table_kind":"mill","raw_slot_count":1,"unassigned_tool_count":0,"tools":[{"tool_id":"7","pocket":0,"state":"active","tool_type":"drill"}]}},
        {"id":"lathe","name":"Lathe","available":false}
    ]})).unwrap()).await.unwrap();
    let drill = create(&store, "drill", Kind::Drill, 3).await;
    let holder = create(&store, "holder", Kind::Holder, 1).await;
    let drill = act(&store, &drill, "slot1", install("mill", "t07"))
        .await
        .unwrap();
    let drill = act(&store, &drill, "slot2", install("lathe", "t08"))
        .await
        .unwrap();
    let holder = act(&store, &holder, "hold", install("mill", "T07"))
        .await
        .unwrap();
    let other = create(&store, "other", Kind::EndMill, 1).await;
    assert!(matches!(
        act(&store, &other, "busy", install("mill", "7")).await,
        Err(Conflict(_))
    ));
    assert!(matches!(
        act(&store, &drill, "duplicate", install("mill", "T07")).await,
        Err(Conflict(_))
    ));
    assert_eq!(store.get("other").await.unwrap(), other);
    assert!(matches!(
        act(&store, &other, "unknown", install("unknown", "T16")).await,
        Err(Conflict(_))
    ));
    assert_eq!(drill.mounts[1].paired_type.as_deref(), Some("drill"));
    let failure = Action::Break {
        mount: Some(position("mill", "T07").into()),
    };
    let changed = act(&store, &drill, "failure", failure.clone())
        .await
        .unwrap();
    let event = store
        .changes(Some("drill"), 0, 10)
        .await
        .unwrap()
        .events
        .pop()
        .unwrap();
    assert_eq!(changed.stock.available, 1);
    assert_eq!(changed.stock.broken, 1);
    assert_eq!(changed.mounts.len(), 1);
    assert_eq!(changed.mounts[0].position, position("lathe", "T8"));
    assert_eq!(store.tools("mill").await.unwrap().paired, vec![holder]);
    assert_eq!(event.action, "broken");
    assert_eq!(
        act(&store, &drill, "failure", failure).await.unwrap(),
        changed
    );
    let replacement = act(&store, &other, "busy", install("mill", "7"))
        .await
        .unwrap();
    let undo = Action::Undo {
        sequence: event.sequence,
    };
    assert!(matches!(
        act(&store, &changed, "undo", undo.clone()).await,
        Err(Conflict(_))
    ));
    act(
        &store,
        &replacement,
        "out",
        Action::Remove {
            mount: position("mill", "T07").into(),
        },
    )
    .await
    .unwrap();
    let restored = act(&store, &changed, "undo", undo).await.unwrap();
    assert_eq!(restored.mounts, drill.mounts);
    assert_eq!(restored.stock, drill.stock);
    assert_eq!(restored.revision, drill.revision + 2);
    assert_eq!(store.summary().await.unwrap().mounted, 3);
}

#[tokio::test]
async fn machine_only_install_is_one_debit_and_cannot_claim_a_live_tool() {
    let (_dir, store) = setup().await;
    store
        .directory()
        .from_bridge(
            serde_json::from_value(serde_json::json!({"machines":[
                {"id":"mill","name":"Mill","available":false}
            ]}))
            .unwrap(),
        )
        .await
        .unwrap();
    let item = create(&store, "drill", Kind::Drill, 3).await;
    let machine = |id: &str| model::Location {
        machine_id: id.into(),
        slot: None,
    };
    let install_one = Action::Install {
        mount: machine("mill"),
    };
    let mut live = change(install_one.clone());
    live.expected_tool = Some(model::ExpectedTool { tool_type: None });
    assert!(matches!(
        store
            .record(write("live"), &item.id, item.revision, &live)
            .await,
        Err(Invalid(_))
    ));
    assert!(
        act(
            &store,
            &item,
            "unknown",
            Action::Install {
                mount: machine("gone")
            }
        )
        .await
        .is_err()
    );
    assert_eq!(store.get("drill").await.unwrap(), item);
    let pending = act(&store, &item, "install", install_one.clone())
        .await
        .unwrap();
    assert_eq!(pending.stock.available, 2);
    for duplicate in [install_one, install("mill", "T4"), already("mill", None)] {
        assert!(matches!(
            act(&store, &pending, "duplicate", duplicate).await,
            Err(Conflict(_))
        ));
    }
    let holder = create(&store, "holder", Kind::Holder, 1).await;
    let holder = act(&store, &holder, "fit-holder", install("mill", "T4"))
        .await
        .unwrap();
    let cutter = create(&store, "other", Kind::EndMill, 1).await;
    let cutter = act(&store, &cutter, "occupy", install("mill", "T4"))
        .await
        .unwrap();
    let locate = Action::AssignSlot {
        mount: position("mill", "T4"),
    };
    assert!(matches!(
        act(&store, &pending, "assign", locate.clone()).await,
        Err(Conflict(_))
    ));
    assert_eq!(store.get("drill").await.unwrap(), pending);
    act(
        &store,
        &cutter,
        "return",
        Action::Remove {
            mount: position("mill", "T4").into(),
        },
    )
    .await
    .unwrap();
    let located = act(&store, &pending, "assign", locate).await.unwrap();
    assert_eq!(located.stock, pending.stock);
    assert!(located.unslotted.is_empty());
    let back = act(
        &store,
        &located,
        "back",
        Action::Remove {
            mount: position("mill", "T4").into(),
        },
    )
    .await
    .unwrap();
    assert_eq!(back.stock, item.stock);
    assert_eq!(store.get("holder").await.unwrap(), holder);
}

#[tokio::test]
async fn replacement_is_atomic_replayable_and_reversible_without_repairing_a_slot() {
    let (_dir, store) = setup().await;
    let report = |kind: &str| {
        serde_json::from_value(serde_json::json!({"machines":[
            {"id":"mill","name":"Mill","available":true,"last_seen":crate::support::last_seen(),
             "tools":{"table_kind":"mill","raw_slot_count":1,"unassigned_tool_count":0,
                "tools":[{"tool_id":"4","pocket":0,"state":"active","tool_type":kind}]}}
        ]}))
        .unwrap()
    };
    store
        .directory()
        .from_bridge(report("Drill"))
        .await
        .unwrap();
    let drill = create(&store, "bit", Kind::Drill, 2).await;
    let holder = create(&store, "holder", Kind::Holder, 1).await;
    let holder = act(&store, &holder, "fit", install("mill", "T4"))
        .await
        .unwrap();
    let fitted = act(&store, &drill, "load", install("mill", "T4"))
        .await
        .unwrap();
    let swap = Action::ReplaceBroken {
        mount: position("mill", "04").into(),
    };
    let mut request = change(swap.clone());
    request.expected_tool = Some(model::ExpectedTool {
        tool_type: Some("Drill".into()),
    });
    let replace = || store.record(write("swap"), "bit", fitted.revision, &request);
    store.directory().from_bridge(report("Tap")).await.unwrap();
    assert!(matches!(replace().await, Err(Conflict(_))));
    assert!(matches!(
        act(&store, &fitted, "blind", swap.clone()).await,
        Err(Conflict(_))
    ));
    assert_eq!(store.get("bit").await.unwrap(), fitted);
    store
        .directory()
        .from_bridge(report("Drill"))
        .await
        .unwrap();
    let swapped = replace().await.unwrap();
    assert_eq!(replace().await.unwrap(), swapped);
    assert!(matches!(
        act(&store, &swapped, "again", swap).await,
        Err(Conflict(_))
    ));
    assert_eq!(swapped.stock.available, 0);
    assert_eq!(swapped.stock.broken, 1);
    assert_eq!(swapped.mounts, fitted.mounts);
    assert_eq!(store.get("holder").await.unwrap(), holder);
    let history = store.changes(Some("bit"), 0, 20).await.unwrap();
    assert_eq!(history.events.len(), 3);
    let restored = act(
        &store,
        &swapped,
        "undo",
        Action::Undo {
            sequence: history.next_cursor,
        },
    )
    .await
    .unwrap();
    assert_eq!(restored.stock, fitted.stock);
    assert_eq!(restored.mounts, fitted.mounts);
}

#[tokio::test]
async fn concurrent_operators_only_decrement_once_and_durable_retries_replay_the_answer() {
    let (dir, store) = setup().await;
    let stock = create(&store, "stock", Kind::Drill, 1).await;
    let (a, b) = tokio::join!(
        act(&store, &stock, "a", broken()),
        act(&store, &stock, "b", broken())
    );
    let (saved, key) = match (a, b) {
        (Ok(item), Err(Revision)) => (item, "a"),
        (Err(Revision), Ok(item)) => (item, "b"),
        result => panic!("{result:?}"),
    };
    assert_eq!(saved.stock.broken, 1);
    assert!(matches!(
        act(&store, &saved, key, Action::Repair).await,
        Err(Conflict(_))
    ));
    assert!(matches!(
        act(&store, &saved, "again", broken()).await,
        Err(Conflict(_))
    ));
    let repaired = act(&store, &saved, "repair", Action::Repair).await.unwrap();
    let last = store.changes(None, 0, 2).await.unwrap();
    assert!(last.has_more);
    assert_eq!(last.next_cursor, 2);
    assert!(matches!(
        act(&store, &repaired, "stale", Action::Undo { sequence: 2 }).await,
        Err(Conflict(_))
    ));
    store.close().await;
    let reopened = Store::open(&dir.path().join("shop.db")).await.unwrap();
    assert_eq!(act(&reopened, &stock, key, broken()).await.unwrap(), saved);
    assert_eq!(reopened.get("stock").await.unwrap(), repaired);
    let delta = reopened.changes(None, last.next_cursor, 5).await.unwrap();
    assert_eq!(delta.events.len(), 1);
    assert_eq!(delta.events[0].item, repaired);
    assert!(!delta.has_more);
}

#[tokio::test]
async fn shared_products_invalidate_every_stock_revision_and_keep_location_and_counts() {
    let (_dir, store) = setup().await;
    let mut first = stock("v", Kind::Vise, 1);
    first.details.minimum = Some(2);
    let a = store.create(write("a"), &first).await.unwrap();
    first.id = "b".into();
    first.details.location = Some("Drawer 3".into());
    let b = store.create(write("b"), &first).await.unwrap();
    let cursor = store.snapshot(&Filter::default()).await.unwrap().cursor;
    let mut spec = a.product.clone();
    spec.geometry.jaw_width_mm = Some(77.);
    store.revise(write("edit"), &a.id, 1, &spec).await.unwrap();
    assert_eq!(store.product("v").await.unwrap(), spec);
    assert!(matches!(
        act(&store, &b, "stale", Action::Repair).await,
        Err(Revision)
    ));
    let delta = store.changes(None, cursor, 100).await.unwrap();
    assert_eq!(delta.events.len(), 2);
    assert!(
        delta
            .events
            .iter()
            .all(|e| e.action == "revised" && e.item.product == spec)
    );
    let rows = store
        .snapshot(&Filter {
            search: Some("drawer".into()),
            ..Filter::default()
        })
        .await
        .unwrap();
    assert_eq!(rows.items.len(), 1);
    let flagged = act(&store, &rows.items[0], "order", Action::Reorder)
        .await
        .unwrap();
    assert_eq!(store.summary().await.unwrap().reorder_requests, 1);
    let retired = act(&store, &flagged, "close", Action::Retire)
        .await
        .unwrap();
    assert_eq!(store.summary().await.unwrap().records, 1);
    assert!(matches!(
        act(&store, &retired, "blocked", broken()).await,
        Err(Conflict(_))
    ));
    let restored = act(&store, &retired, "back", Action::Restore)
        .await
        .unwrap();
    act(&store, &restored, "done", Action::Resolve)
        .await
        .unwrap();
    assert_eq!(store.summary().await.unwrap().reorder_requests, 0);
    assert_eq!(store.summary().await.unwrap().low_stock, 2);
}

#[tokio::test]
async fn preview_is_pure_and_review_is_bound_to_lines_matches_and_revisions() {
    let (_dir, store) = setup().await;
    let mut second = line(2);
    second.manufacturer = Some("ACME".into());
    second.quantity = None;
    let batch = RampBatch {
        lines: vec![line(1), second, line(1)],
    };
    let result = store.preview(&batch).await.unwrap();
    assert_eq!(
        result.lines.iter().map(|l| l.decision).collect::<Vec<_>>(),
        [Decision::New, Decision::Match, Decision::Duplicate]
    );
    assert_eq!(store.snapshot(&Filter::default()).await.unwrap().cursor, 0);
    let mut apply = Apply {
        batch,
        review: result.review.clone(),
    };
    apply.batch.lines[0].quantity = Some(9);
    assert!(matches!(
        store.import(write("import"), &apply).await,
        Err(Conflict(_))
    ));
    assert_eq!(store.summary().await.unwrap().records, 0);
    apply.batch.lines[0].quantity = Some(5);
    let saved = store.import(write("import"), &apply).await.unwrap();
    assert_eq!(
        store.import(write("import"), &apply).await.unwrap().review,
        saved.review
    );
    let duplicate = store.preview(&apply.batch).await.unwrap();
    assert!(
        duplicate
            .lines
            .iter()
            .all(|l| l.decision == Decision::Duplicate)
    );
    let item = store.get(&saved.lines[0].item_id).await.unwrap();
    // A known quantity can be used even with another missing line.
    assert_eq!(item.stock.available, 5);
    assert_eq!(item.stock.pending, 0);
    assert!(item.stock.needs_count);
    assert!(matches!(
        act(&store, &item, "reverse", Action::Undo { sequence: 2 }).await,
        Err(Conflict(_))
    ));
    let next = RampBatch {
        lines: vec![line(3)],
    };
    let review = store.preview(&next).await.unwrap().review;
    let counted = act(&store, &item, "confirm", Action::Count { quantity: 2 })
        .await
        .unwrap();
    assert!(matches!(
        store
            .import(
                write("changed"),
                &Apply {
                    batch: next,
                    review
                }
            )
            .await,
        Err(Conflict(_))
    ));
    assert_eq!(counted.stock.available, 2);
    assert!(!counted.stock.needs_count);
    assert_eq!(counted.stock.pending, 0);
    let mut conflict = line(1);
    conflict.quantity = Some(1);
    let next = RampBatch {
        lines: vec![line(3), conflict],
    };
    let result = store.preview(&next).await.unwrap();
    assert_eq!(result.lines[1].decision, Decision::Conflict);
    assert!(matches!(
        store
            .import(
                write("conflict"),
                &Apply {
                    batch: next,
                    review: result.review
                }
            )
            .await,
        Err(Conflict(_))
    ));
    assert_eq!(store.get(&item.id).await.unwrap(), counted);
}
#[tokio::test]
async fn reviewed_invoices_add_once_even_after_a_correction_and_missing_quantity() {
    let (_dir, store) = setup().await;
    let mut unknown = line(1);
    unknown.quantity = None;
    let batch = RampBatch {
        lines: vec![unknown, line(2), line(2)],
    };
    let preview = store.preview(&batch).await.unwrap();
    let id = &preview.lines[0].item_id;
    // A pending-only preview from the previous release didn't authorize crediting stock.
    let prior = crate::digest(serde_json::to_vec(&(&batch, &preview.lines, [1, 1])).unwrap());
    let mut request = Apply {
        batch,
        review: prior,
    };
    assert!(matches!(
        store.import(write("legacy"), &request).await,
        Err(Conflict(_))
    ));
    assert_eq!(store.summary().await.unwrap().records, 0);
    request.review = preview.review;
    store.import(write("intake"), &request).await.unwrap();
    let item = store.get(id).await.unwrap();
    assert!(item.stock.needs_count);
    assert_eq!(item.stock.available, 5);
    let corrected = act(&store, &item, "count", Action::Count { quantity: 3 })
        .await
        .unwrap();
    store.import(write("intake"), &request).await.unwrap();
    assert_eq!(store.get(id).await.unwrap(), corrected);
    request.batch.lines.push(line(3));
    request.review = store.preview(&request.batch).await.unwrap().review;
    store.import(write("later"), &request).await.unwrap();
    let result = store.get(id).await.unwrap();
    assert_eq!(result.stock.available, 8);
    assert_eq!(result.stock.pending, 0);
    assert!(!result.stock.needs_count);
    assert_eq!(result.revision, corrected.revision + 1);
}

#[tokio::test]
async fn explicit_bin_can_resolve_ambiguity_but_cannot_change_the_purchased_product() {
    let (_dir, store) = setup().await;
    let wrong = create(&store, "vise", Kind::Vise, 1).await;
    let drill = create(&store, "drill", Kind::SpotDrill, 2).await;
    let mut line = line(7);
    for (key, maker, part, dest) in [
        ("wrong-number-only", None, Some("SP-06"), "drill"),
        ("wrong-maker-only", Some("Other"), None, "drill"),
        ("wrong-kind", Some("Acme"), None, "vise"),
        ("wrong-sku", Some("Acme"), Some("new"), "drill"),
        ("other-product", Some("Acme"), Some("vise"), "drill"),
    ] {
        line.item_id = Some(dest.into());
        line.manufacturer = maker.map(str::to_owned);
        line.part_number = part.map(str::to_owned);
        let batch = RampBatch {
            lines: vec![line.clone()],
        };
        let preview = store.preview(&batch).await.unwrap();
        assert_eq!(preview.lines[0].decision, Decision::Conflict);
        let apply = Apply {
            batch,
            review: preview.review,
        };
        assert!(matches!(
            store.import(write(key), &apply).await,
            Err(Conflict(_))
        ));
    }
    assert_eq!(store.get("vise").await.unwrap(), wrong);
    assert_eq!(store.get("drill").await.unwrap(), drill);
    line.manufacturer = Some(" ACME ".into());
    line.part_number = Some(" Drill ".into());
    let batch = RampBatch { lines: vec![line] };
    let preview = store.preview(&batch).await.unwrap();
    assert_eq!(preview.lines[0].decision, Decision::Match);
    store
        .import(
            write("correct"),
            &Apply {
                batch,
                review: preview.review,
            },
        )
        .await
        .unwrap();
    assert_eq!(store.get("drill").await.unwrap().stock.available, 7);
}

#[tokio::test]
async fn do_not_guess_which_bin_matches_a_receipt() {
    let (_dir, store) = setup().await;
    let mut bin = stock("A", Kind::SpotDrill, 1);
    bin.product.part_number = Some("SP-05".into());
    store.create(write("a"), &bin).await.unwrap();
    bin.id = "B".into();
    store.create(write("b"), &bin).await.unwrap();
    let mut batch = RampBatch {
        lines: vec![line(7)],
    };
    assert_eq!(
        store.preview(&batch).await.unwrap().lines[0].decision,
        Decision::Conflict
    );
    batch.lines[0].item_id = Some("B".into());
    let reviewed = store.preview(&batch).await.unwrap();
    assert_eq!(reviewed.lines[0].decision, Decision::Match);
    store
        .import(
            write("intake"),
            &Apply {
                batch,
                review: reviewed.review,
            },
        )
        .await
        .unwrap();
    assert_eq!(store.get("A").await.unwrap().stock.available, 1);
    assert_eq!(store.get("B").await.unwrap().stock.available, 6);
    assert_eq!(store.summary().await.unwrap().available, 7);
}

#[tokio::test]
async fn malformed_and_unsafe_inputs_do_not_create_stock() {
    let (_dir, store) = setup().await;
    let mut item = stock("bad", Kind::Drill, 2);
    item.details.serial = Some("SN0001".into());
    assert!(matches!(
        store.create(write("a"), &item).await,
        Err(Invalid(_))
    ));
    item.quantity = 1;
    item.product.image_url = Some("https://example.invalid/p?key=no".into());
    assert!(matches!(
        store.create(write("a"), &item).await,
        Err(Invalid(_))
    ));
    item.product.image_url = None;
    item.product.geometry.verified = true;
    assert!(matches!(
        store.create(write("a"), &item).await,
        Err(Invalid(_))
    ));
    item.product.geometry.verified = false;
    item.product.geometry.diameter_mm = Some(-2.);
    assert!(matches!(
        store.create(write("a"), &item).await,
        Err(Invalid(_))
    ));
    assert_eq!(store.summary().await.unwrap().records, 0);
}

// Exercise actual prepared statements after ANALYZE. Full stock snapshots are
// deliberately ordered scans; item lookups, histories and replay must use keys.
#[tokio::test]
async fn query_plans_on_representative_inventory() {
    let (_dir, store) = setup().await;
    let mut db = store.0.acquire().await.unwrap();
    sqlx::raw_sql("
        BEGIN;
        WITH RECURSIVE series(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM series WHERE n<2000)
          INSERT INTO products SELECT 'p'||n,'part'||n,json_object('name','Tool '||n) FROM series;
        INSERT INTO inventory SELECT 'a'||id,id,1,json_object('available',4,'retired',0,'needs_count',1) FROM products;
        INSERT INTO inventory SELECT 'b'||id,id,1,json_object('available',2,'retired',0,'needs_count',0) FROM products;
        INSERT INTO mounts SELECT 'ap'||(1+rowid%10),'T'||rowid,'cutter', 'bp'||rowid,'drill' FROM products WHERE rowid<=300;
        INSERT INTO unslotted SELECT 'ap'||(1+rowid%10),'ap'||rowid FROM products WHERE rowid<=100;
        WITH RECURSIVE history(n) AS(VALUES(1) UNION ALL SELECT n+1 FROM history WHERE n<10)
          INSERT INTO events(item_id,actor,action,snapshot) SELECT i.id,'test','received',i.state FROM inventory i, history;
        INSERT INTO ramp_lines SELECT 'line'||id,'v',id FROM inventory;
        INSERT INTO ramp_sources SELECT source_key,source_key,'doc'||(rowid/5),rowid%5,
          'charge'||(rowid/10),'entry'||(rowid%5),'scan'||rowid FROM ramp_lines;
        INSERT INTO operations SELECT 'operator',id,'v',state FROM inventory;
        WITH RECURSIVE versions(n) AS(VALUES(1) UNION ALL SELECT n+1 FROM versions WHERE n<5)
          INSERT INTO catalog_revisions(product_id,revision,actor,sheet)
          SELECT p.id,n,'test',json_object('product',json(p.spec),'profile',json('{}')) FROM products p, versions;
        INSERT INTO catalog_blobs SELECT printf('%064x',rowid),1024,'pdf' FROM products;
        WITH RECURSIVE versions(n) AS(VALUES(1) UNION ALL SELECT n+1 FROM versions WHERE n<4)
          INSERT INTO fusion_documents(document,version,version_id,actor,summary,body)
          SELECT p.id,n,'version-'||n,'test','{}',p.spec FROM products p,versions;
        INSERT INTO fusion_heads SELECT document,sequence FROM fusion_documents WHERE version=4;
        WITH RECURSIVE parts(n) AS(VALUES(1) UNION ALL SELECT n+1 FROM parts WHERE n<12)
          INSERT INTO fusion_uses SELECT sequence,'c'||((sequence+n)%500),'{}' FROM fusion_heads,parts;
        WITH RECURSIVE revisions(n) AS(VALUES(1) UNION ALL SELECT n+1 FROM revisions WHERE n<5)
          INSERT INTO fusion_decisions(component,revision,actor,choice)
          SELECT 'c'||(p.rowid-1),n,'test','{}' FROM products p,revisions WHERE p.rowid<=500;
        COMMIT;
        ANALYZE;").execute(&mut *db).await.unwrap();
    let rows = sqlx::query(catalog::PROFILES)
        .fetch_all(&mut *db)
        .await
        .unwrap();
    assert_eq!(rows.len(), 2000);
    assert!(rows.iter().all(|row| row.get::<i64, _>("available") == 6
        && row.get::<bool, _>("needs_count")
        && row.get::<i64, _>("revision") == 5));
    for (name, sql, expected) in [
        ("item", SINGLE, "SEARCH i "),
        ("snapshot", ALL, "SCAN i "),
        ("placements", MOUNTED, "SEARCH mounts USING PRIMARY KEY"),
        ("item history", HISTORY, "item_events"),
        ("global feed", FEED, "INTEGER PRIMARY KEY"),
        ("undo", LAST_TWO, "item_events"),
        ("receipt", FIND_LINE, "sqlite_autoindex_ramp_lines"),
        (
            "late charge",
            provenance::ATTACH_PURCHASE,
            "sqlite_autoindex_ramp_sources",
        ),
        (
            "reordered",
            provenance::SAME_RECEIPT,
            "ramp_receipt_identity",
        ),
        (
            "charge",
            provenance::SAME_PURCHASE,
            "ramp_purchase_identity",
        ),
        (
            "another attachment",
            provenance::OTHER_ATTACHMENT,
            "ramp_purchase_identity",
        ),
        ("provenance", provenance::SAVE_SOURCE, ""),
        ("retry", REPLAY, "PRIMARY KEY"),
        ("product", FIND_PRODUCT, "sqlite_autoindex_products"),
        ("part", FIND_PART, "sqlite_autoindex_products"),
        ("bins", STOCK_IDS, "product_stock"),
        ("current cursor", CURSOR, "SEARCH events"),
        ("edit", EDIT_PRODUCT, "sqlite_autoindex_products"),
        ("update", UPDATE_STOCK, "sqlite_autoindex_inventory"),
        ("unmount", UNMOUNT, "PRIMARY KEY"),
        ("locate later", ADD_UNSLOTTED, ""),
        ("located", DELETE_UNSLOTTED, "PRIMARY KEY"),
        ("serial", SAME_SERIAL, "product_stock"),
        ("health", READY, "SCAN inventory"),
        ("save", SAVE_REPLAY, ""),
        ("new product", ADD_PRODUCT, ""),
        ("new stock", ADD_STOCK, ""),
        ("install", MOUNT, ""),
        ("append", APPEND, ""),
        ("remember", REMEMBER_LINE, ""),
        (
            "current catalog",
            catalog::CURRENT,
            "sqlite_autoindex_catalog_revisions",
        ),
        ("catalog feed", catalog::HISTORY, "INTEGER PRIMARY KEY"),
        (
            "catalog fit",
            catalog::PROFILES,
            "sqlite_autoindex_catalog_revisions",
        ),
        ("catalog file", catalog::BLOB, "PRIMARY KEY"),
        ("catalog startup", catalog::PUBLISHED, "SCAN catalog_blobs"),
        ("publish catalog", catalog::PUBLISH, ""),
        ("store file", catalog::REMEMBER, ""),
        ("CAM head", fusion::HEAD, "PRIMARY KEY"),
        (
            "CAM saved",
            fusion::VERSION,
            "sqlite_autoindex_fusion_documents",
        ),
        (
            "CAM version ID",
            fusion::KNOWN,
            "sqlite_autoindex_fusion_documents",
        ),
        ("CAM save", fusion::SAVE, ""),
        ("CAM advance", fusion::ADVANCE, ""),
        ("CAM remove", fusion::REMOVE, "PRIMARY KEY"),
        ("CAM add", fusion::ADD, ""),
        ("CAM index", fusion::DOCUMENTS, "INTEGER PRIMARY KEY"),
        ("CAM components", fusion::SAMPLES, "fusion_by_component"),
        ("CAM current part", fusion::SAMPLE, "fusion_by_component"),
        ("CAM reviews", fusion::DECISIONS, "PRIMARY KEY"),
        ("CAM decision", fusion::RECORD, ""),
        ("CAM products", fusion::PRODUCTS, "product_stock"),
    ] {
        let mut statement = QueryBuilder::<Sqlite>::new("EXPLAIN QUERY PLAN ");
        statement.push(sql);
        let plan = statement
            .build()
            .fetch_all(&mut *db)
            .await
            .unwrap()
            .iter()
            .map(|r| r.get::<String, _>("detail"))
            .collect::<Vec<_>>()
            .join(" | ");
        println!("{name}: {plan}");
        assert!(plan.contains(expected), "{name}: {plan}");
        if sql == catalog::PROFILES {
            assert!(
                plan.contains("product_stock")
                    && !plan.contains("TEMP B-TREE")
                    && !plan.contains("SCAN catalog_revisions"),
                "{plan}"
            );
        }
        if sql == provenance::SAME_PURCHASE {
            assert!(plan.contains("ramp_receipt_identity"), "{plan}");
            assert!(
                !plan.contains("SCAN ") && !plan.contains("TEMP B-TREE"),
                "{plan}"
            );
        }
        if sql == FIND_LINE {
            assert!(plan.contains("sqlite_autoindex_ramp_sources"));
        }
        if [SINGLE, ALL, MOUNTED].contains(&sql) {
            assert!(plan.contains("mounted_items"));
            assert!(plan.contains("unslotted_items"), "{plan}");
            if sql == MOUNTED {
                assert!(
                    plan.contains("SEARCH unslotted USING PRIMARY KEY"),
                    "{plan}"
                );
            }
            assert!(!plan.contains("TEMP B-TREE"), "{plan}");
        }
        if sql.starts_with("INSERT") {
            assert!(!plan.contains("SCAN "));
        }
    }
}
#[tokio::test]
async fn changing_tools_flags_pairs_without_moving_stock_and_deleted_machines_do_not_strand_cutters()
 {
    let (_dir, store) = setup().await;
    let report = |n: u32, pocket: i32, kind: &str| {
        serde_json::from_value(serde_json::json!({"machines":[{"id":"mill","name":"Example","available":true,"last_seen":crate::support::last_seen(),"tools":{
            "table_kind":"mill","raw_slot_count":1,"unassigned_tool_count":0,
            "tools":[{"tool_id":n.to_string(),"pocket":pocket,"state":if pocket==0{"active"}else{"in_pocket"},"tool_type":kind}]
        }}]})).unwrap()
    };
    let source = store.directory();
    source.from_bridge(report(7, 2, "drill")).await.unwrap();
    let part = create(&store, "bit", Kind::Drill, 2).await;
    assert!(
        act(&store, &part, "wrong", install("mill", "T9"))
            .await
            .is_err()
    );
    let placed = act(&store, &part, "place", install("mill", "T7"))
        .await
        .unwrap();
    source.from_bridge(report(7, 0, "drill")).await.unwrap();
    assert!(store.tools("mill").await.unwrap().needs_review.is_empty());
    for data in [report(7, 0, "tap"), report(9, 2, "drill")] {
        source.from_bridge(data).await.unwrap();
        assert!(
            store
                .tools("mill")
                .await
                .unwrap()
                .needs_review
                .contains("T7")
        );
        assert_eq!(store.get("bit").await.unwrap(), placed);
    }
    source
        .from_bridge(serde_json::from_value(serde_json::json!({"machines":[]})).unwrap())
        .await
        .unwrap();
    let orphan = store.tools("mill").await.unwrap();
    assert!(orphan.machine.is_none());
    assert_eq!(orphan.paired.len(), 1);
    assert_eq!(
        act(&store, &part, "place", install("mill", "T7"))
            .await
            .unwrap(),
        placed
    );
    let removed = act(
        &store,
        &placed,
        "out",
        Action::Remove {
            mount: position("mill", "t07").into(),
        },
    )
    .await
    .unwrap();
    assert_eq!(removed.stock.available, 2);
    let sequence = store
        .changes(None, 0, 10)
        .await
        .unwrap()
        .events
        .last()
        .unwrap()
        .sequence;
    assert!(
        act(&store, &removed, "undo", Action::Undo { sequence })
            .await
            .is_err()
    );
    assert!(matches!(store.tools("mill").await, Err(NotFound)));
}
#[tokio::test]
async fn bench_tools_and_sets_can_break_but_cannot_occupy_a_tool_number() {
    let (_dir, store) = setup().await;
    for (key, kind) in [
        ("wrench", Kind::HandTool),
        ("driver", Kind::PowerTool),
        ("caliper", Kind::MeasuringTool),
        ("kit", Kind::ToolSet),
        ("stud", Kind::Accessory),
    ] {
        let mut item = create(&store, key, kind, 1).await;
        assert!(matches!(
            item.apply(&install("mill", "T2")),
            Err(Invalid(_))
        ));
        assert!(item.mounts.is_empty());
        assert_eq!(item.stock.available, 1);
        let broken = act(&store, &item, &format!("broke-{key}"), broken())
            .await
            .unwrap();
        assert_eq!((broken.stock.broken, broken.stock.available), (1, 0));
    }
    let mut mill = create(&store, "thread", Kind::ThreadMill, 1).await;
    mill.apply(&install("mill", "T2")).unwrap();
    assert_eq!(mill.mounts[0].slot, "T2");
}

#[tokio::test]
async fn a_holder_does_not_inherit_the_last_cutters_type() {
    let (_dir, store) = setup().await;
    let report = |kind: &str| {
        serde_json::from_value(serde_json::json!({"machines":[
        {"id":"mill","name":"Mill","available":true,"last_seen":crate::support::last_seen(),"tools":{"table_kind":"mill","raw_slot_count":1,"unassigned_tool_count":0,
            "tools":[{"tool_id":"4","state":"active","pocket":0,"tool_type":kind}]}}
    ]})).unwrap()
    };
    store
        .directory()
        .from_bridge(report("Drill"))
        .await
        .unwrap();
    let holder = create(&store, "chuck", Kind::Holder, 1).await;
    act(&store, &holder, "fixture", install("mill", "T4"))
        .await
        .unwrap();
    store.directory().from_bridge(report("Tap")).await.unwrap();
    assert!(store.tools("mill").await.unwrap().needs_review.is_empty());
}

#[tokio::test]
async fn serial_numbers_cannot_be_recorded_twice_for_one_product() {
    let (_dir, store) = setup().await;
    let mut first = stock("chuck", Kind::Holder, 0);
    first.details.serial = Some("\u{a0}ABC123".into());
    store.create(write("one"), &first).await.unwrap();
    first.id = "second".into();
    first.details.serial = Some("ABC123".into());
    assert!(matches!(
        store.create(write("two"), &first).await,
        Err(Conflict(_))
    ));
    let mut other = stock("other-model", Kind::Holder, 1);
    other.details.serial = first.details.serial;
    store.create(write("other"), &other).await.unwrap();
    assert_eq!(store.summary().await.unwrap().records, 2);
}

fn already(machine: &str, slot: Option<&str>) -> Action {
    Action::AlreadyInstalled {
        mount: model::Location {
            machine_id: machine.into(),
            slot: slot.map(String::from),
        },
    }
}

#[tokio::test]
async fn observations_are_durable_and_resolving_a_slot_is_atomic_and_reversible() {
    let (dir, store) = setup().await;
    let enroll = || {
        serde_json::from_value(serde_json::json!({"machines":[
            {"id":"mill","name":"Mill","available":false}
        ]}))
        .unwrap()
    };
    store.directory().from_bridge(enroll()).await.unwrap();
    let drill = create(&store, "drill", Kind::Drill, 0).await;
    for (key, action) in [
        ("missing", already("missing", None)),
        ("ghost", already("missing", Some("T4"))),
        ("spare", install("mill", "T4")),
        ("invalid", already("mill", Some("LEFT"))),
    ] {
        assert!(act(&store, &drill, key, action).await.is_err());
    }
    let seen = act(&store, &drill, "seen", already("mill", None))
        .await
        .unwrap();
    assert_eq!(seen.mounted(), 1);
    assert!(seen.mounts.is_empty());
    assert_eq!(seen.stock, drill.stock);
    assert!(seen.matches(&Filter {
        search: Some("MILL".into()),
        ..Filter::default()
    }));
    assert!(
        act(&store, &seen, "twice", already("mill", None))
            .await
            .is_err()
    );
    assert!(
        act(&store, &seen, "again", already("mill", Some("4")))
            .await
            .is_err()
    );
    assert!(act(&store, &seen, "retire", Action::Retire).await.is_err());
    let mut changed = seen.product.clone();
    changed.kind = Kind::HandTool;
    assert!(
        store
            .revise(write("switch"), &seen.id, seen.revision, &changed)
            .await
            .is_err()
    );
    let other = create(&store, "other", Kind::EndMill, 0).await;
    let occupied = act(&store, &other, "occupy", already("mill", Some("T04")))
        .await
        .unwrap();
    let assign = |slot: &str| Action::AssignSlot {
        mount: position("mill", slot),
    };
    assert!(matches!(
        act(&store, &seen, "clash", assign("4")).await,
        Err(Conflict(_))
    ));
    assert_eq!(store.get("drill").await.unwrap(), seen);
    let assigned = act(&store, &seen, "assign", assign("5")).await.unwrap();
    assert_eq!(assigned.stock, seen.stock);
    let last = store.snapshot(&Filter::default()).await.unwrap().cursor;
    store.close().await;
    let reopened = Store::open(&dir.path().join("shop.db")).await.unwrap();
    reopened.directory().from_bridge(enroll()).await.unwrap();
    let undone = act(
        &reopened,
        &assigned,
        "undo",
        Action::Undo { sequence: last },
    )
    .await
    .unwrap();
    assert_eq!(undone.unslotted, seen.unslotted);
    assert_eq!(undone.stock, seen.stock);
    assert!(undone.mounts.is_empty());
    assert_eq!(
        reopened.tools("mill").await.unwrap().paired,
        vec![undone.clone(), occupied]
    );
    let unlocated = model::Location {
        machine_id: "mill".into(),
        slot: None,
    };
    let removed = act(
        &reopened,
        &undone,
        "return",
        Action::Remove {
            mount: unlocated.clone(),
        },
    )
    .await
    .unwrap();
    assert_eq!(removed.stock.available, 1);
    let another = act(&reopened, &removed, "more", already("mill", None))
        .await
        .unwrap();
    let chipped = act(
        &reopened,
        &another,
        "chip",
        Action::Break {
            mount: Some(unlocated),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        (
            chipped.stock.available,
            chipped.stock.broken,
            chipped.mounted()
        ),
        (1, 1, 0)
    );
}

#[tokio::test]
async fn initial_pairing_keeps_the_same_physical_limits_and_undo_is_not_a_return() {
    let (_dir, store) = setup().await;
    store
        .directory()
        .from_bridge(
            serde_json::from_value(serde_json::json!({"machines":[
                {"id":"mill","name":"Mill","available":false}
            ]}))
            .unwrap(),
        )
        .await
        .unwrap();
    let mut record = stock("unit", Kind::Holder, 1);
    record.details.serial = Some("A-1".into());
    let unit = store.create(write("add"), &record).await.unwrap();
    for (key, slot) in [("missing", None), ("position", Some("1"))] {
        assert!(matches!(
            act(&store, &unit, key, already("mill", slot)).await,
            Err(Invalid(_))
        ));
    }
    let installed = act(&store, &unit, "real", install("mill", "1"))
        .await
        .unwrap();
    assert_eq!(installed.stock.available, 0);
    let bit = create(&store, "bit", Kind::Drill, 0).await;
    let seen = act(&store, &bit, "here", already("mill", Some("T01")))
        .await
        .unwrap();
    assert_eq!(seen.stock, bit.stock);
    assert!(matches!(
        act(&store, &seen, "double", already("mill", Some("1"))).await,
        Err(Conflict(_))
    ));
    let last = store.snapshot(&Filter::default()).await.unwrap().cursor;
    let undone = act(&store, &seen, "undo", Action::Undo { sequence: last })
        .await
        .unwrap();
    assert_eq!(undone.stock.available, 0);
    assert_eq!(undone.mounted(), 0);
    assert_eq!(store.tools("mill").await.unwrap().paired, vec![installed]);
    let kit = create(&store, "kit", Kind::ToolSet, 0).await;
    assert!(
        act(&store, &kit, "nomount", already("mill", None))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_new_live_type_must_be_checked_against_an_offline_pairing() {
    let (_dir, store) = setup().await;
    let source = store.directory();
    let report = |kind: &str, online: bool| {
        serde_json::from_value(serde_json::json!({"machines":[{"id":"mill","name":"Example","available":online,"last_seen":crate::support::last_seen(),"tools":{
            "table_kind":"mill","raw_slot_count":1,"unassigned_tool_count":0,
            "tools":[{"tool_id":"7","pocket":3,"state":"in_pocket","tool_type":kind}]
        }}]})).unwrap()
    };
    source.from_bridge(report("Drill", false)).await.unwrap();
    let bit = create(&store, "bit", Kind::Drill, 2).await;
    let placed = act(&store, &bit, "offline", install("mill", "T7"))
        .await
        .unwrap();
    assert!(placed.mounts[0].paired_type.is_none());
    source.from_bridge(report("Drill", true)).await.unwrap();
    assert!(
        store
            .tools("mill")
            .await
            .unwrap()
            .needs_review
            .contains("T7")
    );
    let change = |kind: Option<&str>, slot: &str| -> RecordEvent {
        serde_json::from_value(serde_json::json!({
          "change":{"action":"confirm_slot","mount":{"machine_id":"mill","slot":slot}},
          "expected_tool":{"tool_type":kind}
        }))
        .unwrap()
    };
    for event in [
        change(None, "T7"),
        change(Some("Tap"), "T7"),
        change(Some("Drill"), "T8"),
    ] {
        assert!(
            store
                .record(write("check"), "bit", placed.revision, &event)
                .await
                .is_err()
        );
    }
    let confirm = change(Some("Drill"), "T7");
    source.from_bridge(report("Drill", false)).await.unwrap();
    assert!(
        store
            .record(write("check"), "bit", placed.revision, &confirm)
            .await
            .is_err()
    );
    assert_eq!(store.get("bit").await.unwrap(), placed);
    source.from_bridge(report("Drill", true)).await.unwrap();
    let checked = store
        .record(write("check"), "bit", placed.revision, &confirm)
        .await
        .unwrap();
    assert_eq!(checked.stock, placed.stock);
    assert_eq!(checked.mounts.len(), 1);
    assert_eq!(checked.mounts[0].paired_type.as_deref(), Some("Drill"));
    assert!(store.tools("mill").await.unwrap().needs_review.is_empty());
    assert!(
        store
            .record(write("again"), "bit", checked.revision, &confirm)
            .await
            .is_err()
    );
    source.from_bridge(report("Tap", true)).await.unwrap();
    assert!(
        store
            .tools("mill")
            .await
            .unwrap()
            .needs_review
            .contains("T7")
    );
    let reverted = act(&store, &checked, "undo-check", Action::Undo { sequence: 3 })
        .await
        .unwrap();
    assert_eq!(reverted.mounts, placed.mounts);
    assert_eq!(reverted.stock, placed.stock);
    assert!(
        store
            .tools("mill")
            .await
            .unwrap()
            .needs_review
            .contains("T7")
    );
}
mod catalog_cases;
mod fusion_cases;
