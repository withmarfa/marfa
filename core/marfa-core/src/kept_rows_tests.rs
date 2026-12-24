use std::sync::Arc;

use serde_json::{Map, Value, json};

use crate::kept_rows::{self, Base};
use crate::model::{BlockedReason, Verdict};
use crate::row_writes::Op;
use crate::scripted::{self, Answer, Scripted, certified};
use crate::{Core, store};

const PATH: &str = "/items/item/tables/steps/rows";
const R: &str = "019a5b1e-7c41-7d2e-9f3a-5b8c2d4e6f70";
const AT: &str = "2026-11-19T11:00:00.000Z";

fn values(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

fn print(value: Value) -> String {
    crate::fingerprints::of_row(&values(value))
}

fn copy(server: &Scripted) -> Arc<Core> {
    let core = crate::stop_tests::copy(server);
    {
        let conn = core.conn().unwrap();
        store::upsert_item(
            &conn,
            &store::testing::note("item", "T", "", "2026-11-19T09:00:00.000Z"),
            None,
            &marfa_rules::catalog::Indexing::default(),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO item_tables (item_id, name, state) VALUES ('item', 'steps', 'whole')",
            [],
        )
        .unwrap();
    }
    core
}

/// Queues `op` as a recovery fill keeps it, against `base`.
fn kept(core: &Core, op: Op, base: &Base) -> String {
    let conn = core.conn().unwrap();
    let id = op.id().to_string();
    let write = crate::row_writes::keep(&conn, "item", "steps", &[op])
        .unwrap()
        .remove(0);
    kept_rows::record(&conn, &write, &id, base, false).unwrap();
    write
}

fn taken(results: Value) -> Answer {
    certified(scripted::json(
        200,
        &json!({ "batch": "019a5b1e-9c33-7e5f-8a6b-7c8d9e0f1a2b", "last_activity_at": AT, "results": results })
            .to_string(),
    ))
}

fn refused(status: u16, code: &str, details: Value) -> Answer {
    certified(scripted::json(
        status,
        &json!({ "error": { "code": code, "message": "scripted", "details": details } })
            .to_string(),
    ))
}

fn sent(server: &Scripted) -> Vec<(Value, Option<String>)> {
    server
        .seen(PATH)
        .iter()
        .map(|seen| {
            let body: Value = serde_json::from_slice(&seen.body).unwrap();
            (body["operations"].clone(), seen.idempotency_key.clone())
        })
        .collect()
}

fn state(core: &Core, id: &str) -> (Option<Verdict>, Option<String>) {
    let write = store::queued_write(&core.conn().unwrap(), id)
        .unwrap()
        .unwrap();
    (write.verdict, write.reason)
}

fn blocked() -> (Option<Verdict>, Option<String>) {
    (
        Some(Verdict::Blocked),
        Some(BlockedReason::ServerRestored.as_str().into()),
    )
}

fn proven(version: i64, row: Value) -> Base {
    Base {
        version,
        fingerprint: Some(print(row)),
        ..Base::default()
    }
}

#[test]
fn a_kept_row_write_names_the_row_inspected_and_a_change_since_keeps_it_blocked_on_the_row_the_answer_gives()
 {
    let server = Scripted::start();
    let core = copy(&server);
    let put = Op::Put {
        id: R.into(),
        values: values(json!({ "count": 9 })),
    };
    let write = kept(&core, put, &proven(3, json!({ "count": 1 })));
    assert_eq!(state(&core, &write), blocked());
    core.drain().unwrap();
    assert!(
        sent(&server).is_empty(),
        "a kept write went before its release"
    );

    assert!(core.release(&write).unwrap());
    let theirs = print(json!({ "count": 4 }));
    server.on(
        PATH,
        vec![refused(
            409,
            "row_changed",
            json!({ "operation": 0, "rows": [{ "operation": 0, "id": R, "version": 4, "fingerprint": theirs }] }),
        )],
    );
    core.drain().unwrap();
    assert_eq!(
        sent(&server)[0].0,
        json!([{ "op": "put", "id": R, "values": { "count": 9 }, "version": 3, "fingerprint": print(json!({ "count": 1 })) }])
    );
    assert_eq!(
        state(&core, &write),
        blocked(),
        "device/restored-rows-changed"
    );

    assert_eq!(
        core.release_reason(BlockedReason::ServerRestored).unwrap(),
        0,
        "a release of every blocked write sent a write over another writer's change"
    );
    assert!(core.release(&write).unwrap());
    server.on(
        PATH,
        vec![taken(json!([{ "id": R, "outcome": "replaced" }]))],
    );
    core.drain().unwrap();
    let sends = sent(&server);
    assert_eq!(
        sends[1].0,
        json!([{ "op": "put", "id": R, "values": { "count": 9 }, "version": 4, "fingerprint": theirs }]),
        "device/restored-rows-changed-base"
    );
    assert_ne!(sends[0].1, sends[1].1, "the refused key was sent again");
    assert_eq!(state(&core, &write).0, Some(Verdict::Accepted));
}

#[test]
fn a_kept_patch_of_a_row_gone_since_is_kept_blocked_and_sent_again_as_a_put_of_the_whole_row() {
    let server = Scripted::start();
    let core = copy(&server);
    let whole = json!({ "count": 1, "note": "mine" });
    let patch = Op::Patch {
        id: R.into(),
        values: values(json!({ "note": "mine" })),
    };
    let base = Base {
        whole: Some(values(whole.clone())),
        ..proven(3, json!({ "count": 1 }))
    };
    let write = kept(&core, patch, &base);
    assert!(core.release(&write).unwrap());
    server.on(
        PATH,
        vec![refused(
            404,
            "row_not_found",
            json!({ "operation": 0, "id": R }),
        )],
    );
    core.drain().unwrap();
    assert_eq!(
        state(&core, &write),
        blocked(),
        "device/restored-rows-patch-gone"
    );

    assert_eq!(
        core.release_reason(BlockedReason::ServerRestored).unwrap(),
        1,
        "a row recorded absent is no other writer's change"
    );
    server.on(
        PATH,
        vec![taken(json!([{ "id": R, "outcome": "created" }]))],
    );
    core.drain().unwrap();
    assert_eq!(
        sent(&server)[1].0,
        json!([{ "op": "put", "id": R, "values": whole, "version": 0 }]),
        "device/restored-rows-release-absent"
    );
    assert_eq!(state(&core, &write).0, Some(Verdict::Accepted));
}

#[test]
fn a_put_of_a_partly_readable_row_the_server_lacks_is_kept_blocked_and_never_sent() {
    for partial in [false, true] {
        let server = Scripted::start();
        let core = copy(&server);
        let put = Op::Put {
            id: R.into(),
            values: values(json!({ "count": 1 })),
        };
        let write = kept(
            &core,
            put,
            &Base {
                partial,
                ..Base::default()
            },
        );
        assert!(core.release(&write).unwrap());
        server.on(
            PATH,
            vec![taken(json!([{ "id": R, "outcome": "created" }]))],
        );
        core.drain().unwrap();
        if !partial {
            // The witness: a whole row the server lacks is put back naming it absent.
            assert_eq!(
                sent(&server)[0].0,
                json!([{ "op": "put", "id": R, "values": { "count": 1 }, "version": 0 }])
            );
            continue;
        }
        assert!(
            sent(&server).is_empty(),
            "device/restored-rows-absent-partial"
        );
        assert_eq!(state(&core, &write), blocked());
        let held: Vec<(String, String)> = core
            .conn()
            .unwrap()
            .prepare("SELECT id, body FROM table_rows")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            held,
            vec![(R.to_string(), r#"{"count":1}"#.to_string())],
            "the copy no longer shows the row kept"
        );
    }
}

#[test]
fn a_kept_write_to_a_row_holding_a_withheld_value_names_its_version_and_the_values_the_key_may_read()
 {
    let server = Scripted::start();
    let core = copy(&server);
    let readable = json!({ "count": 2, "note": "theirs" });
    let base = Base {
        version: 5,
        expect: Some(values(readable)),
        ..Base::default()
    };
    let patch = Op::Patch {
        id: R.into(),
        values: values(json!({ "note": "mine" })),
    };
    let delete = Op::Delete {
        id: "019a5b1e-7c41-7d2e-9f3a-5b8c2d4e6f71".into(),
        version: None,
    };
    let patched = kept(&core, patch, &base);
    // A later kept write goes ahead of the kept writes queued before it.
    let deleted = kept(&core, delete, &base);
    let put = kept_rows::shaped(
        Op::Put {
            id: R.into(),
            values: values(json!({ "count": 3 })),
        },
        &base,
    );
    assert_eq!(
        put,
        Op::Patch {
            id: R.into(),
            values: values(json!({ "count": 3, "note": null })),
        },
        "device/restored-rows-release-withheld: a put goes as a patch of the columns the key may read"
    );
    for write in [&patched, &deleted] {
        assert!(core.release(write).unwrap());
    }
    server.on(
        PATH,
        vec![
            taken(json!([{ "id": "019a5b1e-7c41-7d2e-9f3a-5b8c2d4e6f71", "outcome": "deleted" }])),
            taken(json!([{ "id": R, "outcome": "patched" }])),
        ],
    );
    core.drain().unwrap();
    let sends: Vec<Value> = sent(&server).into_iter().map(|(ops, _)| ops).collect();
    assert_eq!(
        sends,
        vec![
            json!([{ "op": "delete", "id": "019a5b1e-7c41-7d2e-9f3a-5b8c2d4e6f71", "version": 5, "expect": { "count": 2, "note": "theirs" } }]),
            json!([{ "op": "patch", "id": R, "values": { "note": "mine" }, "version": 5, "expect": { "note": "theirs" } }]),
        ],
        "device/restored-rows-release-withheld and -delete-withheld"
    );
}

#[test]
fn a_kept_delete_of_a_row_another_writer_removed_since_is_done_with_nothing_more_sent() {
    let server = Scripted::start();
    let core = copy(&server);
    let delete = Op::Delete {
        id: R.into(),
        version: None,
    };
    let write = kept(&core, delete, &proven(3, json!({ "count": 1 })));
    assert!(core.release(&write).unwrap());
    server.on(
        PATH,
        vec![refused(
            409,
            "row_changed",
            json!({ "operation": 0, "rows": [{ "operation": 0, "id": R, "version": null, "fingerprint": null }] }),
        )],
    );
    core.drain().unwrap();
    assert_eq!(state(&core, &write).0, Some(Verdict::Accepted));
    core.drain().unwrap();
    assert_eq!(sent(&server).len(), 1);
}

#[test]
fn a_partly_readable_row_a_404_records_absent_goes_in_a_kept_write_of_its_own_and_the_others_are_sent()
 {
    const B: &str = "019a5b1e-7c41-7d2e-9f3a-5b8c2d4e6f7b";
    let server = Scripted::start();
    let core = copy(&server);
    let partly = Base {
        whole: Some(values(json!({ "count": 1 }))),
        partial: true,
        ..proven(3, json!({ "count": 1, "ref": "x" }))
    };
    let write = {
        let conn = core.conn().unwrap();
        let ops = [
            Op::Patch {
                id: R.into(),
                values: values(json!({ "count": 10 })),
            },
            Op::Patch {
                id: B.into(),
                values: values(json!({ "count": 20 })),
            },
        ];
        let write = crate::row_writes::keep(&conn, "item", "steps", &ops)
            .unwrap()
            .remove(0);
        kept_rows::record(&conn, &write, R, &partly, false).unwrap();
        kept_rows::record(&conn, &write, B, &proven(5, json!({ "count": 2 })), false).unwrap();
        write
    };
    assert!(core.release(&write).unwrap());
    server.on(
        PATH,
        vec![refused(
            404,
            "row_not_found",
            json!({ "operation": 0, "id": R }),
        )],
    );
    core.drain().unwrap();
    assert_eq!(state(&core, &write), blocked());

    assert_eq!(
        core.release_reason(BlockedReason::ServerRestored).unwrap(),
        2
    );
    server.on(
        PATH,
        vec![taken(json!([{ "id": B, "outcome": "patched" }]))],
    );
    core.drain().unwrap();
    let sends = sent(&server);
    assert_eq!(
        sends.get(1).map(|send| send.0.clone()),
        Some(
            json!([{ "op": "patch", "id": B, "values": { "count": 20 }, "version": 5, "fingerprint": print(json!({ "count": 2 })) }])
        ),
        "the row the copy holds whole waited on the one it holds partly"
    );
    assert_eq!(sends.len(), 2, "device/restored-rows-absent-partial");
    assert_eq!(state(&core, &write).0, Some(Verdict::Accepted));
    let left: Vec<(String, String)> = core
        .conn()
        .unwrap()
        .prepare(
            "SELECT q.verdict || ' ' || q.reason, l.id FROM queue q JOIN rows_laid l ON l.write_id = q.id
              WHERE q.verdict = 'blocked'",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        left,
        vec![("blocked server_restored".into(), R.to_string())]
    );
}

#[test]
fn a_kept_row_write_queued_before_the_store_kept_bases_names_the_row_the_copy_holds_beneath_it() {
    const B: &str = "019a5b1e-7c41-7d2e-9f3a-5b8c2d4e6f7b";
    for rebuilt in [false, true] {
        let server = Scripted::start();
        let core = copy(&server);
        let write = {
            let conn = core.conn().unwrap();
            crate::tables::hold_row(
                &conn,
                "item",
                "steps",
                R,
                &crate::tables::RowState {
                    values: &values(json!({ "count": 1 })),
                    withheld: &[],
                    updated_at: AT,
                    version: Some(3),
                },
            )
            .unwrap();
            let ops = [
                Op::Put {
                    id: R.into(),
                    values: values(json!({ "count": 9 })),
                },
                Op::Put {
                    id: B.into(),
                    values: values(json!({ "count": 2 })),
                },
            ];
            let write = crate::row_writes::keep(&conn, "item", "steps", &ops)
                .unwrap()
                .remove(0);
            crate::row_writes::flush(&conn).unwrap();
            if rebuilt {
                let queued = store::queued_write(&conn, &write).unwrap().unwrap();
                kept_rows::rebuild(&conn, &queued).unwrap();
            }
            write
        };
        assert_eq!(state(&core, &write), blocked());
        assert!(core.release(&write).unwrap());
        server.on(
            PATH,
            vec![taken(json!([
                { "id": R, "outcome": "replaced" },
                { "id": B, "outcome": "created" },
            ]))],
        );
        core.drain().unwrap();
        let sends = sent(&server);
        if !rebuilt {
            // The witness: with no base the write goes as queued, naming nothing.
            assert_eq!(
                sends[0].0,
                json!([
                    { "op": "put", "id": R, "values": { "count": 9 } },
                    { "op": "put", "id": B, "values": { "count": 2 } },
                ])
            );
            continue;
        }
        assert_eq!(
            sends[0].0,
            json!([
                { "op": "put", "id": R, "values": { "count": 9 }, "version": 3, "fingerprint": print(json!({ "count": 1 })) },
                { "op": "put", "id": B, "values": { "count": 2 }, "version": 0 },
            ])
        );
    }
}

#[test]
fn a_released_row_write_with_a_base_that_does_not_read_is_held_and_then_sends_only_that_row_unguarded()
 {
    const OTHER: &str = "019a5b1e-7c41-7d2e-9f3a-5b8c2d4e6f71";
    let server = Scripted::start();
    let core = copy(&server);
    let write = {
        let conn = core.conn().unwrap();
        let ops = [R, OTHER].map(|id| Op::Put {
            id: id.into(),
            values: values(json!({ "count": 9 })),
        });
        let write = crate::row_writes::keep(&conn, "item", "steps", &ops)
            .unwrap()
            .remove(0);
        for id in [R, OTHER] {
            let base = proven(3, json!({ "count": 1 }));
            kept_rows::record(&conn, &write, id, &base, false).unwrap();
        }
        conn.execute("UPDATE row_bases SET expect = '{' WHERE id = ?1", [OTHER])
            .unwrap();
        write
    };
    assert!(core.release(&write).unwrap());
    assert_eq!(core.drain().unwrap().held, 1);
    assert!(sent(&server).is_empty());
    assert_eq!(
        state(&core, &write).1.as_deref(),
        Some(BlockedReason::RecordUnread.as_str())
    );

    assert!(core.release(&write).unwrap());
    server.on(
        PATH,
        vec![taken(json!([
            { "id": R, "version": 4, "outcome": "updated" },
            { "id": OTHER, "version": 4, "outcome": "updated" }
        ]))],
    );
    core.drain().unwrap();
    assert_eq!(
        sent(&server)[0].0,
        json!([
            { "op": "put", "id": R, "values": { "count": 9 }, "version": 3, "fingerprint": print(json!({ "count": 1 })) },
            { "op": "put", "id": OTHER, "values": { "count": 9 } }
        ])
    );
}

const GONE: &str = "019a5b1e-7c41-7d2e-9f3a-5b8c2d4e6f71";

/// Releases a kept write that puts `R`, whose base reads, and patches `GONE`, whose base does not, until the server answers that `GONE` is not there.
fn patch_without_a_base_of_a_row_gone(server: &Scripted, copy_holds: bool) -> (Arc<Core>, String) {
    let core = copy(server);
    let write = {
        let conn = core.conn().unwrap();
        if copy_holds {
            conn.execute(
                "INSERT INTO table_rows (item_id, name, id, body, updated_at, version)
                 VALUES ('item', 'steps', ?1, '{\"count\":1}', ?2, 3)",
                [GONE, AT],
            )
            .unwrap();
        }
        let ops = [
            Op::Put {
                id: R.into(),
                values: values(json!({ "count": 9 })),
            },
            Op::Patch {
                id: GONE.into(),
                values: values(json!({ "note": "mine" })),
            },
        ];
        let write = crate::row_writes::keep(&conn, "item", "steps", &ops)
            .unwrap()
            .remove(0);
        crate::row_writes::lay_table(&conn, "item", "steps").unwrap();
        for id in [R, GONE] {
            let base = proven(3, json!({ "count": 1 }));
            kept_rows::record(&conn, &write, id, &base, false).unwrap();
        }
        break_base(&conn, &write);
        write
    };
    assert!(core.release(&write).unwrap());
    assert_eq!(core.drain().unwrap().held, 1);
    assert!(core.release(&write).unwrap());
    server.on(
        PATH,
        vec![refused(
            404,
            "row_not_found",
            json!({ "operation": 1, "id": GONE }),
        )],
    );
    core.drain().unwrap();
    assert_eq!(
        sent(server)[0].0,
        json!([guarded_put(), { "op": "patch", "id": GONE, "values": { "note": "mine" } }])
    );
    assert_eq!(state(&core, &write), blocked());
    (core, write)
}

fn break_base(conn: &rusqlite::Connection, write: &str) {
    let broken = conn
        .execute(
            "UPDATE row_bases SET expect = '{' WHERE write_id = ?1 AND id = ?2",
            [write, GONE],
        )
        .unwrap();
    assert_eq!(broken, 1);
}

fn guarded_put() -> Value {
    json!({ "op": "put", "id": R, "values": { "count": 9 }, "version": 3, "fingerprint": print(json!({ "count": 1 })) })
}

#[test]
fn a_patch_sent_without_a_base_of_a_row_gone_goes_on_the_next_release_as_a_put_of_the_whole_row() {
    let server = Scripted::start();
    let (core, write) = patch_without_a_base_of_a_row_gone(&server, true);
    assert!(core.release(&write).unwrap());
    server.on(
        PATH,
        vec![taken(json!([
            { "id": R, "version": 4, "outcome": "replaced" },
            { "id": GONE, "version": 1, "outcome": "created" }
        ]))],
    );
    core.drain().unwrap();
    assert_eq!(
        sent(&server)[1].0,
        json!([
            guarded_put(),
            { "op": "put", "id": GONE, "values": { "count": 1, "note": "mine" }, "version": 0 }
        ]),
        "device/restored-rows-patch-gone"
    );
    assert_eq!(state(&core, &write).0, Some(Verdict::Accepted));
}

#[test]
fn a_patch_sent_without_a_base_of_a_row_gone_that_the_copy_lacks_holds_up_no_other_row() {
    let server = Scripted::start();
    let (core, write) = patch_without_a_base_of_a_row_gone(&server, false);
    assert_eq!(
        core.release_reason(BlockedReason::ServerRestored).unwrap(),
        2
    );
    server.on(
        PATH,
        vec![taken(
            json!([{ "id": R, "version": 4, "outcome": "replaced" }]),
        )],
    );
    core.drain().unwrap();
    let sends = sent(&server);
    assert_eq!(sends.len(), 2, "device/restored-rows-absent-partial");
    assert_eq!(sends[1].0, json!([guarded_put()]));
    assert_eq!(state(&core, &write).0, Some(Verdict::Accepted));
    let left: Vec<(Value, Option<String>)> = store::queued_writes(&core.conn().unwrap())
        .unwrap()
        .into_iter()
        .filter(|queued| queued.verdict == Some(Verdict::Blocked))
        .map(|queued| (queued.body["operations"].clone(), queued.reason))
        .collect();
    assert_eq!(
        left,
        vec![(
            json!([{ "op": "patch", "id": GONE, "values": { "note": "mine" } }]),
            blocked().1
        )]
    );
}

#[test]
fn a_base_recorded_after_a_row_went_without_one_is_held_again_where_it_does_not_read() {
    let server = Scripted::start();
    let (core, write) = patch_without_a_base_of_a_row_gone(&server, true);
    break_base(&core.conn().unwrap(), &write);
    assert!(core.release(&write).unwrap());
    assert_eq!(core.drain().unwrap().held, 1);
    assert_eq!(sent(&server).len(), 1);
    assert_eq!(
        state(&core, &write).1.as_deref(),
        Some(BlockedReason::RecordUnread.as_str())
    );
}
