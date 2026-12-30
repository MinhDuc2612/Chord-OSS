//! Use of the real screen (macOS): read the text in a window, click, type.
//!
//! The model gets text and positions, not pictures, so a text-only local model
//! can use it. Reading works on a window that is behind other windows.

use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

/// The helper says this when the person holds Esc.
pub const STOPPED: &str = "Stopped: you pressed Esc.";

const HELPER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/screen-helper"));

/// One line of text in a window: centre and half size, in screen points.
#[derive(Clone, Debug, PartialEq)]
struct Line {
    x: i64,
    y: i64,
    half_w: i64,
    half_h: i64,
    text: String,
}

#[derive(Clone, Debug, PartialEq)]
struct View {
    app: String,
    pid: String,
    lines: Vec<Line>,
}

/// The window that was read last. Clicks and typing go only to this app.
static LAST: Mutex<Option<View>> = Mutex::new(None);

fn last() -> Option<View> {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// What each agent saw in each window in this task: (agent, app) -> lines.
static SEEN: Mutex<BTreeMap<(String, String), Vec<Line>>> = Mutex::new(BTreeMap::new());

/// A new task: the next look at a window gives all of its text.
pub fn forget(agent: &str) {
    SEEN.lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|(a, _), _| a != agent);
}

/// The text for the model: all lines the first time, then only what changed.
fn news(before: Option<&Vec<Line>>, view: &View) -> String {
    let show = |l: &Line| format!("({}, {}) {}\n", l.x, l.y, l.text);
    let all = || view.lines.iter().map(show).collect::<String>();
    let Some(before) = before else {
        return all();
    };
    if *before == view.lines {
        return "The text in this window has not changed since you last read it.".into();
    }
    // Reading the text again can move a line by a point or two.
    let same =
        |a: &Line, b: &Line| a.text == b.text && (a.x - b.x).abs() <= 3 && (a.y - b.y).abs() <= 3;
    let not_in = |a: &[Line], b: &[Line]| -> Vec<Line> {
        a.iter()
            .filter(|l| !b.iter().any(|o| same(l, o)))
            .cloned()
            .collect()
    };
    let (new, gone) = (not_in(&view.lines, before), not_in(before, &view.lines));
    if new.is_empty() && gone.is_empty() {
        return "The text in this window has not changed since you last read it.".into();
    }
    // More than half is different: a new page. Then all of it is clearer.
    if (new.len() + gone.len()) * 2 > view.lines.len() + before.len() {
        return all();
    }
    let mut out = String::from("Only the changes since you last read it. The rest is the same.\n");
    if !new.is_empty() {
        out.push_str("New:\n");
        out.extend(new.iter().map(show));
    }
    if !gone.is_empty() {
        out.push_str("Gone:\n");
        out.extend(gone.iter().map(show));
    }
    out
}

/// Write the helper out once per launch, in a new private folder.
fn helper() -> Result<&'static PathBuf, String> {
    static PATH: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    PATH.get_or_init(|| {
        if HELPER.is_empty() {
            return Err("The screen tools are not available in this build.".into());
        }
        let dir = std::env::temp_dir().join(format!("chord-{}", uuid::Uuid::new_v4()));
        let path = dir.join("screen-helper");
        let write = || -> std::io::Result<()> {
            std::fs::create_dir(&dir)?;
            std::fs::write(&path, HELPER)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
            }
            Ok(())
        };
        write().map_err(|e| format!("Could not prepare the screen tools: {e}"))?;
        Ok(path)
    })
    .as_ref()
    .map_err(Clone::clone)
}

async fn run(args: &[&str]) -> Result<String, String> {
    let child = tokio::process::Command::new(helper()?)
        .args(args)
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(std::time::Duration::from_secs(60), child)
        .await
        .map_err(|_| "The screen did not answer in time.".to_string())?
        .map_err(|e| format!("Could not use the screen: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

fn parse(raw: &str) -> Option<View> {
    let mut rows = raw.lines();
    let (app, pid) = rows.next()?.split_once('\t')?;
    let lines = rows
        .filter_map(|row| {
            let mut f = row.splitn(5, '\t');
            let mut n = || f.next()?.parse::<i64>().ok();
            let (x, y, half_w, half_h) = (n()?, n()?, n()?, n()?);
            Some(Line {
                x,
                y,
                half_w,
                half_h,
                text: f.next()?.to_string(),
            })
        })
        .collect();
    Some(View {
        app: app.to_string(),
        pid: pid.to_string(),
        lines,
    })
}

async fn look(app: Option<&str>) -> Result<View, String> {
    let me = std::process::id().to_string();
    let mut args = vec!["read", me.as_str()];
    args.extend(app);
    parse(&run(&args).await?).ok_or_else(|| "Could not read the window.".to_string())
}

/// The text under (or within 24 points of) a position.
fn label(view: &View, x: i64, y: i64) -> Option<&str> {
    let gap = |l: &Line| {
        let dx = ((l.x - x).abs() - l.half_w).max(0);
        let dy = ((l.y - y).abs() - l.half_h).max(0);
        dx.max(dy)
    };
    view.lines
        .iter()
        .filter(|l| gap(l) <= 24)
        .min_by_key(|l| gap(l))
        .map(|l| l.text.as_str())
}

/// What a click will really hit, read from the screen now. The gate uses this,
/// not what the model says it will click.
pub async fn describe(input: &Value) -> Option<String> {
    let (x, y) = (input["x"].as_i64()?, input["y"].as_i64()?);
    let before = last()?;
    let now = look(Some(&before.app)).await.ok()?;
    if now.pid != before.pid {
        return None;
    }
    label(&now, x, y).map(|text| format!("\"{text}\" in {}", now.app))
}

pub async fn execute(tool: &str, input: &Value, agent: &str) -> Result<String, String> {
    let s = |key: &str| input[key].as_str().unwrap_or("");
    if tool == "screen_read" {
        let view = look(input["app"].as_str().filter(|a| !a.is_empty())).await?;
        let key = (agent.to_string(), format!("{} {}", view.app, view.pid));
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        let before = seen.get(&key).filter(|_| input["all"] != true);
        let text = format!("Window: {}\n{}", view.app, news(before, &view));
        seen.insert(key, view.lines.clone());
        drop(seen);
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(view);
        return Ok(crate::web_content::wrap_external_content("screen", &text));
    }

    let view = last().ok_or("Read the screen first with screen_read.")?;
    let done = |what: &str| format!("{what} in {}. Read the screen again to check.", view.app);
    match tool {
        "screen_click" => {
            let at = |key: &str| {
                input[key]
                    .as_i64()
                    .map(|n| n.to_string())
                    .ok_or(format!("Missing '{key}'"))
            };
            let button = if s("button") == "right" {
                "right"
            } else {
                "left"
            };
            let count = if input["double"] == true { "2" } else { "1" };
            run(&["click", &view.pid, &at("x")?, &at("y")?, button, count]).await?;
            Ok(done("Clicked"))
        }
        "screen_type" => {
            run(&["type", &view.pid, s("text")]).await?;
            Ok(done("Typed"))
        }
        "screen_key" => {
            let mut args = vec!["key", view.pid.as_str(), s("key")];
            if let Some(m) = input["modifiers"].as_array() {
                args.extend(m.iter().filter_map(Value::as_str));
            }
            run(&args).await?;
            Ok(done("Key pressed"))
        }
        "screen_scroll" => {
            let dy = input["down"].as_i64().unwrap_or(400).clamp(-4000, 4000);
            run(&["scroll", &view.pid, &(-dy).to_string()]).await?;
            Ok(done("Scrolled"))
        }
        other => Err(format!("Unknown screen tool: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_only_what_changed() {
        let rows: String = (0..20)
            .map(|i| format!("10\t{}\t5\t5\tline {i}\n", i * 20))
            .collect();
        let old = parse(&format!("Mail\t42\n{rows}")).unwrap();
        assert_eq!(news(None, &old).lines().count(), 20);
        assert!(news(Some(&old.lines), &old).contains("not changed"));

        // One line is different, and all others moved by one point.
        let mut now = old.clone();
        now.lines.iter_mut().for_each(|l| l.y += 1);
        now.lines[3].text = "3 new mails".into();
        let text = news(Some(&old.lines), &now);
        assert!(
            text.contains("New:\n(10, 61) 3 new mails\nGone:\n(10, 60) line 3\n"),
            "{text}"
        );
        assert!(!text.contains("line 7"), "{text}");

        // Another page: all of it.
        now.lines.iter_mut().for_each(|l| l.text.push('!'));
        assert_eq!(news(Some(&old.lines), &now).lines().count(), 20);
    }

    #[test]
    fn finds_the_text_under_a_click() {
        let v = parse("Mail\t42\n100\t50\t30\t8\tSend\n300\t50\t40\t8\tSave draft\n").unwrap();
        assert_eq!((v.app.as_str(), v.pid.as_str()), ("Mail", "42"));
        assert_eq!(label(&v, 110, 52), Some("Send"));
        assert_eq!(label(&v, 145, 50), Some("Send"));
        assert_eq!(label(&v, 300, 50), Some("Save draft"));
        assert_eq!(label(&v, 500, 500), None);
    }
}
