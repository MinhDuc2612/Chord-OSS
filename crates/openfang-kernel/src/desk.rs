//! The user's desk: things that belong to the person and not to one agent.
//! Own rules, goals, standing instructions, saved sign-ins, and the list of
//! files that agents made. Kept in one file, `desk.json`. Passwords are not in
//! it: they are in the encrypted vault.
//!
//! Also here: which agents are at work now, how to stop them, and messages that
//! come in while they work.

use crate::kernel::OpenFangKernel;
use chrono::{DateTime, Utc};
use openfang_runtime::gate::{command_covered, Effect};
use openfang_runtime::pick::SkillCount;
use openfang_types::agent::AgentId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Rule {
    pub id: String,
    /// Tool name, or "*" for every tool.
    pub tool: String,
    /// Which actions: for "allow" the start of the command, path or address;
    /// for "ask" and "block" any text in the action. Empty = all.
    #[serde(default)]
    pub text: String,
    pub effect: Effect,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Goal {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub done: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Login {
    pub id: String,
    /// "https://example.com"
    pub origin: String,
    pub username: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Made {
    pub path: PathBuf,
    pub agent: String,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Desk {
    pub instructions: String,
    pub rules: Vec<Rule>,
    pub goals: Vec<Goal>,
    pub logins: Vec<Login>,
    pub made: Vec<Made>,
    /// How often each skill worked.
    pub skills: BTreeMap<String, SkillCount>,
}

pub struct DeskFile {
    file: PathBuf,
    desk: Mutex<Desk>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

impl DeskFile {
    /// A damaged file is an error: the user's "block" rules must not go away in
    /// silence.
    pub fn load(file: PathBuf) -> Result<Self, String> {
        let desk = match std::fs::read_to_string(&file) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|e| format!("{} is damaged, fix or remove it: {e}", file.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Desk::default(),
            Err(e) => return Err(format!("{}: {e}", file.display())),
        };
        Ok(Self {
            file,
            desk: Mutex::new(desk),
        })
    }

    pub fn skill_count(&self, name: &str) -> SkillCount {
        lock(&self.desk)
            .skills
            .get(name)
            .cloned()
            .unwrap_or_default()
    }

    /// A task used this skill. `problem` = what went wrong, if it failed.
    pub fn skill_result(&self, name: &str, problem: Option<&str>) -> Result<(), String> {
        self.change(|desk| {
            let count = desk.skills.entry(name.to_string()).or_default();
            match problem {
                None => {
                    count.worked += 1;
                    count.problem.clear();
                }
                Some(text) => {
                    count.failed += 1;
                    count.problem = text.chars().take(300).collect();
                }
            }
            Ok(())
        })
    }

    pub fn get(&self) -> Desk {
        lock(&self.desk).clone()
    }

    /// Change and save. If it cannot be saved, nothing changes.
    pub fn change<T>(&self, f: impl FnOnce(&mut Desk) -> Result<T, String>) -> Result<T, String> {
        let mut desk = lock(&self.desk);
        let mut next = desk.clone();
        let out = f(&mut next)?;
        let tmp = self.file.with_extension("json.tmp");
        serde_json::to_vec_pretty(&next)
            .map_err(std::io::Error::other)
            .and_then(|data| std::fs::write(&tmp, data))
            .and_then(|()| std::fs::rename(&tmp, &self.file))
            .map_err(|e| format!("Cannot save {}: {e}", self.file.display()))?;
        *desk = next;
        Ok(out)
    }

    pub fn add_rule(&self, tool: &str, text: &str, effect: Effect) -> Result<String, String> {
        let (tool, text) = (tool.trim(), text.trim());
        if tool.is_empty() {
            return Err("Say which tool the rule is for, or * for all.".into());
        }
        if effect == Effect::Allow && (tool == "*" || (tool == "shell_exec" && text.is_empty())) {
            return Err(
                "That allows too much. Name one tool, and for commands how they start.".into(),
            );
        }
        let rule = Rule {
            id: new_id(),
            tool: tool.into(),
            text: text.into(),
            effect,
        };
        self.change(|d| {
            d.rules.push(rule.clone());
            Ok(rule.id)
        })
    }

    pub fn add_goal(&self, text: &str) -> Result<String, String> {
        if text.trim().is_empty() {
            return Err("The goal is empty.".into());
        }
        let goal = Goal {
            id: new_id(),
            text: text.trim().into(),
            notes: Vec::new(),
            done: false,
        };
        self.change(|d| {
            d.goals.push(goal.clone());
            Ok(goal.id)
        })
    }

    pub fn update_goal(&self, id: &str, note: &str, done: Option<bool>) -> Result<(), String> {
        self.change(|d| {
            let g = d
                .goals
                .iter_mut()
                .find(|g| g.id == id)
                .ok_or("No goal with this id")?;
            if !note.trim().is_empty() {
                let day = chrono::Local::now().format("%Y-%m-%d");
                g.notes.push(format!("{day}: {}", note.trim()));
            }
            g.done = done.unwrap_or(g.done);
            Ok(())
        })
    }

    /// Remove one item from "rules" or "goals".
    pub fn remove(&self, kind: &str, id: &str) -> Result<(), String> {
        self.change(|d| {
            let before = d.rules.len() + d.goals.len();
            match kind {
                "rules" => d.rules.retain(|r| r.id != id),
                "goals" => d.goals.retain(|g| g.id != id),
                _ => return Err("Unknown list".into()),
            }
            if d.rules.len() + d.goals.len() == before {
                return Err("Nothing with this id".into());
            }
            Ok(())
        })
    }

    pub fn rule_for(
        &self,
        tool: &str,
        input: &serde_json::Value,
        element: Option<&str>,
    ) -> Option<Effect> {
        let desk = lock(&self.desk);
        let mut found = None;
        for r in &desk.rules {
            if (r.tool == "*" || r.tool == tool) && matches(r, tool, input, element) {
                match r.effect {
                    Effect::Block => return Some(Effect::Block),
                    Effect::Ask => found = Some(Effect::Ask),
                    Effect::Allow => found = found.or(Some(Effect::Allow)),
                }
            }
        }
        found
    }

    fn note_made(&self, agent: &str, path: &Path) {
        let made = Made {
            path: path.to_path_buf(),
            agent: agent.into(),
            at: Utc::now(),
        };
        let saved = self.change(|d| {
            d.made.retain(|m| m.path != made.path);
            d.made.insert(0, made);
            d.made.truncate(500);
            Ok(())
        });
        if let Err(e) = saved {
            tracing::warn!("Library: {e}");
        }
    }
}

fn plain(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn all_text(v: &serde_json::Value, out: &mut String) {
    match v {
        serde_json::Value::String(s) => {
            out.push(' ');
            out.push_str(s);
        }
        serde_json::Value::Array(a) => a.iter().for_each(|v| all_text(v, out)),
        serde_json::Value::Object(o) => o.values().for_each(|v| all_text(v, out)),
        _ => {}
    }
}

// ponytail: "block" on commands looks at the words. Someone who hides a command
// in quotes gets past it, but then the normal question still comes.
fn matches(r: &Rule, tool: &str, input: &serde_json::Value, element: Option<&str>) -> bool {
    if r.text.is_empty() {
        return true;
    }
    if r.effect != Effect::Allow {
        let mut text = element.unwrap_or("").to_string();
        all_text(input, &mut text);
        return plain(&text).contains(&plain(&r.text));
    }
    if tool == "shell_exec" {
        return command_covered(&r.text, input["command"].as_str().unwrap_or(""));
    }
    // "https://a.com" covers "https://a.com/x", but not "https://a.com.evil.com".
    ["path", "url"]
        .iter()
        .find_map(|k| input[k].as_str())
        .is_some_and(|target| {
            !target.contains("..")
                && target.strip_prefix(r.text.as_str()).is_some_and(|rest| {
                    rest.is_empty() || r.text.ends_with('/') || rest.starts_with(['/', '?', '#'])
                })
        })
}

// ── Agents at work ──────────────────────────────────────────────────────────

struct Run {
    agent: AgentId,
    stop: futures::future::AbortHandle,
}

/// Agents that work now, and messages that wait for them.
#[derive(Default)]
pub struct Work {
    runs: dashmap::DashMap<u64, Run>,
    followups: dashmap::DashMap<AgentId, Vec<String>>,
    next: AtomicU64,
}

/// Taken off the list when the run ends, also when it is stopped.
pub struct Running {
    work: Arc<Work>,
    id: u64,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.work.runs.remove(&self.id);
    }
}

impl Work {
    pub fn start(self: &Arc<Self>, agent: AgentId, stop: futures::future::AbortHandle) -> Running {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.runs.insert(id, Run { agent, stop });
        Running {
            work: self.clone(),
            id,
        }
    }

    pub fn is_working(&self, agent: AgentId) -> bool {
        self.runs.iter().any(|r| r.agent == agent)
    }

    /// Stop one agent, or all. Returns the agents that were stopped.
    fn stop(&self, only: Option<AgentId>) -> Vec<AgentId> {
        let mut out = Vec::new();
        for r in self.runs.iter() {
            if only.is_none_or(|a| a == r.agent) {
                r.stop.abort();
                out.push(r.agent);
            }
        }
        for a in &out {
            self.followups.remove(a);
        }
        out
    }
}

impl OpenFangKernel {
    /// Stop the current work of one agent, or of all. What was done so far
    /// stays in the conversation, so "continue" picks it up again.
    pub fn stop_all(&self, only: Option<AgentId>) -> usize {
        let stopped = self.work.stop(only);
        for r in self.approval_manager.list_pending() {
            if stopped.iter().any(|a| a.to_string() == r.agent_id) {
                let _ = self.approval_manager.resolve(
                    r.id,
                    openfang_types::approval::ApprovalDecision::Denied,
                    Some("stopped".into()),
                );
            }
        }
        for agent in &stopped {
            for p in self.process_manager.list(&agent.to_string()) {
                let manager = self.process_manager.clone();
                tokio::spawn(async move { manager.kill(&p.id).await });
            }
        }
        stopped.len()
    }

    /// Say in the conversation that the task ended here. Without this the next
    /// message would look like a part of the stopped task, and it could run again.
    pub(crate) fn mark_stopped(&self, agent: AgentId) {
        use openfang_types::message::{Message, Role};
        let Some(entry) = self.registry.get(agent) else {
            return;
        };
        let saved = self
            .memory
            .get_session(entry.session_id)
            .and_then(|session| match session {
                Some(mut s) if s.messages.last().is_some_and(|m| m.role == Role::User) => {
                    s.messages.push(Message::assistant(
                        "[The person stopped this task here. I go on only if they ask.]",
                    ));
                    self.memory.save_session(&s)
                }
                _ => Ok(()),
            });
        if let Err(e) = saved {
            tracing::warn!("Cannot note the stop: {e}");
        }
    }

    /// Give a message to an agent that is at work. It sees it at its next step.
    pub fn add_followup(&self, agent: AgentId, text: &str) -> Result<(), String> {
        if text.trim().is_empty() {
            return Err("The message is empty.".into());
        }
        if !self.work.is_working(agent) {
            return Err("This agent does not work now. Send it a normal message.".into());
        }
        self.work
            .followups
            .entry(agent)
            .or_default()
            .push(text.to_string());
        Ok(())
    }

    pub fn take_followups_of(&self, agent: AgentId) -> Vec<String> {
        self.work
            .followups
            .remove(&agent)
            .map_or_else(Vec::new, |(_, v)| v)
    }

    /// Messages that came in the moment a run ended: start a new turn for them.
    pub(crate) fn run_late_followups(&self, agent: AgentId) {
        let late = self.take_followups_of(agent);
        let me = self.self_handle.get().and_then(|w| w.upgrade());
        if let (false, Some(kernel)) = (late.is_empty(), me) {
            tokio::spawn(async move {
                let _ = kernel
                    .run_background(agent, "Follow-up", &late.join("\n"))
                    .await;
            });
        }
    }

    /// Copy an agent with its conversation, to go another way from here.
    pub fn fork(&self, agent: AgentId, name: &str) -> Result<AgentId, String> {
        let name = name.trim();
        if name.is_empty()
            || name.len() > 256
            || name.contains(['/', '\\'])
            || name.contains(char::is_control)
        {
            return Err("Give the copy a simple name.".into());
        }
        if self.registry.find_by_name(name).is_some() {
            return Err(format!("There is already an agent named '{name}'"));
        }
        let source = self.registry.get(agent).ok_or("No agent with this id")?;
        let mut manifest = source.manifest.clone();
        manifest.name = name.to_string();
        // Its own folders. The files of the first agent stay where they are.
        manifest.workspace = None;
        manifest.state_dir = None;
        let id = self
            .spawn_agent_with_parent(manifest, source.parent, None)
            .map_err(|e| e.to_string())?;
        let fail = |e: openfang_types::error::OpenFangError| e.to_string();
        if let Some(mut session) = self.memory.get_session(source.session_id).map_err(fail)? {
            let copy = self.registry.get(id).ok_or("The copy is gone")?;
            session.id = copy.session_id;
            session.agent_id = id;
            self.memory.save_session(&session).map_err(fail)?;
        }
        Ok(id)
    }

    /// The agent's own instructions, plus the ones the user gives to all agents.
    pub(crate) fn with_instructions(&self, own: &str) -> String {
        let all = lock(&self.desk.desk).instructions.trim().to_string();
        if all.is_empty() {
            return own.to_string();
        }
        format!("{own}\n\n## What the user wants from every agent\n{all}")
    }

    pub(crate) fn goal_tool(
        &self,
        tool: &str,
        input: &serde_json::Value,
    ) -> Result<String, String> {
        let s = |key: &str| input[key].as_str().unwrap_or("");
        match tool {
            "goal_list" => serde_json::to_string(&self.desk.get().goals).map_err(|e| e.to_string()),
            "goal_add" => self
                .desk
                .add_goal(s("text"))
                .map(|id| format!("Goal saved (id {id})")),
            _ => self
                .desk
                .update_goal(s("id"), s("note"), input["done"].as_bool())
                .map(|()| "Saved.".to_string()),
        }
    }

    pub(crate) fn note_made_file(&self, agent: &str, path: &Path) {
        self.desk.note_made(agent, path);
    }

    /// Save a sign-in. The password goes in the encrypted vault.
    pub fn save_login(&self, site: &str, username: &str, password: &str) -> Result<String, String> {
        let site = site.trim();
        let site = if site.contains("://") {
            site.to_string()
        } else {
            format!("https://{site}")
        };
        let url = url::Url::parse(&site).map_err(|_| "This is not a site address.")?;
        let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1"));
        if url.scheme() != "https" && !(url.scheme() == "http" && local) {
            return Err("Only https sites: others send the password in the open.".into());
        }
        if password.is_empty() {
            return Err("The password is empty.".into());
        }
        let login = Login {
            id: new_id(),
            origin: url.origin().ascii_serialization(),
            username: username.trim().into(),
        };
        self.vault_set(&format!("login:{}", login.id), password)?;
        openfang_runtime::redact::hide(password);
        let old: Vec<String> = self.desk.change(|d| {
            let same = |l: &Login| l.origin == login.origin && l.username == login.username;
            let old = d
                .logins
                .iter()
                .filter(|l| same(l))
                .map(|l| l.id.clone())
                .collect();
            d.logins.retain(|l| !same(l));
            d.logins.push(login.clone());
            Ok(old)
        })?;
        for id in old {
            self.remove_credential(&format!("login:{id}"));
        }
        Ok(login.id)
    }

    pub fn remove_login(&self, id: &str) -> Result<(), String> {
        self.desk.change(|d| {
            let before = d.logins.len();
            d.logins.retain(|l| l.id != id);
            if d.logins.len() == before {
                return Err("No sign-in with this id".into());
            }
            Ok(())
        })?;
        self.remove_credential(&format!("login:{id}"));
        Ok(())
    }

    pub(crate) fn find_login(
        &self,
        origin: &str,
        username: &str,
    ) -> Result<(String, String), String> {
        let mut found: Vec<Login> = self.desk.get().logins;
        found.retain(|l| l.origin == origin && (username.is_empty() || l.username == username));
        match found.as_slice() {
            [] => Err(format!(
                "No saved sign-in for {origin}. The user can add one on the Approvals page, or use browser_ask_person."
            )),
            [one] => self
                .resolve_credential(&format!("login:{}", one.id))
                .map(|password| (one.username.clone(), password))
                .ok_or_else(|| "The password store is locked.".to_string()),
            many => Err(format!(
                "There is more than one account. Choose 'username': {}",
                many.iter().map(|l| l.username.as_str()).collect::<Vec<_>>().join(", ")
            )),
        }
    }

    /// Hide saved passwords from the first moment, also if they show up in a file.
    pub(crate) fn hide_saved_passwords(&self) {
        for l in self.desk.get().logins {
            if let Some(p) = self.resolve_credential(&format!("login:{}", l.id)) {
                openfang_runtime::redact::hide(&p);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rules_block_first_and_allow_only_what_they_say() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("desk.json");
        let d = DeskFile::load(file.clone()).unwrap();
        d.add_rule("shell_exec", "git status", Effect::Allow)
            .unwrap();
        d.add_rule("web_fetch", "https://a.com", Effect::Allow)
            .unwrap();
        d.add_rule("*", "Work Secret", Effect::Block).unwrap();
        assert!(d.add_rule("*", "", Effect::Allow).is_err());
        assert!(d.add_rule("shell_exec", "", Effect::Allow).is_err());

        // Read again from disk.
        let d = DeskFile::load(file.clone()).unwrap();
        let cmd = |c: &str| d.rule_for("shell_exec", &json!({ "command": c }), None);
        assert_eq!(cmd("git status -s"), Some(Effect::Allow));
        assert_eq!(cmd("git status; ls"), None);
        assert_eq!(cmd("git status work  secret"), Some(Effect::Block));
        let url = |u: &str| d.rule_for("web_fetch", &json!({ "url": u }), None);
        assert_eq!(url("https://a.com/x"), Some(Effect::Allow));
        assert_eq!(url("https://a.com.evil.com/"), None);
        assert_eq!(url("https://a.com@evil.com/"), None);

        std::fs::write(&file, "{ broken").unwrap();
        assert!(DeskFile::load(file).is_err());
    }

    #[test]
    fn stop_ends_the_run_and_forgets_it() {
        let work = Arc::new(Work::default());
        let (a, b) = (AgentId::new(), AgentId::new());
        let (run, stop) = futures::future::abortable(std::future::pending::<()>());
        let (_other, stop_b) = futures::future::abortable(std::future::pending::<()>());
        let guard = work.start(a, stop);
        let _guard_b = work.start(b, stop_b);
        assert_eq!(work.stop(Some(a)), vec![a]);
        assert!(run.is_aborted());
        drop(guard);
        assert!(!work.is_working(a) && work.is_working(b));
    }
}
