//! `marfa device rows list --all` follows `next_cursor` until every row the
//! filter selects is read, from the server for a table the copy does not
//! hold.

#[allow(dead_code)]
#[path = "../src/door.rs"]
mod door;

#[allow(dead_code)]
#[path = "support/quiet.rs"]
mod quiet;

use std::io::Write;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use door::Answer;
use serde_json::{Value, json};

const ITEM: &str = "01900000-0000-7000-8000-0000000000aa";

fn row(number: u32) -> Value {
    json!({
        "id": format!("01900000-0000-7000-8000-{number:012}"),
        "values": { "amount": number },
        "updated_at": "2026-01-01T00:00:00.000Z",
    })
}

/// A server holding seven rows that answers the rows of `lines` three at a
/// time, each page naming where the next begins. It returns its address and
/// the query of every rows request it served.
fn serving_seven_rows() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let queries = Arc::new(Mutex::new(Vec::new()));
    let served = Arc::clone(&queries);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let request = door::read_request(&mut stream);
            let (path, query) = request
                .path()
                .split_once('?')
                .unwrap_or((request.path(), ""));
            let body = if path == format!("/items/{ITEM}/tables/lines/rows") {
                served.lock().unwrap().push(query.to_string());
                let after = query
                    .split('&')
                    .find_map(|pair| pair.strip_prefix("cursor=after-"))
                    .map_or(0, |number| number.parse::<u32>().unwrap());
                let last = (after + 3).min(7);
                json!({
                    "data": ((after + 1)..=last).map(row).collect::<Vec<_>>(),
                    "next_cursor": (last < 7).then(|| format!("after-{last}")),
                })
            } else {
                json!({ "error": { "code": "not_found", "message": path } })
            };
            let answer = Answer::json(
                if body.get("error").is_some() {
                    "404 Not Found"
                } else {
                    "200 OK"
                },
                &body.to_string(),
            );
            let extra: String = answer
                .headers
                .iter()
                .map(|(name, value)| format!("{name}: {value}\r\n"))
                .collect();
            let _ = write!(
                stream,
                "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n{}",
                answer.status,
                answer.content_type,
                answer.body.len(),
                answer.body
            );
        }
    });
    (url, queries)
}

fn marfa(home: &std::path::Path, url: &str, args: &[&str]) -> (i32, String, String) {
    let output = quiet::marfa()
        .env("HOME", home)
        .env("MARFA_API_URL", url)
        .env("MARFA_API_KEY", "marfa_k1_fixture")
        .env("MARFA_NO_KEYCHAIN", "1")
        .env("MARFA_KEYCHAIN", home.join("none"))
        .env_remove("MARFA_DB")
        .env_remove("MARFA_PROFILE")
        .args(args)
        .output()
        .unwrap();
    (
        output.status.code().unwrap(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn ids(answer: &Value) -> Vec<String> {
    answer["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn all_reads_every_page_and_without_all_only_the_first_is_read() {
    let home = std::env::temp_dir().join(format!("marfa-device-rows-all-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let store = home.join("copy.sqlite");
    let store = store.to_str().unwrap();
    let (url, queries) = serving_seven_rows();

    let (code, _, stderr) = marfa(&home, &url, &["device", "--db", store, "status"]);
    assert_eq!(code, 0, "{stderr}");
    queries.lock().unwrap().clear();

    let (code, stdout, stderr) = marfa(
        &home,
        &url,
        &[
            "device", "--db", store, "rows", "list", ITEM, "lines", "--limit", "3",
        ],
    );
    assert_eq!(code, 0, "{stderr}");
    let first: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(
        ids(&first).len(),
        3,
        "the witness: a page holds three rows and names the next"
    );
    assert_eq!(first["next_cursor"], "after-3");
    assert_eq!(queries.lock().unwrap().len(), 1);
    queries.lock().unwrap().clear();

    let (code, stdout, stderr) = marfa(
        &home,
        &url,
        &[
            "device", "--db", store, "rows", "list", ITEM, "lines", "--limit", "3", "--all",
        ],
    );
    assert_eq!(code, 0, "{stderr}");
    let every: Value = serde_json::from_str(&stdout).unwrap();
    let expected: Vec<String> = (1..=7)
        .map(|n| row(n)["id"].as_str().unwrap().into())
        .collect();
    assert_eq!(ids(&every), expected);
    assert_eq!(every["next_cursor"], Value::Null);
    assert_eq!(every["held"], false);
    let queries = queries.lock().unwrap().clone();
    assert_eq!(queries.len(), 3, "{queries:?}");
    assert!(queries.iter().all(|query| query.contains("limit=3")));
    assert!(queries[1].contains("cursor=after-3"), "{queries:?}");
    assert!(queries[2].contains("cursor=after-6"), "{queries:?}");

    let _ = std::fs::remove_dir_all(&home);
}
