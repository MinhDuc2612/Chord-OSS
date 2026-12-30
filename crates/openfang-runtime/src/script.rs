//! Small scripts that call tools. The model writes one script in place of ten
//! calls, and only the short answer comes back to it.
//!
//! The script can do nothing by itself: no files, no network, no programs. It
//! can only ask for a tool, and that call goes through the same safety gate.

use rhai::{Dynamic, Engine, EvalAltResult, Map};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

const MAX_CALLS: usize = 50;
const MAX_ANSWER: usize = 4000;

/// A tool call that the script waits for.
pub(crate) struct Ask {
    pub tool: String,
    pub input: Value,
    pub answer: oneshot::Sender<Result<String, String>>,
}

type Running = tokio::task::JoinHandle<Result<String, String>>;

/// The gate or the person said no. The script must not go on.
pub(crate) fn is_refusal(text: &str) -> bool {
    ["Blocked: ", "Execution denied: ", "Not done: "]
        .iter()
        .any(|s| text.starts_with(s))
}

fn fail<T>(text: impl Into<String>) -> Result<T, Box<EvalAltResult>> {
    Err(text.into().into())
}

/// Run the script on its own thread. Tool calls come out of the channel. When
/// the channel is dropped, the next call fails and the script ends.
pub(crate) fn start(code: String) -> (mpsc::UnboundedReceiver<Ask>, Running) {
    let (tx, rx) = mpsc::unbounded_channel::<Ask>();
    let run = tokio::task::spawn_blocking(move || {
        let refused = Arc::new(AtomicBool::new(false));
        let calls = Arc::new(AtomicUsize::new(0));
        let mut engine = Engine::new();
        // The fast built-in `+=` does not check the size: `a += a` in a loop
        // would take all the memory.
        engine.set_fast_operators(false);
        engine
            .set_max_operations(5_000_000)
            .set_max_call_levels(32)
            .set_max_expr_depths(64, 32)
            .set_max_string_size(2_000_000)
            .set_max_variables(100)
            .set_max_array_size(100_000)
            .set_max_map_size(100_000)
            .set_module_resolver(rhai::module_resolvers::DummyModuleResolver::new());
        for word in ["eval", "import"] {
            engine.disable_symbol(word);
        }
        // `sleep` is a function, so it cannot be disabled like a word.
        engine.register_fn("sleep", |_: i64| fail::<()>("no sleep in a script"));
        engine.register_fn("sleep", |_: f64| fail::<()>("no sleep in a script"));
        engine.on_print(|_| {});
        engine.on_debug(|_, _, _| {});
        // A refusal ends the script, also inside `try`.
        let stop = refused.clone();
        engine.on_progress(move |_| stop.load(Ordering::Relaxed).then_some(Dynamic::UNIT));

        let no = refused.clone();
        let call = move |tool: &str, input: Map| -> Result<String, Box<EvalAltResult>> {
            if no.load(Ordering::Relaxed) {
                return fail("the script was stopped");
            }
            if calls.fetch_add(1, Ordering::Relaxed) >= MAX_CALLS {
                return fail(format!("a script can make {MAX_CALLS} calls at most"));
            }
            let input = match serde_json::to_value(Dynamic::from_map(input)) {
                Ok(v) => v,
                Err(e) => return fail(e.to_string()),
            };
            let (answer, wait) = oneshot::channel();
            let ask = Ask {
                tool: tool.to_string(),
                input,
                answer,
            };
            if tx.send(ask).is_err() {
                return fail("the task was stopped");
            }
            match wait.blocking_recv() {
                Ok(Ok(text)) => Ok(text),
                Ok(Err(text)) => {
                    if is_refusal(&text) {
                        no.store(true, Ordering::Relaxed);
                    }
                    fail(text)
                }
                Err(_) => fail("the task was stopped"),
            }
        };
        let simple = call.clone();
        engine.register_fn("tool", call);
        engine.register_fn("tool", move |tool: &str| simple(tool, Map::new()));

        let out = engine
            .eval::<Dynamic>(&code)
            .map_err(|e| format!("The script failed: {e}"))?;
        let text = if out.is_unit() {
            "The script finished with no answer. End it with the value that you want.".to_string()
        } else if out.is_map() || out.is_array() {
            serde_json::to_string(&out).unwrap_or_else(|_| out.to_string())
        } else {
            out.to_string()
        };
        let short = openfang_types::truncate_str(&text, MAX_ANSWER);
        if short.len() < text.len() {
            return Ok(format!(
                "{short}\n[Cut: the answer had {} letters. Return less.]",
                text.len()
            ));
        }
        Ok(text)
    });
    (rx, run)
}

/// Outside text comes with a border and a warning for the model. The script
/// needs the text only. The final answer gets a new border.
pub(crate) fn without_border(text: &str) -> String {
    text.lines()
        .filter(|l| {
            !(l.starts_with("<<<EXTCONTENT_")
                || l.starts_with("<<</EXTCONTENT_")
                || l.starts_with("[External content from "))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers each call with `answer`, and says how many calls there were.
    async fn run(
        code: &str,
        answer: impl Fn(&str, &Value) -> Result<String, String>,
    ) -> (Result<String, String>, usize) {
        let (mut asks, run) = start(code.to_string());
        let mut n = 0;
        while let Some(a) = asks.recv().await {
            n += 1;
            let _ = a.answer.send(answer(&a.tool, &a.input));
        }
        (run.await.unwrap(), n)
    }

    #[tokio::test]
    async fn returns_only_the_short_answer() {
        let code = r#"
            let sum = 0;
            for id in 1..=3 {
                let row = parse_json(tool("mcp_db_get", #{ id: id }));
                sum += row.price;
            }
            #{ total: sum }
        "#;
        let (out, n) = run(code, |tool, input| {
            assert_eq!(tool, "mcp_db_get");
            let price = input["id"].as_i64().unwrap() * 10;
            let junk = "x".repeat(9000);
            Ok(format!(r#"{{"price": {price}, "junk": "{junk}"}}"#))
        })
        .await;
        assert_eq!((out.unwrap().as_str(), n), (r#"{"total":60}"#, 3));
    }

    #[tokio::test]
    async fn a_script_has_no_power_and_ends() {
        for code in [
            "loop {}",
            "import \"x\" as y; 1",
            "eval(\"1\")",
            "sleep(9999)",
            "sleep(9999.0)",
            "let a = \"x\"; loop { a += a; }",
            "let a = \"x\"; loop { a = a + a; }",
            "let a = [1]; loop { a += a; }",
            "let a = [1]; loop { a.push(a); }",
            "let a = \"x\"; loop { a.pad(a.len() * 2, \"y\"); }",
            "let a = true; while a {}",
            "let a = true; do {} while a;",
            "fn f() { f() } f()",
            "let n = 0; for i in 0..9223372036854775807 { n += 1 }",
            "open_file(\"/tmp/x\")",
        ] {
            println!("{code}");
            let (out, n) = run(code, |_, _| Ok(String::new())).await;
            assert!(out.is_err() && n == 0, "{code}: {out:?}");
        }
        let (out, n) = run("loop { tool(\"x\") }", |_, _| Ok(String::new())).await;
        assert!(out.is_err() && n == MAX_CALLS, "{out:?} {n}");
        // An error can be caught. A refusal cannot.
        let code = "for i in 0..9 { try { tool(\"x\") } catch { } } 7";
        let (out, n) = run(code, |_, _| Err("no such page".into())).await;
        assert_eq!((out.unwrap().as_str(), n), ("7", 9));
        let (out, n) = run(code, |_, _| Err("Execution denied: x".into())).await;
        assert!(out.is_err() && n == 1, "{out:?} {n}");
    }
}
