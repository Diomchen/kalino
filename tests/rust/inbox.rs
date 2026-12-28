use super::*;
use std::sync::Arc;

fn event(kind: &str) -> Json {
    match json!({"kind": kind, "provider": "deepseek"}) {
        Value::Object(m) => m,
        _ => unreachable!(),
    }
}

fn kinds(got: &Json) -> Vec<(i64, String)> {
    got["events"].as_array().unwrap().iter()
        .map(|e| (e["seq"].as_i64().unwrap(), e["kind"].as_str().unwrap().to_string())).collect()
}

#[test]
fn a_core_that_starts_reads_only_what_comes_after_it() {
    let inbox = Inbox::new();
    inbox.post(event("use"));
    let first = inbox.wait(-1, 5.0);                       // at once, with none
    assert_eq!(first["seq"], json!(1));
    assert!(kinds(&first).is_empty());
    inbox.post(event("set"));
    let next = inbox.wait(1, 5.0);
    assert_eq!(kinds(&next), vec![(2, "set".to_string())]);
    assert_eq!(next["seq"], json!(2));
}

#[test]
fn a_wait_ends_when_an_event_comes_or_its_time_is_up() {
    let inbox = Arc::new(Inbox::new());
    let poster = inbox.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        poster.post(event("login"));
    });
    let started = Instant::now();
    let got = inbox.wait(0, 5.0);
    t.join().unwrap();
    assert_eq!(kinds(&got), vec![(1, "login".to_string())]);
    assert!(started.elapsed() < Duration::from_secs(2));
    let started = Instant::now();
    let none = inbox.wait(1, 0.2);
    assert!(kinds(&none).is_empty() && started.elapsed() >= Duration::from_millis(190));
    assert_eq!(none["seq"], json!(1));
}

#[test]
fn only_the_latest_events_are_kept_and_their_numbers_go_on() {
    let inbox = Inbox::new();
    for _ in 0..(MOST + 5) {
        inbox.post(event("set"));
    }
    let all = inbox.wait(0, 0.0);
    let got = kinds(&all);
    assert_eq!(got.len(), MOST);
    assert_eq!(got.first().unwrap().0, 6);
    assert_eq!(all["seq"], json!((MOST + 5) as i64));
    assert_eq!(kinds(&inbox.wait((MOST + 3) as i64, 0.0)).len(), 2);
}
