use super::*;
use crate::catalog::{FitQuery, Identity, Sheet};
use serde_json::{Value, json};

fn sheet(product: &Product, profile: Value) -> Sheet {
    serde_json::from_value(json!({
        "product":Identity::from(product),
        "sources":[{"authority":"manufacturer","title":"Example catalog",
            "part_number":product.part_number,"url":"https://example.org/catalog",
            "retrieved_at":"2026-01-01T00:00:00Z"}],
        "profile":profile,
    }))
    .unwrap()
}
fn cutter(product: &Product) -> Sheet {
    sheet(
        product,
        json!({"measurements":[{"dimension":"cutting_diameter_mm","value":6.0,"source":0},
        {"dimension":"cutting_length_mm","value":32,"source":0}]}),
    )
}

#[test]
fn catalog_does_not_claim_another_sku_or_cam_machine_as_exact_evidence() {
    let product = stock("A", Kind::Drill, 1).product;
    let mut wrong = cutter(&product);
    wrong.sources[0].part_number = Some("B".into());
    assert!(wrong.validate().is_err());
    let mut cam = sheet(
        &product,
        json!({"supported_models":[{"model":"Test mill","source":0}]}),
    );
    cam.sources[0].authority = crate::catalog::Authority::CamLibrary;
    assert!(cam.validate().is_err());
}

#[test]
fn catalog_rejects_mixed_dimensions_bad_sources_and_unsafe_file_names() {
    let product = stock("A", Kind::Vise, 1).product;
    for measurements in [
        json!([{"dimension":"clamping_min_mm","value":10,"source":0},{"dimension":"clamping_max_mm","value":5,"source":0}]),
        json!([{"dimension":"max_torque_nm","value":20,"source":1}]),
        json!([{"dimension":"force_at_max_torque_n","value":1200,"source":0}]),
        json!([{"dimension":"flutes","value":2.5,"source":0}]),
        json!([{"dimension":"length_mm","value":30,"source":0},{"dimension":"length_mm","value":3,"source":0}]),
    ] {
        assert!(
            sheet(&product, json!({"measurements":measurements}))
                .validate()
                .is_err()
        );
    }
    let mut spec = cutter(&product);
    spec.sources[0].url = Some("https://example.org/signed?key=private".into());
    assert!(spec.validate().is_err());
    spec.sources[0].url = Some("https://example.org".into());
    for name in [
        "../a.step",
        "/a.step",
        "a.PDF",
        "a.step.html",
        "a\\b.step",
        ".step",
    ] {
        spec.files = serde_json::from_value(
            json!([{"name":name,"label":"Example","scope":"part","source":0,
            "file":{"format":"step","bytes":123,"sha256":"0".repeat(64)}}]),
        )
        .unwrap();
        assert!(spec.validate().is_err());
    }
}

#[tokio::test]
async fn catalog_revisions_are_independent_idempotent_and_stale_after_a_relabel() {
    let (_dir, store) = setup().await;
    let item = create(&store, "bit", Kind::Drill, 1).await;
    let first = cutter(&item.product);
    let mut second = first.clone();
    second.profile.measurements[0].value = 8.0;
    assert_eq!(store.catalog("bit").await.unwrap().revision, 0);
    let a = store.publish(write("one"), "bit", 0, &first).await.unwrap();
    assert_eq!(
        store
            .publish(write("again"), "bit", 1, &first)
            .await
            .unwrap()
            .sequence,
        a.sequence
    );
    assert!(matches!(
        store.publish(write("two"), "bit", 0, &second).await,
        Err(Revision)
    ));
    assert!(matches!(
        store.publish(write("one"), "bit", 1, &second).await,
        Err(Conflict(_))
    ));
    let b = store
        .publish(write("two"), "bit", 1, &second)
        .await
        .unwrap();
    assert_eq!(
        store
            .publish(write("one"), "bit", 0, &first)
            .await
            .unwrap()
            .sequence,
        a.sequence
    );
    assert_eq!(store.catalog("bit").await.unwrap().revision, b.revision);
    let page = store.catalog_changes(0, 1).await.unwrap();
    assert!(page.has_more);
    assert_eq!(page.entries[0].sheet, first);
    let end = store.catalog_changes(page.next_cursor, 1).await.unwrap();
    assert!(!end.has_more);
    assert_eq!(end.entries[0].sheet, second);
    assert_eq!(store.get(&item.id).await.unwrap(), item);
    assert_eq!(store.snapshot(&Filter::default()).await.unwrap().cursor, 1);
    let query = FitQuery {
        drill_mm: Some(8.),
        ..Default::default()
    };
    assert_eq!(store.fit(&query).await.unwrap().candidates.len(), 1);
    let too_little = store
        .fit(&FitQuery {
            depth_mm: Some(10.),
            ..query.clone()
        })
        .await
        .unwrap();
    assert_eq!(too_little.unchecked, 1); // flute length is not rated depth
    assert!(too_little.candidates.is_empty());
    let mut new = item.product.clone();
    new.part_number = Some("NEW".into());
    store
        .revise(write("relabel"), "bit", 1, &new)
        .await
        .unwrap();
    let result = store.catalog("bit").await.unwrap();
    assert!(result.stale && result.entry.is_none());
    assert!(store.fit(&query).await.unwrap().candidates.is_empty());
    assert!(matches!(
        store.publish(write("oops"), "bit", 2, &first).await,
        Err(Conflict(_))
    ));
    assert_eq!(
        store
            .publish(write("fixed"), "bit", 2, &cutter(&new))
            .await
            .unwrap()
            .revision,
        3
    );
}

#[tokio::test]
async fn catalog_screens_clamp_ranges_and_only_opposite_interfaces() {
    let (_dir, store) = setup().await;
    for (id, kind, side, size) in [
        ("vise", Kind::Vise, "presents", 52),
        ("vise2", Kind::Vise, "presents", 52),
        ("plate", Kind::Plate, "accepts", 52),
        ("large", Kind::Plate, "accepts", 96),
    ] {
        let p = create(&store, id, kind, 2).await.product;
        let spec = sheet(
            &p,
            json!({
                "connections":[{"side":side,"interface":{"system":"quick_point","grid_mm":size,"stud_mm":16},"source":0}],
                "measurements":[{"dimension":"clamping_min_mm","value":0,"source":0},{"dimension":"clamping_max_mm","value":75,"source":0}],
            }),
        );
        store
            .publish(write(&format!("publish-{id}")), id, 0, &spec)
            .await
            .unwrap();
    }
    let query = FitQuery {
        with_product: Some("vise".into()),
        ..Default::default()
    };
    let mates = store.fit(&query).await.unwrap();
    assert_eq!(mates.candidates.len(), 1);
    assert_eq!(mates.candidates[0].product.id, "plate");
    assert_eq!(mates.unchecked, 0);
    for (width, count) in [(0.5, 2), (75.0, 2), (75.001, 0)] {
        let q = FitQuery {
            stock_mm: Some(width),
            ..Default::default()
        };
        assert_eq!(store.fit(&q).await.unwrap().candidates.len(), count);
    }
    for q in [
        FitQuery::default(),
        FitQuery {
            stock_mm: Some(5.),
            ..query.clone()
        },
        FitQuery {
            drill_mm: Some(f64::NAN),
            ..Default::default()
        },
    ] {
        assert!(store.fit(&q).await.is_err());
    }
}

#[tokio::test]
async fn catalog_never_uses_stale_machine_enrollment() {
    let (_dir, store) = setup().await;
    let directory = store.directory();
    directory
        .from_bridge(
            serde_json::from_value(
                json!({"machines":[{"id":"mill","name":"Mill","model":"V3","available":false}]}),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let p = create(&store, "holder", Kind::Holder, 1).await.product;
    store
        .publish(
            write("profile"),
            "holder",
            0,
            &sheet(&p, json!({"supported_models":[{"model":"V3","source":0}]})),
        )
        .await
        .unwrap();
    let machine = FitQuery {
        machine_id: Some("mill".into()),
        ..Default::default()
    };
    let product = FitQuery {
        with_product: Some("holder".into()),
        ..Default::default()
    };
    assert_eq!(store.fit(&machine).await.unwrap().candidates.len(), 1);
    assert_eq!(store.fit(&product).await.unwrap().machines.len(), 1);
    directory
        .from_bridge(serde_json::from_value(json!({"machines":[],"unavailable":true})).unwrap())
        .await
        .unwrap();
    assert!(store.fit(&machine).await.is_err());
    assert!(store.fit(&product).await.unwrap().machines.is_empty());
}

#[tokio::test]
async fn catalog_keeps_measured_stock_when_another_receipt_is_missing_a_count() {
    let (_dir, store) = setup().await;
    let mut unknown = line(1);
    unknown.quantity = None;
    let mut batch = RampBatch {
        lines: vec![unknown, line(2)],
    };
    for l in &mut batch.lines {
        l.kind = Kind::Drill;
    }
    let preview = store.preview(&batch).await.unwrap();
    store
        .import(
            write("batch"),
            &Apply {
                batch,
                review: preview.review,
            },
        )
        .await
        .unwrap();
    let product = store.get(&preview.lines[0].item_id).await.unwrap().product;
    store
        .publish(write("spec"), &product.id, 0, &cutter(&product))
        .await
        .unwrap();
    let fit = store
        .fit(&FitQuery {
            drill_mm: Some(6.),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(fit.candidates[0].available, 5);
}
