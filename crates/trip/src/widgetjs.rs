//! The script tier: a widget's `main.js` in its own QuickJS runtime on its own thread, with a hard
//! memory cap and a time limit per call. Runaway code (an endless loop, a memory hog) is stopped
//! by the interrupt handler and comes back as an error; it never blocks the host.
//!
//! The script has plain JavaScript and nothing else (no files, network, timers or DOM). It defines
//! `render(state, data)` returning a `ui` tree (see `widgetspec`) or `{canvas: {w, h, cmds: [...]}}`
//! and, optionally, `update(state, event)` returning the new state. Both take and return JSON.

use rquickjs::{CatchResultExt, Context, Ctx, Function, Runtime, Value as Js};
use serde_json::Value;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub const MEMORY_LIMIT: usize = 8 * 1024 * 1024;
pub const STACK_LIMIT: usize = 256 * 1024;
/// How long one call to the script may take.
pub const CALL_BUDGET: Duration = Duration::from_millis(50);
/// How long loading the script (its top level) may take.
pub const LOAD_BUDGET: Duration = Duration::from_millis(200);
pub const MAX_SCRIPT: usize = 40_000;

type Deadline = Rc<Cell<Option<Instant>>>;
type Reply = Box<dyn FnOnce(Result<Value, String>) + Send>;

struct Job {
    func: String,
    args: [Value; 2],
    reply: Reply,
}

/// A running script. Dropping it ends its thread.
pub struct Sandbox {
    tx: mpsc::Sender<Job>,
}

impl Sandbox {
    /// Starts the script's thread and loads the code; `Err` says what is wrong with it.
    pub fn start(code: &str) -> Result<Sandbox, String> {
        if code.len() > MAX_SCRIPT {
            return Err(format!("the script is {} bytes; keep it under {MAX_SCRIPT}.", code.len()));
        }
        let (tx, rx) = mpsc::channel::<Job>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let code = code.to_string();
        std::thread::Builder::new()
            .name("widget-js".into())
            .spawn(move || worker(&code, rx, ready_tx))
            .map_err(|e| e.to_string())?;
        ready_rx.recv().map_err(|_| "the script runtime stopped".to_string())??;
        Ok(Sandbox { tx })
    }

    /// Calls a function with two JSON arguments; `reply` runs on the script's thread with the answer.
    pub fn call_with(
        &self,
        func: &str,
        a: Value,
        b: Value,
        reply: impl FnOnce(Result<Value, String>) + Send + 'static,
    ) {
        let shared = std::sync::Arc::new(std::sync::Mutex::new(Some(Box::new(reply) as Reply)));
        let back = shared.clone();
        let job = Job {
            func: func.into(),
            args: [a, b],
            reply: Box::new(move |r| {
                if let Some(f) = back.lock().ok().and_then(|mut g| g.take()) {
                    f(r);
                }
            }),
        };
        if self.tx.send(job).is_err()
            && let Some(f) = shared.lock().ok().and_then(|mut g| g.take())
        {
            f(Err("the script runtime stopped".into()));
        }
    }

    /// Calls; the answer comes on the returned channel.
    pub fn call(&self, func: &str, a: Value, b: Value) -> mpsc::Receiver<Result<Value, String>> {
        let (tx, rx) = mpsc::channel();
        self.call_with(func, a, b, move |r| {
            let _ = tx.send(r);
        });
        rx
    }

    /// Calls and waits (for tests and checks).
    pub fn call_wait(&self, func: &str, a: Value, b: Value) -> Result<Value, String> {
        self.call(func, a, b)
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| "the script did not answer".to_string())?
    }
}

fn worker(code: &str, rx: mpsc::Receiver<Job>, ready: mpsc::Sender<Result<(), String>>) {
    let setup = || -> Result<(Runtime, Context, Deadline), String> {
        let rt = Runtime::new().map_err(|e| e.to_string())?;
        rt.set_memory_limit(MEMORY_LIMIT);
        rt.set_max_stack_size(STACK_LIMIT);
        let deadline: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
        let d = deadline.clone();
        rt.set_interrupt_handler(Some(Box::new(move || d.get().is_some_and(|t| Instant::now() > t))));
        let ctx = Context::full(&rt).map_err(|e| e.to_string())?;
        Ok((rt, ctx, deadline))
    };
    let (rt, ctx, deadline) = match setup() {
        Ok(x) => x,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    deadline.set(Some(Instant::now() + LOAD_BUDGET));
    let loaded = ctx.with(|c| c.eval::<(), _>(code).catch(&c).map_err(|e| explain(&e.to_string())));
    deadline.set(None);
    if let Err(e) = loaded {
        let _ = ready.send(Err(format!("the script failed to load: {e}")));
        return;
    }
    let _ = ready.send(Ok(()));
    while let Ok(job) = rx.recv() {
        deadline.set(Some(Instant::now() + CALL_BUDGET));
        let out = ctx.with(|c| run(&c, &job.func, &job.args));
        deadline.set(None);
        (job.reply)(out);
    }
    drop(ctx);
    drop(rt);
}

fn run<'js>(c: &Ctx<'js>, func: &str, args: &[Value; 2]) -> Result<Value, String> {
    let f: Function =
        c.globals().get(func).map_err(|_| format!("the script must define a function {func}(state, data)"))?;
    let arg = |v: &Value| -> Result<Js<'js>, String> { c.json_parse(v.to_string()).map_err(|e| e.to_string()) };
    let (a, b) = (arg(&args[0])?, arg(&args[1])?);
    let r: Js = f.call((a, b)).catch(c).map_err(|e| explain(&e.to_string()))?;
    if r.is_undefined() {
        return Ok(Value::Null);
    }
    let s = c.json_stringify(r).map_err(|e| explain(&e.to_string()))?;
    match s {
        None => Ok(Value::Null),
        Some(s) => {
            let text = s.to_string().map_err(|e| e.to_string())?;
            serde_json::from_str(&text).map_err(|e| e.to_string())
        }
    }
}

/// Says what a QuickJS error means for a widget author.
fn explain(e: &str) -> String {
    let low = e.to_lowercase();
    if low.contains("interrupted") {
        format!(
            "the script ran longer than {} ms and was stopped (an endless loop? keep render fast and loop-free)",
            CALL_BUDGET.as_millis()
        )
    } else if low.contains("out of memory") {
        format!("the script used more than {} MB and was stopped", MEMORY_LIMIT / 1024 / 1024)
    } else {
        e.lines().take(3).collect::<Vec<_>>().join(" ").chars().take(300).collect()
    }
}

/// Loads the script and renders it once with empty state and data; `Err` is what to tell the author.
pub fn check(code: &str, state: &Value, data: &Value) -> Result<Value, String> {
    let s = Sandbox::start(code)?;
    s.call_wait("render", state.clone(), data.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn renders_a_tree() {
        let s = Sandbox::start("function render(s, d) { return {type: 'label', text: 'n=' + (s.n + d.k)}; }").unwrap();
        assert_eq!(
            s.call_wait("render", json!({"n": 1}), json!({"k": 2})).unwrap(),
            json!({"type": "label", "text": "n=3"})
        );
    }

    #[test]
    fn an_endless_loop_is_stopped_and_the_runtime_survives() {
        let s = Sandbox::start("function render(){ for(;;){} } function ok(){ return 7; }").unwrap();
        let t = Instant::now();
        let e = s.call_wait("render", json!({}), json!({})).unwrap_err();
        assert!(e.contains("was stopped"), "{e}");
        assert!(t.elapsed() < Duration::from_secs(1));
        assert_eq!(s.call_wait("ok", json!({}), json!({})).unwrap(), json!(7));
    }

    #[test]
    fn a_memory_hog_is_stopped() {
        let s = Sandbox::start("function render(){ var a=[]; for(;;){ a.push(new Array(100000).fill(1)); } }").unwrap();
        let e = s.call_wait("render", json!({}), json!({})).unwrap_err();
        assert!(e.contains("MB") || e.contains("was stopped"), "{e}");
    }

    #[test]
    fn errors_are_readable() {
        assert!(Sandbox::start("function render( {").err().unwrap().contains("failed to load"));
        assert!(Sandbox::start("for(;;){}").err().unwrap().contains("was stopped"));
        let s = Sandbox::start("var x = 1;").unwrap();
        assert!(s.call_wait("render", json!({}), json!({})).unwrap_err().contains("must define"));
        let s = Sandbox::start("function render(){ throw new Error('boom'); }").unwrap();
        assert!(s.call_wait("render", json!({}), json!({})).unwrap_err().contains("boom"));
    }

    #[test]
    fn no_host_access() {
        let s = Sandbox::start(
            "function render(){ return [typeof fetch, typeof require, typeof process, typeof XMLHttpRequest]; }",
        )
        .unwrap();
        assert_eq!(
            s.call_wait("render", json!({}), json!({})).unwrap(),
            json!(["undefined", "undefined", "undefined", "undefined"])
        );
    }
}
