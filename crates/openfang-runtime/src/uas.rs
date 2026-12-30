//! Give work to UAS, the other agent program of this user.
//!
//! Each call starts `uas mcp` in one folder and stops it at the end. UAS has its
//! own models and safety rules. When it wants to change a file or run a command
//! it asks, and that question goes to the person as a normal Chord approval.

use crate::kernel_handle::KernelHandle;
use hmac::{Hmac, Mac};
use rmcp::model::{
    CallToolRequestParams, ClientCapabilities, ClientInfo, CreateElicitationRequestParams,
    CreateElicitationResult, ElicitationAction, Implementation,
};
use rmcp::service::RequestContext;
use rmcp::transport::{ConfigureCommandExt, TokioChildProcess};
use rmcp::{ClientHandler, ErrorData, RoleClient, ServiceExt};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

/// Is the link to UAS open? The person opens it. Without that, Chord asks UAS nothing by itself.
static ON: AtomicBool = AtomicBool::new(false);

pub fn is_on() -> bool {
    ON.load(Ordering::Relaxed)
}

pub fn set_on(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

/// Only for this computer: a proxy must not see the key.
pub static WEB: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .build()
        .expect("a plain web client")
});

pub fn home() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join(".uas"))
}

/// The running service of UAS.
pub struct Service {
    pub base: String,
    pub key: String,
}

/// Find the service. `None`: it does not run.
pub async fn find() -> Option<Service> {
    let home = home()?;
    let row: Value =
        serde_json::from_str(&std::fs::read_to_string(home.join("service.json")).ok()?).ok()?;
    let port = u16::try_from(row["port"].as_u64()?).ok()?;
    let pid = row["pid"].as_u64()?;
    let key = std::fs::read_to_string(home.join(".env"))
        .ok()?
        .lines()
        .find_map(|l| l.trim().strip_prefix("UAS_API_KEY="))
        .map(|v| v.trim().trim_matches(['"', '\'']).to_string())
        .filter(|v| !v.is_empty())?;
    let base = format!("http://127.0.0.1:{port}");

    // Another program can have this port now. It gets the key only after it
    // showed that it knows the key.
    let nonce = [uuid::Uuid::new_v4(), uuid::Uuid::new_v4()].map(|u| u.simple().to_string());
    let nonce = &nonce.concat()[..48];
    let answer = WEB
        .get(format!("{base}/health"))
        .header("x-uas-challenge", nonce)
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .ok()?;
    let proof = hex::decode(answer.headers().get("x-uas-proof")?.to_str().ok()?).ok()?;
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(key.as_bytes()).ok()?;
    mac.update(format!("uas:{nonce}:{pid}:{port}").as_bytes());
    mac.verify_slice(&proof).ok()?;
    Some(Service { base, key })
}

pub(crate) const TOOL: &str = "uas";

/// The person said "uas" as a word. Not the name of this app ("UAS Chord"), and
/// not a folder in a path.
pub(crate) fn said(text: &str) -> bool {
    let words: Vec<String> = text
        .split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric() && c != '/')
                .to_lowercase()
        })
        .collect();
    (0..words.len()).any(|i| words[i] == "uas" && words.get(i + 1).is_none_or(|w| w != "chord"))
}

/// Answers the questions of UAS by asking the person.
struct Person {
    kernel: Arc<dyn KernelHandle>,
    agent: String,
}

impl ClientHandler for Person {
    fn get_info(&self) -> ClientInfo {
        let mut can = ClientCapabilities::default();
        can.elicitation = Some(Default::default());
        ClientInfo::new(
            can,
            Implementation::new("uas-chord", env!("CARGO_PKG_VERSION")),
        )
    }

    async fn create_elicitation(
        &self,
        request: CreateElicitationRequestParams,
        _: RequestContext<RoleClient>,
    ) -> Result<CreateElicitationResult, ErrorData> {
        let yes = match &request {
            CreateElicitationRequestParams::FormElicitationParams { message, .. } => {
                let reason = "is a question from UAS";
                self.kernel
                    .request_approval(&self.agent, TOOL, reason, message, false)
                    .await
                    .unwrap_or(false)
            }
            _ => false,
        };
        // Yes is for this one action only.
        Ok(if yes {
            CreateElicitationResult::new(ElicitationAction::Accept)
                .with_content(serde_json::json!({ "decision": "Allow once" }))
        } else {
            CreateElicitationResult::new(ElicitationAction::Decline)
        })
    }
}

/// The folder that UAS works in: the one asked for, or the agent's own.
pub fn folder(asked: Option<&str>, own: Option<&Path>) -> Result<PathBuf, String> {
    let home = std::env::var("HOME").unwrap_or_default();
    let path = match asked.map(str::trim).filter(|f| !f.is_empty()) {
        Some("~") => PathBuf::from(&home),
        Some(f) => match f.strip_prefix("~/") {
            Some(rest) => Path::new(&home).join(rest),
            None => own.unwrap_or(Path::new("/")).join(f),
        },
        None => own.ok_or("Say which folder UAS must work in.")?.into(),
    };
    let path = path
        .canonicalize()
        .map_err(|_| format!("There is no folder {}", path.display()))?;
    // The real place, after links: the gate saw only the text.
    match crate::gate::judge("file_list", &serde_json::json!({ "path": path }), None) {
        crate::gate::Verdict::Allow if path.is_dir() => Ok(path),
        crate::gate::Verdict::Allow => Err(format!("{} is not a folder", path.display())),
        _ => Err(format!("UAS may not work in {}", path.display())),
    }
}

/// The `uas` command in one folder. Chord's own keys stay here.
pub fn command(dir: &Path) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new("/usr/bin/env");
    cmd.arg("uas").current_dir(dir);
    cmd.env_clear().env("PATH", crate::mcp::wide_path());
    for name in ["HOME", "USER", "TMPDIR", "LANG", "SHELL"] {
        if let Ok(value) = std::env::var(name) {
            cmd.env(name, value);
        }
    }
    cmd
}

/// Run one task and return the answer of UAS.
pub(crate) async fn run(
    input: &serde_json::Value,
    kernel: Arc<dyn KernelHandle>,
    agent: &str,
    own_folder: Option<&Path>,
) -> Result<String, String> {
    let task = input["task"]
        .as_str()
        .filter(|t| !t.trim().is_empty())
        .ok_or("Missing 'task'")?;
    let dir = folder(input["folder"].as_str(), own_folder)?;
    let child = TokioChildProcess::new(command(&dir).configure(|cmd| {
        cmd.arg("mcp");
    }))
    .map_err(|e| format!("Cannot start UAS: {e}"))?;
    let person = Person {
        kernel,
        agent: agent.to_string(),
    };
    let start = tokio::time::timeout(std::time::Duration::from_secs(60), person.serve(child));
    let uas = start
        .await
        .map_err(|_| "UAS did not start in 60 seconds. Run `uas doctor`.".to_string())?
        .map_err(|e| {
            format!("Cannot start UAS. Is the `uas` command installed? Run `uas doctor`. ({e})")
        })?;

    let mut args = serde_json::Map::new();
    args.insert("task".into(), task.into());
    if let Some(session) = input["session"].as_str().filter(|s| !s.is_empty()) {
        args.insert("session".into(), session.into());
    }
    let params = CallToolRequestParams::new("run_task").with_arguments(args);
    let result = uas
        .call_tool(params)
        .await
        .map_err(|e| format!("UAS stopped: {e}"));
    let _ = uas.cancel().await;
    let result = result?;
    let text: Vec<&str> = result
        .content
        .iter()
        .filter_map(|c| c.as_text().map(|t| t.text.as_str()))
        .collect();
    let text = crate::web_content::wrap_external_content("UAS", &text.join("\n"));
    if result.is_error == Some(true) {
        return Err(text);
    }
    Ok(format!("Folder: {}\n{text}", dir.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hears_the_word_only() {
        for yes in [
            "uas fix the tests",
            "Ask UAS: what is new?",
            "do it with @uas.",
            "use \"uas\"",
            "UAS Chord is slow, let uas fix it",
        ] {
            assert!(said(yes), "{yes}");
        }
        for no in [
            "hello",
            "open UAS Chord",
            "read /Users/me/UAS/readme.md",
            "UAS/notes.txt",
            "gruas quasar",
        ] {
            assert!(!said(no), "{no}");
        }
    }

    #[test]
    fn works_only_in_a_normal_folder() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().canonicalize().unwrap();
        std::fs::create_dir(real.join("site")).unwrap();
        std::fs::create_dir(real.join(".ssh")).unwrap();
        std::os::unix::fs::symlink(real.join(".ssh"), real.join("link")).unwrap();
        let own = Some(real.as_path());
        assert_eq!(folder(None, own).unwrap(), real);
        assert_eq!(folder(Some("site"), own).unwrap(), real.join("site"));
        for bad in ["nope", ".ssh", "link"] {
            assert!(folder(Some(bad), own).is_err(), "{bad}");
        }
        assert!(folder(None, None).is_err());
    }
}
