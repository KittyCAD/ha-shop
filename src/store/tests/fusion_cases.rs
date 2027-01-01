use super::*;
use crate::{
    catalog::{Identity, Sheet},
    fusion::{CamDocument, Choice, MatchState},
};
use serde_json::json;

fn design() -> CamDocument {
    serde_json::from_str(include_str!("../../../tests/support/example-cam.json")).unwrap()
}

#[tokio::test]
async fn fusion_import_is_versioned_idempotent_and_independent_of_stock() {
    let (dir, store) = setup().await;
    let drill = create(&store, "D6", Kind::Drill, 2).await;
    let holder = create(&store, "H1", Kind::Holder, 1).await;
    let first = design();
    let saved = store.import_fusion(write("first"), &first).await.unwrap();
    let id = saved.summary.id.clone();
    let repeated = store.import_fusion(write("repeat"), &first).await.unwrap();
    assert_eq!(saved.imported_at, repeated.imported_at);
    let mut second = first.clone();
    second.name = "Renamed in Fusion".into();
    second.folders.push("Moved".into());
    second.web_url = Some("https://example.autodesk360.com/design/1".into());
    second.modified = Some(1_700_000_000);
    let renamed = store
        .import_fusion(write("renamed"), &second)
        .await
        .unwrap();
    assert_eq!(renamed.imported_at, saved.imported_at);
    assert_eq!(renamed.summary.name, first.name);
    second.setups[0].operations[0].number = Some(22);
    assert!(matches!(
        store.import_fusion(write("different"), &second).await,
        Err(Conflict(_))
    ));
    second.version = 3;
    assert!(matches!(
        store.import_fusion(write("duplicate-id"), &second).await,
        Err(Conflict(_))
    ));
    second.version_id = "saved:three".into();
    assert!(matches!(
        store.import_fusion(write("first"), &second).await,
        Err(Conflict(_))
    ));
    store.import_fusion(write("third"), &second).await.unwrap();
    let mut late = second.clone();
    late.version = 2;
    late.version_id = "saved:two".into();
    assert!(matches!(
        store.import_fusion(write("late"), &late).await,
        Err(Conflict(_))
    ));
    store
        .import_fusion(write("replay-older"), &first)
        .await
        .unwrap();
    let current = store.fusion_document(&id, None).await.unwrap();
    assert_eq!(current.document.version, 3);
    assert_eq!(current.saved.summary.setups[0].attention, 1);
    assert_eq!(current.saved.summary.setups[0].paths, 2);
    assert_eq!(current.document.programs[0].operations, vec![11, 10, 10]);
    assert_eq!(current.matches[0].state, MatchState::Exact);
    assert_eq!(
        current.matches[0].product,
        Some(Identity::from(&drill.product))
    );
    assert_eq!(current.matches[1].state, MatchState::Review);
    assert_eq!(
        current.matches[1].candidates,
        vec![Identity::from(&holder.product)]
    );
    assert_eq!(store.fusion_library().await.unwrap().documents.len(), 1);
    assert_eq!(store.snapshot(&Filter::default()).await.unwrap().cursor, 2);
    assert!(store.directory().snapshot().await.machines.is_empty());
    store.close().await;
    let reopened = Store::open(&dir.path().join("shop.db")).await.unwrap();
    let old = reopened.fusion_document(&id, Some(1)).await.unwrap();
    assert_eq!(old.document.setups[0].operations[0].number, Some(4));
    assert_eq!(old.matches[0].id, current.matches[0].id);
    let mut empty = second;
    empty.version = 4;
    empty.version_id = "saved:four".into();
    empty.setups.clear();
    empty.components.clear();
    empty.programs.clear();
    reopened
        .import_fusion(write("empty"), &empty)
        .await
        .unwrap();
    assert!(
        reopened
            .fusion_library()
            .await
            .unwrap()
            .components
            .is_empty()
    );
    assert!(matches!(
        reopened
            .decide_fusion(write("gone"), &old.matches[0].id, 0, &Choice::Reset)
            .await,
        Err(NotFound)
    ));
}

#[tokio::test]
async fn fusion_one_decision_reused_across_jobs_not_shapes_hubs_or_relabels() {
    let (_dir, store) = setup().await;
    let drill = create(&store, "D6", Kind::Drill, 2).await;
    let holder = create(&store, "H1", Kind::Holder, 1).await;
    let mut first = design();
    let id = first.id().unwrap();
    store.import_fusion(write("first"), &first).await.unwrap();
    let detail = store.fusion_document(&id, None).await.unwrap();
    let key = &detail.matches[1].id;
    let wrong = Choice::Link {
        product: Identity::from(&drill.product),
    };
    assert!(matches!(
        store.decide_fusion(write("wrong"), key, 0, &wrong).await,
        Err(Conflict(_))
    ));
    let choice = Choice::Link {
        product: Identity::from(&holder.product),
    };
    let chosen = store
        .decide_fusion(write("confirm"), key, 0, &choice)
        .await
        .unwrap();
    assert_eq!(chosen.revision, 1);
    assert_eq!(
        store
            .decide_fusion(write("confirm"), key, 0, &choice)
            .await
            .unwrap()
            .revision,
        1
    );
    assert!(matches!(
        store
            .decide_fusion(write("stale"), key, 0, &Choice::Reset)
            .await,
        Err(Revision)
    ));
    first.file_id = "another:design".into();
    first.setups[0].operations[0].number = Some(8);
    first.components[0].guid = Some("local copy".into());
    store.import_fusion(write("copy"), &first).await.unwrap();
    let library = store.fusion_library().await.unwrap();
    assert_eq!(library.documents.len(), 2);
    assert_eq!(library.components.len(), 2);
    assert_eq!(
        library
            .components
            .iter()
            .find(|c| c.id == *key)
            .unwrap()
            .state,
        MatchState::Confirmed
    );
    for (i, mut other) in [first.clone(), first.clone()].into_iter().enumerate() {
        if i == 0 {
            other.hub_id = "different hub".into();
        } else {
            other.file_id = "different:file".into();
            other.components[1].shape = Some("c".repeat(64));
        }
        let saved = store
            .import_fusion(write(&format!("other{i}")), &other)
            .await
            .unwrap();
        let view = store
            .fusion_document(&saved.summary.id, None)
            .await
            .unwrap();
        assert_ne!(view.matches[1].id, *key);
        assert_eq!(view.matches[1].state, MatchState::Review);
    }
    let mut changed = holder.product.clone();
    changed.part_number = Some("updated".into());
    store
        .revise(write("rename"), &holder.id, holder.revision, &changed)
        .await
        .unwrap();
    assert_eq!(
        store.fusion_document(&id, None).await.unwrap().matches[1].state,
        MatchState::Stale
    );
    assert!(matches!(
        store
            .decide_fusion(write("stale-product"), key, 1, &choice)
            .await,
        Err(Conflict(_))
    ));
    store
        .decide_fusion(write("reject"), &detail.matches[0].id, 0, &Choice::Unmatch)
        .await
        .unwrap();
    let rejected = store.fusion_document(&id, None).await.unwrap();
    assert_eq!(rejected.matches[0].state, MatchState::Unmatched);
    assert!(rejected.matches[0].product.is_none());
    store
        .decide_fusion(write("reset"), &detail.matches[0].id, 1, &Choice::Reset)
        .await
        .unwrap();
    assert_eq!(
        store.fusion_document(&id, None).await.unwrap().matches[0].state,
        MatchState::Exact
    );
    assert_eq!(store.get(&drill.id).await.unwrap().stock.available, 2);
    assert_eq!(store.get(&holder.id).await.unwrap().mounts.len(), 0);
}

#[tokio::test]
async fn fusion_checks_profiles_and_never_auto_selects_a_mismatched_tool() {
    let (_dir, store) = setup().await;
    let drill = create(&store, "D6", Kind::Drill, 1).await;
    let mut job = design();
    let id = job.id().unwrap();
    job.components[0].vendor = Some(" ACME ".into());
    store.import_fusion(write("one"), &job).await.unwrap();
    let mismatch:Sheet=serde_json::from_value(json!({
        "product":Identity::from(&drill.product),
        "sources":[{"authority":"manufacturer","title":"Example catalog",
            "part_number":"D6","url":"https://example.org/catalog","retrieved_at":"2026-01-01T00:00:00Z"}],
        "profile":{"measurements":[{"dimension":"cutting_diameter_mm","value":6.35,"source":0}]}
    })).unwrap();
    store
        .publish(write("spec"), "D6", 0, &mismatch)
        .await
        .unwrap();
    let result = store.fusion_document(&id, None).await.unwrap();
    assert_eq!(result.matches[0].state, MatchState::Conflict);
    assert!(result.matches[0].product.is_none());
    assert!(matches!(
        store
            .decide_fusion(
                write("override"),
                &result.matches[0].id,
                0,
                &Choice::Link {
                    product: Identity::from(&drill.product)
                }
            )
            .await,
        Err(Conflict(_))
    ));
}

#[test]
fn fusion_invalid_component_indexes_duplicates_and_unknown_commands_are_rejected() {
    let job = design();
    let mut bad = job.clone();
    bad.setups[0].operations[0].holder = Some(0);
    assert!(bad.validate().is_err());
    bad = job.clone();
    bad.setups[0].operations[0].cutter = Some(55);
    assert!(bad.validate().is_err());
    bad = job.clone();
    bad.programs[0].operations.push(999);
    assert!(bad.validate().is_err());
    bad = job.clone();
    bad.setups[0].operations[1].id = 10;
    assert!(bad.validate().is_err());
    bad = job.clone();
    bad.components[0].diameter_mm = Some(-1.0);
    assert!(bad.validate().is_err());
    let mut raw = serde_json::to_value(&job).unwrap();
    raw["setups"][0]["operations"][0]["gcode"] = json!("not accepted");
    assert!(serde_json::from_value::<CamDocument>(raw).is_err());
}

#[test]
fn fusion_never_shares_anonymous_tools_on_name_and_size_alone() {
    let mut job = design();
    job.components[1].guid = None;
    let mut other = job.clone();
    other.file_id = "other".into();
    assert_ne!(job.keys().unwrap()[1], other.keys().unwrap()[1]);
}

#[test]
fn fusion_round_trips_precise_measurements_without_changing_identity() {
    let mut file = design();
    file.components[0].diameter_mm = Some(44.449999999999996);
    let wire = serde_json::to_vec(&file).unwrap();
    let received: CamDocument = serde_json::from_slice(&wire).unwrap();
    assert_eq!(received.keys().unwrap(), file.keys().unwrap());
    assert_eq!(serde_json::to_vec(&received).unwrap(), wire);
}

#[tokio::test]
async fn fusion_supplier_cross_reference_is_a_hint_not_a_confirmation() {
    let (_dir, store) = setup().await;
    let drill = create(&store, "D6", Kind::Drill, 1).await;
    let mut job = design();
    let id = job.id().unwrap();
    job.components[0].part_number = Some("OEM-6".into());
    store.import_fusion(write("setup"), &job).await.unwrap();
    let reference: Sheet = serde_json::from_value(json!({
        "product": Identity::from(&drill.product),
        "sources": [{
            "authority":"distributor", "title":"Example distributor", "part_number":"OEM-6",
            "cross_reference":{"inventory_part_number":"D6","basis":"Distributor SKU table"},
            "url":"https://example.org/catalog", "retrieved_at":"2026-01-01T00:00:00Z"
        }]
    }))
    .unwrap();
    store
        .publish(write("reference"), "D6", 0, &reference)
        .await
        .unwrap();
    let result = store.fusion_document(&id, None).await.unwrap();
    let m = &result.matches[0];
    assert_eq!(m.state, MatchState::Review);
    assert!(m.product.is_none());
    assert_eq!(m.candidates, vec![Identity::from(&drill.product)]);
}

#[tokio::test]
async fn fusion_verified_single_tool_alias_expires_with_the_sheet_and_ambiguity_wins() {
    let (dir, store) = setup().await;
    let drill = create(&store, "internal", Kind::Drill, 1).await;
    let job = design();
    let id = job.id().unwrap();
    store.import_fusion(write("design"), &job).await.unwrap();
    let data = br#"{"data":[{"type":"drill","vendor":"Acme","product-id":"D6"}]}"#;
    let hash = crate::digest(data);
    tokio::fs::write(dir.path().join("shop.db.assets").join(&hash), data)
        .await
        .unwrap();
    let mut sheet: Sheet = serde_json::from_value(json!({
        "product": Identity::from(&drill.product),
        "sources": [{
            "authority":"cam_library", "title":"Example tool", "part_number":"D6",
            "cross_reference":{"inventory_part_number":"internal","basis":"Supplier SKU table"},
            "url":"https://example.org/tool", "retrieved_at":"2026-01-01T00:00:00Z"
        }],
        "files":[{"name":"drill.json","label":"Drill","scope":"part","source":0,
            "file":{"format":"fusion","sha256":hash,"bytes":data.len()}}]
    }))
    .unwrap();
    store
        .publish(write("library"), "internal", 0, &sheet)
        .await
        .unwrap();
    let view = store.fusion_document(&id, None).await.unwrap();
    assert_eq!(view.matches[0].state, MatchState::Catalog);
    assert_eq!(
        view.matches[0].product,
        Some(Identity::from(&drill.product))
    );

    create(&store, "D6", Kind::Drill, 1).await;
    let view = store.fusion_document(&id, None).await.unwrap();
    assert_eq!(view.matches[0].state, MatchState::Ambiguous);
    assert_eq!(view.matches[0].candidates.len(), 2);
    assert!(view.matches[0].product.is_none());

    sheet.files[0].scope = crate::catalog::Scope::Family;
    store
        .publish(write("family"), "internal", 1, &sheet)
        .await
        .unwrap();
    let view = store.fusion_document(&id, None).await.unwrap();
    assert_eq!(view.matches[0].state, MatchState::Exact);
    assert_eq!(view.matches[0].product.as_ref().unwrap().id, "D6");
}

#[tokio::test]
async fn fusion_a_kit_does_not_count_as_a_loose_cutter() {
    let (_dir, store) = setup().await;
    let kit = create(&store, "kit", Kind::ToolSet, 1).await;
    let job = design();
    store.import_fusion(write("design"), &job).await.unwrap();
    let sheet: Sheet = serde_json::from_value(json!({
        "product": Identity::from(&kit.product),
        "sources": [{
            "authority":"manufacturer", "title":"Kit contents", "part_number":"D6",
            "cross_reference":{"inventory_part_number":"kit","basis":"Listed component"},
            "url":"https://example.org/kit", "retrieved_at":"2026-01-01T00:00:00Z"
        }]
    }))
    .unwrap();
    store.publish(write("ref"), "kit", 0, &sheet).await.unwrap();
    let view = store
        .fusion_document(&job.id().unwrap(), None)
        .await
        .unwrap();
    let m = &view.matches[0];
    assert_eq!(m.state, MatchState::Review);
    assert_eq!(m.kit_references, vec![Identity::from(&kit.product)]);
    assert!(m.product.is_none() && m.candidates.is_empty());
    let choice = Choice::Link {
        product: Identity::from(&kit.product),
    };
    assert!(
        store
            .decide_fusion(write("bad-kit"), &m.id, 0, &choice)
            .await
            .is_err()
    );
}

fn kit_sheet(kit: &Product, gauge: f64) -> Sheet {
    let sku = &kit.part_number;
    serde_json::from_value(json!({
        "product": Identity::from(kit),
        "sources": [
            {"authority":"manufacturer","title":"Kit contents","part_number":sku,
             "url":"https://example.org/kit","retrieved_at":"2026-01-01T00:00:00Z"},
            {"authority":"manufacturer","title":"Holder","part_number":"H1",
             "cross_reference":{"inventory_part_number":sku,"basis":"Listed in kit contents"},
             "url":"https://example.org/holder","retrieved_at":"2026-01-01T00:00:00Z"}
        ],
        "profile":{"kit_holders":[{"part_number":"H1","source":1,"gauge_length_mm":gauge}]}
    }))
    .unwrap()
}

fn kit_job() -> CamDocument {
    let mut job = design();
    job.components[1].vendor = Some("Acme".into());
    job
}

#[tokio::test]
async fn fusion_identifies_one_holder_across_kits_bins_and_repeated_jobs_without_counting_it() {
    let (dir, store) = setup().await;
    let a = create(&store, "a", Kind::ToolSet, 3).await;
    let b = create(&store, "b", Kind::ToolSet, 2).await;
    let mut extra = stock("extra", Kind::ToolSet, 5);
    extra.product = a.product.clone();
    store.create(write("second-bin"), &extra).await.unwrap();
    let before = store.snapshot(&Filter::default()).await.unwrap();
    let mut job = kit_job();
    let id = job.id().unwrap();
    store.import_fusion(write("first"), &job).await.unwrap();
    for kit in [&a, &b] {
        let mut sheet = kit_sheet(&kit.product, 64.0);
        // More than one manufacturer link for the same part is still one kit.
        sheet.sources.push(sheet.sources[1].clone());
        store
            .publish(write(&format!("spec-{}", kit.id)), &kit.id, 0, &sheet)
            .await
            .unwrap();
    }
    store.import_fusion(write("again"), &job).await.unwrap();
    job.file_id = "job-2".into();
    store.import_fusion(write("copy"), &job).await.unwrap();
    store.close().await;
    let store = Store::open(&dir.path().join("shop.db")).await.unwrap();
    let view = store.fusion_document(&id, None).await.unwrap();
    let m = &view.matches[1];
    assert_eq!(m.state, MatchState::Kit);
    assert!(m.product.is_none() && m.candidates.is_empty() && m.decision.is_none());
    assert_eq!(
        m.kit_references,
        vec![Identity::from(&a.product), Identity::from(&b.product)]
    );
    let lib = store.fusion_library().await.unwrap();
    assert_eq!(lib.documents.len(), 2);
    assert_eq!(lib.components.len(), 2);
    assert_eq!(
        lib.components.iter().filter(|c| c.state == m.state).count(),
        1
    );
    let wrong = Choice::Link {
        product: Identity::from(&a.product),
    };
    assert!(
        store
            .decide_fusion(write("no"), &m.id, 0, &wrong)
            .await
            .is_err()
    );
    store
        .decide_fusion(write("reject"), &m.id, 0, &Choice::Unmatch)
        .await
        .unwrap();
    assert_eq!(
        store.fusion_document(&id, None).await.unwrap().matches[1].state,
        MatchState::Unmatched
    );
    store
        .decide_fusion(write("undo"), &m.id, 1, &Choice::Reset)
        .await
        .unwrap();
    assert_eq!(
        store.fusion_document(&id, None).await.unwrap().matches[1].state,
        m.state
    );
    let after = store.snapshot(&Filter::default()).await.unwrap();
    assert_eq!(after.cursor, before.cursor);
    assert_eq!(after.items, before.items);
    assert!(store.directory().snapshot().await.machines.is_empty());
}

#[tokio::test]
async fn fusion_kit_requires_current_explicit_membership_and_a_matching_holder_gauge() {
    let (_dir, store) = setup().await;
    let kit = create(&store, "kit", Kind::ToolSet, 1).await;
    let mut job = kit_job();
    let id = job.id().unwrap();
    store.import_fusion(write("design"), &job).await.unwrap();
    let mut sheet = kit_sheet(&kit.product, 64.0);
    let members = std::mem::take(&mut sheet.profile.kit_holders);
    store
        .publish(write("reference"), "kit", 0, &sheet)
        .await
        .unwrap();
    let view = store.fusion_document(&id, None).await.unwrap();
    assert_eq!(view.matches[1].state, MatchState::Review);
    assert_eq!(view.matches[1].kit_references.len(), 1);
    sheet.profile.kit_holders = members;
    store
        .publish(write("evidence"), "kit", 1, &sheet)
        .await
        .unwrap();
    assert_eq!(
        store.fusion_document(&id, None).await.unwrap().matches[1].state,
        MatchState::Kit
    );

    for (index, (vendor, kind, gauge, expected)) in [
        (None, Some("holder"), Some(64.0), MatchState::Review),
        (
            Some("Other"),
            Some("holder"),
            Some(64.0),
            MatchState::Review,
        ),
        (Some("Acme"), None, Some(64.0), MatchState::Review),
        (Some("Acme"), Some("drill"), Some(64.0), MatchState::Review),
        (Some("Acme"), Some("holder"), None, MatchState::Review),
        (
            Some("Acme"),
            Some("holder"),
            Some(63.99),
            MatchState::Conflict,
        ),
        (
            Some(" ACME "),
            Some("holder"),
            Some(64.0001),
            MatchState::Kit,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        job.file_id = format!("case-{index}");
        let holder = &mut job.components[1];
        holder.vendor = vendor.map(String::from);
        holder.kind = kind.map(String::from);
        holder.length_mm = gauge;
        holder.part_number = Some("h1".into());
        store
            .import_fusion(write(&job.file_id), &job)
            .await
            .unwrap();
        let check = store
            .fusion_document(&job.id().unwrap(), None)
            .await
            .unwrap();
        assert_eq!(check.matches[1].state, expected);
        assert!(check.matches[1].product.is_none());
    }
    let mut relabeled = kit.product.clone();
    relabeled.name = "Changed kit".into();
    store
        .revise(write("rename"), "kit", kit.revision, &relabeled)
        .await
        .unwrap();
    let view = store.fusion_document(&id, None).await.unwrap();
    assert_eq!(view.matches[1].state, MatchState::Review);
    assert!(view.matches[1].kit_references.is_empty());
}

#[tokio::test]
async fn fusion_kit_checks_all_parents_and_never_masks_a_loose_product_conflict() {
    let (_dir, store) = setup().await;
    let job = kit_job();
    let id = job.id().unwrap();
    store.import_fusion(write("design"), &job).await.unwrap();
    for i in 0..9 {
        let kit = create(&store, &format!("kit{i}"), Kind::ToolSet, 1).await;
        let sheet = kit_sheet(&kit.product, if i == 8 { 75.0 } else { 64.0 });
        store
            .publish(write(&format!("sheet{i}")), &kit.id, 0, &sheet)
            .await
            .unwrap();
    }
    let view = store.fusion_document(&id, None).await.unwrap();
    assert_eq!(view.matches[1].state, MatchState::Conflict);
    assert!(view.matches[1].product.is_none());
    let other = store.get("kit8").await.unwrap();
    act(&store, &other, "retire", Action::Retire).await.unwrap();
    let view = store.fusion_document(&id, None).await.unwrap();
    assert_eq!(view.matches[1].state, MatchState::Kit);
    assert_eq!(view.matches[1].kit_references.len(), 8);
    let loose = create(&store, "H1", Kind::Holder, 1).await;
    let view = store.fusion_document(&id, None).await.unwrap();
    assert_eq!(view.matches[1].state, MatchState::Exact);
    assert_eq!(
        view.matches[1].product,
        Some(Identity::from(&loose.product))
    );
    let spec: Sheet = serde_json::from_value(json!({
        "product":Identity::from(&loose.product),
        "sources":[{"authority":"manufacturer","title":"Holder","part_number":"H1",
            "url":"https://example.org/holder","retrieved_at":"2026-01-01T00:00:00Z"}],
        "profile":{"measurements":[{"dimension":"gauge_length_mm","value":75.0,"source":0}]}
    }))
    .unwrap();
    store
        .publish(write("loose-spec"), "H1", 0, &spec)
        .await
        .unwrap();
    let view = store.fusion_document(&id, None).await.unwrap();
    assert_eq!(view.matches[1].state, MatchState::Conflict);
    assert!(view.matches[1].product.is_none());
}

#[test]
fn fusion_kit_members_are_not_quantities_aliases_or_unverified_specs() {
    let kit = stock("kit", Kind::ToolSet, 1);
    let mut sheet = kit_sheet(&kit.product, 64.0);
    sheet.validate().unwrap();
    let mut wire = serde_json::to_value(&sheet).unwrap();
    wire["profile"]["kit_holders"][0]["quantity"] = json!(2);
    assert!(serde_json::from_value::<Sheet>(wire).is_err());
    for gauge in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let mut bad = sheet.clone();
        bad.profile.kit_holders[0].gauge_length_mm = gauge;
        assert!(bad.validate().is_err());
    }
    for index in [0, 1] {
        let mut bad = sheet.clone();
        bad.sources[index].authority = crate::catalog::Authority::Distributor;
        assert!(bad.validate().is_err());
    }
    let mut bad = sheet.clone();
    bad.profile.kit_holders[0].part_number = "H2".into();
    assert!(bad.validate().is_err());
    let mut bad = sheet.clone();
    bad.product.kind = Kind::Holder;
    assert!(bad.validate().is_err());
    let mut bad = sheet.clone();
    bad.sources[1].part_number = Some("KIT".into());
    bad.profile.kit_holders[0].part_number = "KIT".into();
    assert!(bad.validate().is_err());
    let mut other = sheet.profile.kit_holders[0].clone();
    other.part_number = "h1".into();
    other.source = 2;
    sheet.profile.kit_holders.push(other);
    sheet.sources.push(sheet.sources[1].clone());
    sheet.sources[2].part_number = Some("h1".into());
    assert!(sheet.validate().is_err());
}
