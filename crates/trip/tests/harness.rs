//! The agent loop against a scripted model server: what ends a turn, the plan gate, chat
//! memory across requests, and a server that answers in prose.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use trip::agent::{self, Ui};
use trip::session::Session;

/// One scripted model turn.
enum Turn {
    Call(&'static str, Value),
    Text(&'static str),
}

/// Serves `turns` in order as streamed chat completions; returns the base URL and the
/// request bodies it received.
fn server(turns: Vec<Turn>) -> (String, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for (turn, stream) in turns.into_iter().zip(listener.incoming()) {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            log.lock().unwrap().push(serde_json::from_slice::<Value>(&body).unwrap());
            let chunk = match turn {
                Turn::Call(name, args) => json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c",
                    "type": "function", "function": {"name": name, "arguments": args.to_string()}}]}}]}),
                Turn::Text(t) => json!({"choices": [{"delta": {"content": t}}]}),
            };
            let out = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {chunk}\n\ndata: [DONE]\n\n"
            );
            stream.write_all(out.as_bytes()).unwrap();
        }
    });
    (url, seen)
}

struct Quiet;

impl Ui for Quiet {
    fn text(&mut self, _: &str) {}
    fn step(&mut self, _: &str, _: &str) {}
    fn output(&mut self, _: &str) {}
    fn note(&mut self, _: &str) {}
}

/// Runs `body` in a child test process whose home is a fresh folder (environment variables
/// can't be changed safely inside a running test), and fails if it fails.
fn isolated(name: &str, body: impl FnOnce()) {
    if std::env::var_os("TRIP_HARNESS_CHILD").is_some() {
        body();
        return;
    }
    let home = std::env::temp_dir().join(format!("trip-harness-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env("TRIP_HARNESS_CHILD", "1")
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&home);
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Points this (child) process's model at `url`.
fn use_server(url: &str) {
    let dir = std::path::PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap()).join("tripppin");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("ai"), format!("url={url}\nmodel=test\nkey=\n")).unwrap();
}

fn messages(body: &Value) -> String {
    body["messages"].to_string()
}

#[test]
fn a_plan_must_be_finished_before_the_task_is_reported_done() {
    isolated("a_plan_must_be_finished_before_the_task_is_reported_done", || {
        let file = std::env::temp_dir().join(format!("trip-harness-note-{}.txt", std::process::id()));
        let path = file.to_string_lossy().into_owned();
        let (url, seen) = server(vec![
            Turn::Call("plan", json!({"steps": ["write the file", "read it back"]})),
            // Too early: the gate refuses it and names step 1.
            Turn::Call("reply", json!({"message": "All done!"})),
            Turn::Call("write_file", json!({"path": path, "content": "hi"})),
            Turn::Call("done", json!({"step": 1, "check": "write_file said it wrote 2 bytes"})),
            Turn::Call("read_file", json!({"path": path})),
            Turn::Call("done", json!({"step": 2, "check": "it reads hi"})),
            Turn::Call("reply", json!({"message": "Wrote the file and checked it reads hi."})),
        ]);
        use_server(&url);
        let mut s = Session::new("test");
        s.ask("write hi to a file and check it");
        let done = agent::run(&mut s, &AtomicBool::new(false), &mut Quiet).unwrap();
        assert_eq!(done.answer, "Wrote the file and checked it reads hi.");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "hi");
        let bodies = seen.lock().unwrap();
        assert_eq!(bodies.len(), 7);
        assert!(messages(&bodies[2]).contains("Not sent: step 1 of your plan (write the file)"));
        assert!(bodies.iter().all(|b| b["tool_choice"] == "required"));
        assert!(s.plan.iter().all(|p| p.done));
        let _ = std::fs::remove_file(file);
    });
}

#[test]
fn the_gate_gives_way_so_a_stuck_model_can_still_answer() {
    isolated("the_gate_gives_way_so_a_stuck_model_can_still_answer", || {
        let (url, seen) = server(vec![
            Turn::Call("plan", json!({"steps": ["a", "b"]})),
            Turn::Call("reply", json!({"message": "one"})),
            Turn::Call("reply", json!({"message": "two"})),
            Turn::Call("reply", json!({"message": "I couldn't do step a."})),
        ]);
        use_server(&url);
        let mut s = Session::new("test");
        s.ask("do a then b");
        let done = agent::run(&mut s, &AtomicBool::new(false), &mut Quiet).unwrap();
        assert_eq!(done.answer, "I couldn't do step a.");
        assert_eq!(seen.lock().unwrap().len(), 4);
    });
}

#[test]
fn a_chat_remembers_earlier_requests_and_prose_counts_as_a_reply() {
    isolated("a_chat_remembers_earlier_requests_and_prose_counts_as_a_reply", || {
        let (url, seen) = server(vec![
            Turn::Call("reply", json!({"message": "Nice to meet you, Ann."})),
            // A server that ignores tool_choice: its prose is the reply.
            Turn::Text("Your name is Ann."),
        ]);
        use_server(&url);
        let mut s = Session::new("tui");
        s.ask("my name is Ann");
        assert_eq!(agent::run(&mut s, &AtomicBool::new(false), &mut Quiet).unwrap().answer, "Nice to meet you, Ann.");
        s.ask("what's my name?");
        assert_eq!(agent::run(&mut s, &AtomicBool::new(false), &mut Quiet).unwrap().answer, "Your name is Ann.");
        let bodies = seen.lock().unwrap();
        let second = messages(&bodies[1]);
        assert!(second.contains("my name is Ann") && second.contains("Nice to meet you, Ann."));
    });
}
