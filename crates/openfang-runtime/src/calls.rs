//! Runs the tool calls of one task. Both agent loops use this, so a call gets
//! the same checks when it comes from a normal answer, while the model still
//! writes, or from a script.

use crate::agent_loop::{LoopPhase, PhaseCallback};
use crate::context_budget::{truncate_tool_result_dynamic, ContextBudget};
use crate::embedding::EmbeddingDriver;
use crate::kernel_handle::KernelHandle;
use crate::llm_driver::StreamEvent;
use crate::loop_guard::{LoopGuard, LoopGuardVerdict};
use crate::mcp::McpConnection;
use crate::pick::{self, SkillCount};
use crate::script;
use crate::tool_runner;
use crate::uas;
use crate::web_search::WebToolsContext;
use openfang_skills::registry::SkillRegistry;
use openfang_types::agent::{AgentManifest, HookEvent};
use openfang_types::message::{ContentBlock, Message, MessageContent};
use openfang_types::tool::{ToolCall, ToolDefinition};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use tokio::sync::mpsc;
use tracing::{debug, warn};

/// Text of a tool result, and "is it an error".
type Outcome = (String, bool);

pub(crate) struct Caller<'a> {
    pub manifest: &'a AgentManifest,
    pub agent_id: String,
    pub guard: LoopGuard,
    pub budget: &'a ContextBudget,
    /// Everything that this agent may use.
    pub tools: &'a [ToolDefinition],
    pub allowed: Vec<String>,
    /// Tools that were found or used, so the model sees them.
    pub open: BTreeSet<String>,
    /// The person said "uas" in this task, so the tool for it is on.
    pub uas: bool,
    /// Skills that this task used, and the last thing that went wrong.
    pub used_skills: BTreeSet<String>,
    pub problem: Option<String>,
    pub kernel: Option<&'a Arc<dyn KernelHandle>>,
    pub skills: Option<&'a SkillRegistry>,
    pub embed: Option<&'a (dyn EmbeddingDriver + Send + Sync)>,
    pub mcp: Option<&'a tokio::sync::Mutex<Vec<McpConnection>>>,
    pub web: Option<&'a WebToolsContext>,
    pub browser: Option<&'a crate::browser::BrowserManager>,
    pub env: &'a [String],
    pub root: Option<&'a Path>,
    pub media: Option<&'a crate::media_understanding::MediaEngine>,
    pub tts: Option<&'a crate::tts::TtsEngine>,
    pub docker: Option<&'a openfang_types::config::DockerSandboxConfig>,
    pub processes: Option<&'a crate::process_manager::ProcessManager>,
    pub hooks: Option<&'a crate::hooks::HookRegistry>,
    pub on_phase: Option<&'a PhaseCallback>,
    pub stream: Option<mpsc::Sender<StreamEvent>>,
}

impl Caller<'_> {
    /// Get ready for this message: load the tools that fit it and those that
    /// the conversation already used. Returns text for the system prompt about
    /// skills that fit.
    pub async fn prepare(&mut self, text: &str, history: &[Message]) -> Option<String> {
        self.want(text);
        for m in history {
            if let MessageContent::Blocks(blocks) = &m.content {
                self.open.extend(blocks.iter().filter_map(|b| match b {
                    ContentBlock::ToolUse { name, .. } => Some(name.clone()),
                    _ => None,
                }));
            }
        }
        let mut out = String::new();
        if self.uas && self.allowed.iter().any(|t| t == uas::TOOL) {
            out.push_str("\n\n## UAS\nThe user said \"uas\": they want UAS to do this work. Give it the work with the `uas` tool, then tell the user what it answered.");
        }
        let best = if self.allowed.iter().any(|t| t == "skill_describe") {
            self.rank_skills(text).await
        } else {
            vec![]
        };
        if best.is_empty() {
            return (!out.is_empty()).then_some(out);
        }
        out.push_str("\n\n## Skills that may fit this message\n");
        for (name, description, _) in best.iter().take(3) {
            out.push_str(&format!("- {name}: {description}\n"));
        }
        out.push_str("If one fits, read it with skill_describe before you start.");
        Some(out)
    }

    /// Load the tools that fit this text.
    pub fn want(&mut self, text: &str) {
        self.open.extend(pick::find_tools(self.tools, text, 12));
        if uas::said(text) {
            self.uas = true;
            self.open.insert(uas::TOOL.into());
        }
    }

    /// The tools to send with the next request.
    pub fn shown(&self) -> Vec<ToolDefinition> {
        let mut tools = pick::show(self.tools, &self.open);
        tools.retain(|t| self.uas || t.name != uas::TOOL);
        tools
    }

    /// Run one call. `Err` = the agent is stuck, the task must end.
    pub async fn call(&mut self, call: &ToolCall) -> Result<ContentBlock, String> {
        let verdict = self.guard.check(&call.name, &call.input);
        let (content, is_error) = match &verdict {
            LoopGuardVerdict::CircuitBreak(msg) => {
                warn!(tool = %call.name, "Circuit breaker triggered");
                return Err(msg.clone());
            }
            LoopGuardVerdict::Block(msg) => {
                warn!(tool = %call.name, "Tool call blocked by loop guard");
                (msg.clone(), true)
            }
            _ => {
                let (text, is_error) = self.run(&call.id, &call.name, &call.input).await;
                let mut text = truncate_tool_result_dynamic(&text, self.budget);
                if let LoopGuardVerdict::Warn(msg) = &verdict {
                    text.push_str(&format!("\n\n[LOOP GUARD] {msg}"));
                }
                (text, is_error)
            }
        };
        if let Some(tx) = &self.stream {
            let event = StreamEvent::ToolExecutionResult {
                id: call.id.clone(),
                name: call.name.clone(),
                result_preview: content.chars().take(300).collect(),
                is_error,
            };
            if tx.send(event).await.is_err() {
                debug!(agent = %self.manifest.name, "Nobody listens to the stream");
            }
        }
        Ok(ContentBlock::ToolResult {
            tool_use_id: call.id.clone(),
            tool_name: call.name.clone(),
            content,
            is_error,
        })
    }

    /// Hooks around one call. Also for each call that a script makes.
    fn run<'s>(
        &'s mut self,
        id: &'s str,
        name: &'s str,
        input: &'s Value,
    ) -> Pin<Box<dyn Future<Output = Outcome> + Send + 's>> {
        Box::pin(async move {
            debug!(tool = %name, %id, "Executing tool");
            if let Some(cb) = self.on_phase {
                let tool_name = name.chars().filter(|c| !c.is_control()).take(64).collect();
                cb(LoopPhase::ToolUse { tool_name });
            }
            let before = json!({ "tool_name": name, "input": input });
            if let Err(reason) = self.hook(HookEvent::BeforeToolCall, before) {
                return (format!("Hook blocked tool '{name}': {reason}"), true);
            }
            let (text, is_error) = match name {
                uas::TOOL if !self.uas => (
                    "Not done: the user did not say \"uas\" in this message.".into(),
                    true,
                ),
                pick::TOOL_SEARCH => (self.search(input), false),
                "skill_list" if input["query"].as_str().is_some_and(|q| !q.is_empty()) => {
                    (self.search_skills(input).await, false)
                }
                "script_run" if self.allowed.iter().any(|t| t == "script_run") => {
                    self.script(id, input).await
                }
                _ => self.execute(id, name, input).await,
            };
            let after = json!({ "tool_name": name, "result": &text, "is_error": is_error });
            let _ = self.hook(HookEvent::AfterToolCall, after);
            if !is_error {
                self.problem = None;
            } else if !script::is_refusal(&text) {
                self.problem = Some(text.chars().take(300).collect());
            }
            (text, is_error)
        })
    }

    fn hook(&self, event: HookEvent, data: Value) -> Result<(), String> {
        let Some(hooks) = self.hooks else {
            return Ok(());
        };
        hooks.fire(&crate::hooks::HookContext {
            agent_name: &self.manifest.name,
            agent_id: &self.agent_id,
            event,
            data,
        })
    }

    async fn execute(&mut self, id: &str, name: &str, input: &Value) -> Outcome {
        let result = tool_runner::execute_tool(
            id,
            name,
            input,
            self.kernel,
            Some(&self.allowed),
            Some(&self.agent_id),
            self.skills,
            self.mcp,
            self.web,
            self.browser,
            (!self.env.is_empty()).then_some(self.env),
            self.root,
            self.media,
            self.manifest.exec_policy.as_ref(),
            self.tts,
            self.docker,
            self.processes,
        )
        .await;
        self.open.insert(name.to_string());
        let mut text = result.content;
        let skill = match name {
            "skill_describe" => input["name"].as_str(),
            "skill_execute" => input["skill"].as_str(),
            _ => self
                .skills
                .and_then(|r| r.find_tool_provider(name))
                .map(|s| s.manifest.skill.name.as_str()),
        };
        if let Some(skill) = skill.map(str::trim) {
            let known = self.skills.is_some_and(|r| r.get(skill).is_some());
            if known {
                self.used_skills.insert(skill.to_string());
            }
            if known && name == "skill_describe" {
                let count = self.kernel.map(|k| k.skill_count(skill));
                if let Some(note) = count.and_then(|c| c.note()) {
                    text.push_str(&format!("\n\n{note}"));
                }
            }
        }
        (text, result.is_error)
    }

    fn search(&mut self, input: &Value) -> String {
        let mut found = pick::find_tools(self.tools, input["query"].as_str().unwrap_or(""), 10);
        found.retain(|t| self.uas || t != uas::TOOL);
        if found.is_empty() {
            return "No tool fits. Try other words, in English.".into();
        }
        let mut out = String::from("Loaded. You can use these in your next step:\n");
        for t in self.tools.iter().filter(|t| found.contains(&t.name)) {
            let about: String = t.description.chars().take(120).collect();
            out.push_str(&format!("- {}: {about}\n", t.name));
        }
        self.open.extend(found);
        out
    }

    /// Name, description and count of the skills that fit, best first.
    async fn rank_skills(&self, text: &str) -> Vec<(String, String, SkillCount)> {
        let Some(registry) = self.skills else {
            return vec![];
        };
        let only = &self.manifest.skills;
        let all: Vec<_> = registry
            .list()
            .into_iter()
            .filter(|s| s.enabled && (only.is_empty() || only.contains(&s.manifest.skill.name)))
            .map(|s| {
                let skill = &s.manifest.skill;
                let count = self.kernel.map(|k| k.skill_count(&skill.name));
                (
                    skill.name.clone(),
                    skill.description.clone(),
                    count.unwrap_or_default(),
                )
            })
            .collect();
        pick::find_skills(text, &all, self.embed)
            .await
            .iter()
            .filter_map(|name| all.iter().find(|s| s.0 == *name).cloned())
            .collect()
    }

    async fn search_skills(&self, input: &Value) -> String {
        let best = self
            .rank_skills(input["query"].as_str().unwrap_or(""))
            .await;
        if best.is_empty() {
            return "No skill fits. Use skill_list with no query to see all.".into();
        }
        best.iter()
            .take(8)
            .map(|(name, description, count)| {
                format!(
                    "- {name}: {description} (worked {}, failed {})\n",
                    count.worked, count.failed
                )
            })
            .collect()
    }

    /// Run a script. Each tool call in it comes back here for all checks.
    async fn script(&mut self, id: &str, input: &Value) -> Outcome {
        let Some(code) = input["code"].as_str().filter(|c| !c.trim().is_empty()) else {
            return ("Missing 'code'".into(), true);
        };
        let (mut asks, running) = script::start(code.to_string());
        let mut calls = 0;
        let mut refused = None;
        while let Some(ask) = asks.recv().await {
            calls += 1;
            let answer = if ask.tool == "script_run" {
                Err("a script cannot start a script".to_string())
            } else {
                let (text, is_error) = self
                    .run(&format!("{id}-{calls}"), &ask.tool, &ask.input)
                    .await;
                if is_error {
                    if script::is_refusal(&text) {
                        refused = Some(text.clone());
                    }
                    Err(text)
                } else {
                    Ok(script::without_border(&text))
                }
            };
            let _ = ask.answer.send(answer);
        }
        let result = match running.await {
            Ok(r) => r,
            Err(e) => Err(format!("The script failed: {e}")),
        };
        // The gate's own words, so all the rules for a refusal apply.
        if let Some(text) = refused {
            return (text, true);
        }
        match result {
            // It can hold text from a web page or another program.
            Ok(text) => (
                crate::web_content::wrap_external_content("script", &text),
                false,
            ),
            Err(text) => (text, true),
        }
    }

    /// The task is over: count how the skills did. `problem` = why it failed.
    pub fn finish(&self, problem: Option<&str>) {
        if let Some(kernel) = self.kernel {
            for skill in &self.used_skills {
                kernel.skill_result(skill, problem.or(self.problem.as_deref()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A script reads two files; only its short answer comes back. A script
    /// cannot do what the agent itself may not do.
    #[tokio::test]
    async fn a_script_goes_through_the_same_checks() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "apples 3\n".repeat(500)).unwrap();
        std::fs::write(dir.path().join("b.txt"), "pears 4").unwrap();
        let manifest = AgentManifest::default();
        let budget = ContextBudget::new(100_000);
        let mut caller = Caller {
            manifest: &manifest,
            agent_id: "a".into(),
            guard: LoopGuard::new(Default::default()),
            budget: &budget,
            tools: &[],
            allowed: ["script_run", "file_read", "shell_exec"]
                .map(String::from)
                .to_vec(),
            open: BTreeSet::new(),
            uas: false,
            used_skills: BTreeSet::new(),
            problem: None,
            kernel: None,
            skills: None,
            embed: None,
            mcp: None,
            web: None,
            browser: None,
            env: &[],
            root: Some(dir.path()),
            media: None,
            tts: None,
            docker: None,
            processes: None,
            hooks: None,
            on_phase: None,
            stream: None,
        };
        let mut results = vec![];
        for code in [
            r#"
            let n = 0;
            for f in ["a.txt", "b.txt"] { n += tool("file_read", #{ path: f }).len(); }
            if n > 4000 { "big" } else { "small" }
            "#,
            // No person is here, so a risky call is refused and the script ends.
            r#"
            try { tool("shell_exec", #{ command: "git push" }) } catch { }
            tool("file_read", #{ path: "b.txt" })
            "#,
            // Not in the list of this agent.
            r#"tool("web_fetch", #{ url: "https://a.b" })"#,
        ] {
            let call = ToolCall {
                id: "1".into(),
                name: "script_run".into(),
                input: json!({ "code": code }),
            };
            match caller.call(&call).await.unwrap() {
                ContentBlock::ToolResult {
                    content, is_error, ..
                } => results.push((content, is_error)),
                other => panic!("{other:?}"),
            }
        }
        let (text, bad) = &results[0];
        assert!(!bad && text.contains("\nbig\n"), "{text}");
        assert!(text.len() < 400, "{text}");
        let (text, bad) = &results[1];
        assert!(*bad && text.starts_with("Not done: "), "{text}");
        let (text, bad) = &results[2];
        assert!(*bad && text.contains("Permission denied"), "{text}");
    }
}
