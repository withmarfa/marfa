use super::*;

#[test]
fn a_time_cleared_as_its_create_is_marked_sent_does_not_go_out() {
    let server = crate::scripted::Scripted::start();
    let (_dir, core) = deleting(&server, &[]);
    let created_at = "2026-01-02T00:00:00.000Z";
    let made = core
        .create_item(&crate::model::Draft {
            r#type: "core.note".into(),
            properties: json!({ "title": "A" }).as_object().unwrap().clone(),
            occurred_at: Some("2020-05-05T00:00:00.000Z".into()),
            ..Default::default()
        })
        .unwrap();
    let id = made.item_id.clone().unwrap();
    let mut body: serde_json::Value = serde_json::from_str(&crate::scripted::item_payload(
        "item.created",
        &id,
        "core.note",
        1,
    ))
    .unwrap();
    body["listed"] = true.into();
    body["item"]["created_at"] = created_at.into();
    body["item"]["occurred_at"] = created_at.into();
    server.on(
        "/items",
        vec![crate::scripted::json(201, &body.to_string())],
    );
    server.on(
        &format!("/items/{id}"),
        vec![crate::scripted::certified(crate::scripted::json(
            200,
            &body.to_string(),
        ))],
    );
    let point = format!("drain-sending:{}", made.id);
    crate::fault::arm(&point);
    std::thread::scope(|scope| {
        let drain = scope.spawn(|| core.drain());
        let began = std::time::Instant::now();
        while crate::fault::waiting(&point) == 0 {
            assert!(began.elapsed() < std::time::Duration::from_secs(10));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        core.update_item(
            &id,
            &crate::model::Edit {
                clear_occurred_at: true,
                base_version: Some(0),
                ..Default::default()
            },
        )
        .unwrap();
        crate::fault::release(&point);
        drain.join().unwrap().unwrap();
    });
    let sent: Vec<serde_json::Value> = server
        .seen("/items")
        .iter()
        .filter(|seen| !seen.body.is_empty())
        .map(|seen| serde_json::from_slice(&seen.body).unwrap())
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].get("occurred_at"),
        None,
        "the create went out with the time the person cleared"
    );
}
