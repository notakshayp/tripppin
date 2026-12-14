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
    /// An error status with a `Retry-After` of one second and this message.
    Status(u16, &'static str),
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
                Turn::Status(code, message) => {
                    let body = json!({"error": {"message": message}}).to_string();
                    let out = format!(
                        "HTTP/1.1 {code} Busy\r\nRetry-After: 1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(out.as_bytes()).unwrap();
                    continue;
                }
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
    // These fixture scripts operate on explicitly created test data.
    fn confirm(&mut self, _: &str, _: &str, _: &trip::tools::Confirm) -> trip::tools::Decision {
        trip::tools::Decision::Allow
    }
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
        // Short: a socket path must fit in about 100 bytes.
        .env("TRIPPPIN_AGENT_SOCK", std::env::temp_dir().join(format!("tripd-{}.sock", std::process::id())))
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

#[test]
fn a_large_model_may_answer_in_words_and_gets_its_own_reply_room() {
    isolated("a_large_model_may_answer_in_words_and_gets_its_own_reply_room", || {
        let file = std::env::temp_dir().join(format!("trip-harness-large-{}.txt", std::process::id()));
        let path = file.to_string_lossy().into_owned();
        let (url, seen) = server(vec![
            Turn::Call("write_file", json!({"path": path, "content": "hi"})),
            // No tool call: with tool_choice auto, prose is the answer.
            Turn::Text("Wrote it."),
        ]);
        let dir = std::path::PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap()).join("tripppin");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("ai"),
            format!("url={url}\nmodel=big\nkey=\ncontext=200000\nmax_output=16384\ntools=yes\nreasoning=yes\n"),
        )
        .unwrap();
        let mut s = Session::new("test");
        s.ask("write hi to a file");
        let done = agent::run(&mut s, &AtomicBool::new(false), &mut Quiet).unwrap();
        assert_eq!(done.answer, "Wrote it.");
        let bodies = seen.lock().unwrap();
        assert_eq!(bodies.len(), 2);
        for b in bodies.iter() {
            assert_eq!(b["tool_choice"], "auto");
            assert_eq!(b["max_tokens"], 16_384);
            // Not OpenRouter, so no `reasoning` setting is sent.
            assert!(b.get("reasoning").is_none());
            // Every tool up front, several per turn.
            assert_eq!(b["parallel_tool_calls"], true);
            assert!(b["tools"].to_string().contains("\"pkg_add\""));
        }
        // No plan and nothing dropped: the large model gets no notebook riding on its turns.
        assert!(!messages(&bodies[1]).contains("TASK NOTEBOOK"));
        let _ = std::fs::remove_file(file);
    });
}

#[test]
fn a_small_model_is_made_to_call_tools_and_gets_the_notebook() {
    isolated("a_small_model_is_made_to_call_tools_and_gets_the_notebook", || {
        let (url, seen) =
            server(vec![Turn::Call("note", json!({"text": "a fact"})), Turn::Call("reply", json!({"message": "ok"}))]);
        use_server(&url);
        let mut s = Session::new("test");
        s.ask("remember a fact");
        agent::run(&mut s, &AtomicBool::new(false), &mut Quiet).unwrap();
        let bodies = seen.lock().unwrap();
        assert!(bodies.iter().all(|b| b["tool_choice"] == "required"));
        // The context wasn't reported: a guess of 32K gives a quarter of it to the reply.
        assert!(bodies.iter().all(|b| b["max_tokens"] == 8_192));
        assert!(messages(&bodies[1]).contains("TASK NOTEBOOK"));
    });
}

#[test]
fn a_small_model_loads_skills_and_edits_files_in_place() {
    isolated("a_small_model_loads_skills_and_edits_files_in_place", || {
        let file = std::env::temp_dir().join(format!("trip-harness-edit-{}.txt", std::process::id()));
        std::fs::write(&file, "a = 1\nb = 2\n").unwrap();
        let path = file.to_string_lossy().into_owned();
        let (url, seen) = server(vec![
            Turn::Call("load_skill", json!({"name": "apps"})),
            Turn::Call("edit_file", json!({"path": path, "old": "b = 2", "new": "b = 3"})),
            Turn::Call("reply", json!({"message": "ok"})),
        ]);
        use_server(&url);
        let mut s = Session::new("test");
        s.ask("set b to 3");
        agent::run(&mut s, &AtomicBool::new(false), &mut Quiet).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "a = 1\nb = 3\n");
        let bodies = seen.lock().unwrap();
        let first = bodies[0]["tools"].to_string();
        assert!(!first.contains("\"pkg_add\"") && first.contains("\"load_skill\""));
        assert!(first.len() * 2 < trip::agent::tools().to_string().len(), "core tools are {} chars", first.len());
        assert!(bodies[1]["tools"].to_string().contains("\"pkg_add\""));
        assert!(bodies.iter().all(|b| b["parallel_tool_calls"] == false));
        let _ = std::fs::remove_file(file);
    });
}

#[test]
fn old_outputs_are_masked_in_epochs_keeping_errors() {
    isolated("old_outputs_are_masked_in_epochs_keeping_errors", || {
        let cmds = [
            "seq 1 200; echo boom; exit 3",
            "seq 2 201",
            "seq 3 202",
            "seq 4 203",
            "seq 5 204",
            "seq 6 205",
            "seq 7 206",
            "seq 8 207",
        ];
        // Long lines, so each output is worth masking.
        let mut turns: Vec<Turn> = cmds
            .iter()
            .map(|c| {
                let (run, rest) = c.split_once(';').unwrap_or((c, ""));
                let rest = if rest.is_empty() { String::new() } else { format!(";{rest}") };
                Turn::Call("exec", json!({"command": format!("{run} | sed 's/$/ of a long line of output/'{rest}")}))
            })
            .collect();
        turns.push(Turn::Call("reply", json!({"message": "done"})));
        let (url, seen) = server(turns);
        use_server(&url);
        let mut s = Session::new("test");
        s.ask("count a lot");
        agent::run(&mut s, &AtomicBool::new(false), &mut Quiet).unwrap();
        let bodies = seen.lock().unwrap();
        let tools = |b: &Value| -> Vec<String> {
            b["messages"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|m| m["role"] == "tool")
                .map(|m| m["content"].as_str().unwrap().to_string())
                .collect()
        };
        // Six outputs in full (twice the three a small model keeps): nothing masked yet.
        assert!(tools(&bodies[6]).iter().all(|c| !c.starts_with("[old output masked")));
        // The seventh starts an epoch: the oldest four become stubs, the newest three stay.
        let t = tools(&bodies[7]);
        assert_eq!(t.iter().filter(|c| c.starts_with("[old output masked")).count(), 4);
        assert!(t[0].contains("exec seq 1 200") && t[0].contains("exit code 3") && t[0].contains("boom"), "{}", t[0]);
        // The next step keeps the same prefix (the cache holds).
        assert_eq!(tools(&bodies[8])[..4], t[..4]);
    });
}

#[test]
fn a_busy_server_is_retried_but_a_daily_quota_is_not() {
    isolated("a_busy_server_is_retried_but_a_daily_quota_is_not", || {
        let (url, seen) = server(vec![
            Turn::Status(429, "Rate limit exceeded"),
            Turn::Status(502, "Bad gateway"),
            Turn::Call("reply", json!({"message": "hi"})),
            Turn::Status(429, "Rate limit exceeded: free-models-per-day"),
        ]);
        use_server(&url);
        let mut s = Session::new("test");
        s.ask("say hi");
        assert_eq!(agent::run(&mut s, &AtomicBool::new(false), &mut Quiet).unwrap().answer, "hi");
        assert_eq!(seen.lock().unwrap().len(), 3);
        s.ask("again");
        let e = agent::run(&mut s, &AtomicBool::new(false), &mut Quiet).err().unwrap();
        assert!(format!("{e:#}").contains("per-day"), "{e:#}");
        assert_eq!(seen.lock().unwrap().len(), 4);
        // The interrupted request is shown to the next one.
        s.ask("continue");
        assert!(s.notebook().contains("The previous request (again) was interrupted"));
    });
}

#[test]
fn a_task_in_tripd_outlives_its_window_and_can_be_reattached() {
    isolated("a_task_in_tripd_outlives_its_window_and_can_be_reattached", || {
        use std::os::unix::net::UnixStream;
        let (url, seen) = server(vec![
            Turn::Call("exec", json!({"command": "sleep 2; echo slept"})),
            Turn::Call("reply", json!({"message": "slept well"})),
        ]);
        use_server(&url);
        std::thread::spawn(|| trip::daemon::serve().unwrap());
        let sock = trip::daemon::socket_path();
        let mut window = loop {
            if let Ok(s) = UnixStream::connect(&sock) {
                break s;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        window.write_all(b"{\"op\":\"run\",\"session\":null,\"source\":\"gui\",\"text\":\"nap\"}\n").unwrap();
        let mut first = String::new();
        BufReader::new(window.try_clone().unwrap()).read_line(&mut first).unwrap();
        let sid = serde_json::from_str::<Value>(&first).unwrap()["session"].as_str().unwrap().to_string();
        // The window closes mid-task.
        drop(window);
        assert_eq!(trip::daemon::running(), std::slice::from_ref(&sid));
        let done = trip::daemon::attach(&sid, &AtomicBool::new(false), &mut Quiet).unwrap();
        assert_eq!(done.answer, "slept well");
        assert_eq!(seen.lock().unwrap().len(), 2);
        assert!(trip::daemon::running().is_empty());
        let saved = trip::session::load(&sid).unwrap();
        assert_eq!(saved.turns[0].answer, "slept well");
    });
}
