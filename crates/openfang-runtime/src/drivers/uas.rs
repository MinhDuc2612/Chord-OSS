//! Think with a model of UAS, also one of a plan that the person signed in to there.
//!
//! UAS keeps the keys and sign-ins. Chord sends the conversation, and gets the answer.

use crate::llm_driver::{CompletionRequest, CompletionResponse, LlmDriver, LlmError, StreamEvent};
use async_trait::async_trait;
use futures::StreamExt;
use openfang_types::message::{
    ContentBlock, Message, MessageContent, Role, StopReason, TokenUsage,
};
use openfang_types::tool::ToolCall;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::sync::mpsc::Sender;

/// UAS sends a sign of life every 20 seconds.
const SILENCE: Duration = Duration::from_secs(90);

pub struct UasDriver;

/// One message of Chord in the form of UAS. Results of tools get a message of their own.
fn put(message: &Message, out: &mut Vec<Value>) {
    let role = match message.role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
    };
    let mut results = vec![];
    let mut parts = vec![];
    match &message.content {
        MessageContent::Text(text) => parts.push(json!({ "type": "text", "text": text })),
        MessageContent::Blocks(blocks) => {
            for block in blocks {
                match block {
                    ContentBlock::Text { text, .. } => {
                        parts.push(json!({ "type": "text", "text": text }))
                    }
                    ContentBlock::Image { media_type, data } => parts.push(json!({
                        "type": "image", "mimeType": media_type,
                        "url": format!("data:{media_type};base64,{data}"),
                    })),
                    ContentBlock::ToolUse {
                        id, name, input, ..
                    } => {
                        let input = if input.is_object() {
                            input.clone()
                        } else {
                            json!({})
                        };
                        parts.push(
                            json!({ "type": "toolCall", "id": id, "name": name, "input": input }),
                        )
                    }
                    ContentBlock::ToolResult {
                        tool_use_id,
                        content,
                        is_error,
                        ..
                    } => results.push(json!({
                        "type": "toolResult", "toolCallId": tool_use_id,
                        "content": if content.is_empty() { "(empty)" } else { content },
                        "isError": is_error,
                    })),
                    _ => {}
                }
            }
        }
    }
    if !results.is_empty() {
        out.push(json!({ "role": "tool", "content": results }));
    }
    if !parts.is_empty() {
        out.push(json!({ "role": role, "content": parts }));
    }
}

/// The question for UAS. It has no temperature and no length: UAS knows what each model accepts.
fn question(request: &CompletionRequest) -> Value {
    let mut messages = vec![];
    if let Some(system) = request.system.as_deref().filter(|s| !s.is_empty()) {
        messages.push(json!({ "role": "system", "content": [{ "type": "text", "text": system }] }));
    }
    for message in &request.messages {
        put(message, &mut messages);
    }
    let mut body = json!({
        "model": request.model.strip_prefix("uas/").unwrap_or(&request.model),
        "messages": messages,
    });
    if !request.tools.is_empty() {
        let tools = request.tools.iter().map(|t| {
            let mut schema =
                openfang_types::tool::normalize_schema_for_provider(&t.input_schema, "openai");
            if schema["type"] != "object" {
                schema = json!({ "type": "object", "properties": {} });
            }
            json!({ "name": t.name, "description": t.description, "parameters": schema })
        });
        body["tools"] = tools.collect();
    }
    body
}

/// The whole answer, from the last event.
fn answer(response: &Value) -> CompletionResponse {
    let mut content = vec![];
    let mut tool_calls = vec![];
    for block in response["content"].as_array().into_iter().flatten() {
        let text = |name: &str| block[name].as_str().unwrap_or_default().to_string();
        match block["type"].as_str() {
            Some("text") => content.push(ContentBlock::Text {
                text: text("text"),
                provider_metadata: None,
            }),
            Some("toolCall") => {
                let (id, name, input) = (text("id"), text("name"), block["input"].clone());
                content.push(ContentBlock::ToolUse {
                    id: id.clone(),
                    name: name.clone(),
                    input: input.clone(),
                    provider_metadata: None,
                });
                tool_calls.push(ToolCall { id, name, input });
            }
            _ => {}
        }
    }
    let count = |name: &str| response["usage"][name].as_u64().unwrap_or(0);
    CompletionResponse {
        stop_reason: match response["stopReason"].as_str() {
            _ if !tool_calls.is_empty() => StopReason::ToolUse,
            Some("maxTokens") => StopReason::MaxTokens,
            _ => StopReason::EndTurn,
        },
        usage: TokenUsage {
            input_tokens: count("inputTokens"),
            output_tokens: count("outputTokens"),
        },
        content,
        tool_calls,
    }
}

fn problem(error: &Value) -> LlmError {
    let mut message = error["message"]
        .as_str()
        .unwrap_or("UAS gave no reason")
        .to_string();
    if let Some(url) = error["usageUrl"].as_str() {
        message = format!("{message} See your usage: {url}");
    }
    match error["code"].as_str() {
        Some("rateLimit") if error["retryable"] == true => LlmError::RateLimited {
            retry_after_ms: 5000,
        },
        Some("auth") => LlmError::AuthenticationFailed(format!("In UAS: {message}")),
        Some("modelNotFound") => LlmError::ModelNotFound(format!("In UAS: {message}")),
        _ => LlmError::Api {
            status: if error["retryable"] == true { 503 } else { 400 },
            message: format!("UAS: {message}"),
        },
    }
}

fn no(status: u16, message: &str) -> LlmError {
    LlmError::Api {
        status,
        message: message.to_string(),
    }
}

async fn ask(
    request: CompletionRequest,
    tx: Option<Sender<StreamEvent>>,
) -> Result<CompletionResponse, LlmError> {
    if !crate::uas::is_on() {
        return Err(no(
            400,
            "The link to UAS is off. Open More, UAS and turn it on.",
        ));
    }
    let Some(uas) = crate::uas::find().await else {
        return Err(no(400, "UAS is not running. Open More, UAS and start it."));
    };
    let reply = crate::uas::WEB
        .post(format!("{}/api/v1/models/chat", uas.base))
        .bearer_auth(&uas.key)
        .json(&question(&request))
        .send()
        .await
        .map_err(|e| LlmError::Http(e.to_string()))?;
    let status = reply.status().as_u16();
    if status == 404 {
        return Err(no(
            400,
            "This UAS is too old to lend its models. Update UAS.",
        ));
    }
    if status != 200 {
        let body: Value = reply.json().await.unwrap_or_default();
        let why = body["error"].as_str().unwrap_or("UAS said no");
        return Err(no(status, why));
    }

    let mut bytes = reply.bytes_stream();
    let mut rest: Vec<u8> = vec![];
    let mut shown = false;
    while let Some(chunk) = tokio::time::timeout(SILENCE, bytes.next())
        .await
        .map_err(|_| LlmError::Http("UAS is silent".into()))?
    {
        rest.extend(chunk.map_err(|e| LlmError::Http(e.to_string()))?);
        while let Some(end) = rest.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = rest.drain(..=end).collect();
            let Some(data) = line.strip_prefix(b"data: ") else {
                continue;
            };
            let event: Value =
                serde_json::from_slice(data).map_err(|e| LlmError::Parse(e.to_string()))?;
            let text = |name: &str| event[name].as_str().unwrap_or_default().to_string();
            let live = match event["type"].as_str() {
                Some("textDelta") => {
                    shown = true;
                    vec![StreamEvent::TextDelta { text: text("text") }]
                }
                Some("thinkingDelta") => vec![StreamEvent::ThinkingDelta { text: text("text") }],
                Some("toolCallStart") => vec![StreamEvent::ToolUseStart {
                    id: text("id"),
                    name: text("name"),
                }],
                Some("toolCallDelta") => vec![StreamEvent::ToolInputDelta {
                    text: text("inputJsonDelta"),
                }],
                Some("error") => return Err(problem(&event["error"])),
                Some("done") => {
                    let done = answer(&event["response"]);
                    let mut last = vec![];
                    if !shown && !done.text().is_empty() {
                        last.push(StreamEvent::TextDelta { text: done.text() });
                    }
                    for call in done.tool_calls.iter().cloned() {
                        let ToolCall { id, name, input } = call;
                        last.push(StreamEvent::ToolUseEnd { id, name, input });
                    }
                    last.push(StreamEvent::ContentComplete {
                        stop_reason: done.stop_reason,
                        usage: done.usage,
                    });
                    if let Some(tx) = &tx {
                        for event in last {
                            let _ = tx.send(event).await;
                        }
                    }
                    return Ok(done);
                }
                _ => vec![],
            };
            if let Some(tx) = &tx {
                for event in live {
                    let _ = tx.send(event).await;
                }
            }
        }
    }
    Err(LlmError::Http(
        "UAS stopped in the middle of the answer".into(),
    ))
}

#[async_trait]
impl LlmDriver for UasDriver {
    async fn complete(&self, request: CompletionRequest) -> Result<CompletionResponse, LlmError> {
        ask(request, None).await
    }

    async fn stream(
        &self,
        request: CompletionRequest,
        tx: Sender<StreamEvent>,
    ) -> Result<CompletionResponse, LlmError> {
        ask(request, Some(tx)).await
    }
}
