//! Steer UAS from Chord.
//!
//! UAS runs its own service on this computer. This module is a small, closed
//! door to it: list the chats, read one live, write a message, answer a
//! question, stop. It is shut until the person opens it, and each of the two
//! programs works without the other. The key of UAS never goes to the page.

use crate::routes::AppState;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures::StreamExt;
use openfang_runtime::uas::{self, find, home, WEB};
use openfang_types::model_catalog::{ModelCatalogEntry, ModelTier};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

fn on() -> bool {
    uas::is_on()
}

fn refuse(code: StatusCode, why: &str) -> Response {
    (code, Json(json!({ "error": why }))).into_response()
}

/// Send one request to UAS, if the door is open.
async fn call(path: &str, body: Option<Value>) -> Result<reqwest::Response, Response> {
    if !on() {
        return Err(refuse(StatusCode::FORBIDDEN, "The link to UAS is off"));
    }
    let Some(uas) = find().await else {
        return Err(refuse(StatusCode::SERVICE_UNAVAILABLE, "UAS is not on"));
    };
    let url = format!("{}/api/v1/{path}", uas.base);
    let request = match body {
        Some(body) => WEB.post(url).json(&body),
        None => WEB.get(url),
    };
    let request = request.bearer_auth(&uas.key);
    // A stream stays open. All other answers come soon.
    let request = if path.ends_with("/stream") {
        request
    } else {
        request.timeout(Duration::from_secs(60))
    };
    request
        .send()
        .await
        .map_err(|_| refuse(StatusCode::BAD_GATEWAY, "UAS does not answer. Try again."))
}

/// Give the answer of UAS to the page.
async fn pass(answer: Result<reqwest::Response, Response>) -> Response {
    let answer = match answer {
        Ok(a) => a,
        Err(refusal) => return refusal,
    };
    let status = answer.status();
    // "Unauthorized" would sign the person out of Chord.
    if status == StatusCode::UNAUTHORIZED {
        return refuse(StatusCode::BAD_GATEWAY, "UAS did not accept its own key");
    }
    match answer.json::<Value>().await {
        Ok(body) => (status, Json(body)).into_response(),
        Err(_) => refuse(
            StatusCode::BAD_GATEWAY,
            "UAS gave an answer that is not clear",
        ),
    }
}

fn good_id(id: &str) -> bool {
    (1..=100).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// GET /api/uas: is the door open, and does UAS run.
pub async fn status() -> Response {
    let on = on();
    let installed = home().is_some_and(|h| h.is_dir());
    let running = on && find().await.is_some();
    Json(json!({ "on": on, "installed": installed, "running": running })).into_response()
}

/// POST /api/uas `{"on": true}`: open or shut the door, and remember it.
pub async fn switch(State(state): State<Arc<AppState>>, Json(body): Json<Value>) -> Response {
    let Some(want) = body["on"].as_bool() else {
        return refuse(StatusCode::BAD_REQUEST, "\"on\" must be true or false");
    };
    // Shut first: if saving fails, the door is still shut now.
    if !want {
        uas::set_on(false);
    }
    let saved = crate::routes::config_set(
        State(state.clone()),
        Json(json!({ "path": "uas.remote", "value": want })),
    )
    .await
    .into_response();
    if !saved.status().is_success() {
        return saved;
    }
    uas::set_on(want);
    refresh(&state).await;
    status().await
}

/// POST /api/uas/start: start the service of UAS.
pub async fn start(State(state): State<Arc<AppState>>) -> Response {
    if !on() {
        return refuse(StatusCode::FORBIDDEN, "The link to UAS is off");
    }
    let folder = home().and_then(|h| h.parent().map(PathBuf::from));
    let Some(folder) = folder else {
        return refuse(StatusCode::INTERNAL_SERVER_ERROR, "There is no home folder");
    };
    let mut cmd = uas::command(&folder);
    // No pipes: the service stays, and it would hold them open.
    cmd.args(["serve", "--background"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let done = tokio::time::timeout(Duration::from_secs(60), cmd.status()).await;
    if !matches!(done, Ok(Ok(s)) if s.success()) || find().await.is_none() {
        return refuse(
            StatusCode::BAD_GATEWAY,
            "UAS did not start. In a terminal, run: uas doctor",
        );
    }
    refresh(&state).await;
    status().await
}

/// A JSON answer of UAS, or `None`.
async fn read(path: &str) -> Option<Value> {
    let answer = call(path, None).await.ok()?;
    if !answer.status().is_success() {
        return None;
    }
    answer.json().await.ok()
}

/// Put the models that UAS lends now into the list of Chord. Returns whether this UAS can lend.
pub async fn refresh(state: &AppState) -> bool {
    let lends = read("routes").await.is_some_and(|r| {
        r["routes"]
            .as_array()
            .is_some_and(|all| all.iter().any(|r| r["path"] == "/api/v1/models/chat"))
    });
    let list = if lends { read("models").await } else { None };
    let models = list.as_ref().map(borrowed).unwrap_or_default();
    state
        .kernel
        .model_catalog
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .set_uas_models(models);
    lends
}

/// The list of UAS as models of Chord. A model that only makes pictures cannot chat.
fn borrowed(list: &Value) -> Vec<ModelCatalogEntry> {
    let all = list["models"].as_array().into_iter().flatten();
    all.filter(|m| m["pictures"] != "only")
        .filter_map(|m| {
            let id = m["id"].as_str()?;
            let price = |side: &str| list["prices"][id][side].as_f64().unwrap_or(0.0);
            Some(ModelCatalogEntry {
                id: format!("uas/{id}"),
                display_name: m["name"].as_str().unwrap_or(id).to_string(),
                provider: "uas".into(),
                tier: ModelTier::Custom,
                context_window: m["maxContextTokens"].as_u64().unwrap_or(32_768),
                max_output_tokens: m["maxOutputTokens"].as_u64().unwrap_or(8_192),
                input_cost_per_m: price("inputPerMTokens"),
                output_cost_per_m: price("outputPerMTokens"),
                supports_tools: m["capabilities"]["toolCalling"] == true,
                supports_vision: m["capabilities"]["multimodal"] == true,
                supports_streaming: true,
                aliases: vec![],
            })
        })
        .collect()
}

/// GET /api/uas/models: how many models UAS lends, and the paid plans that it can use.
pub async fn models(State(state): State<Arc<AppState>>) -> Response {
    let settings = match call("settings", None).await {
        Ok(a) if a.status().is_success() => a.json::<Value>().await.unwrap_or_default(),
        other => return pass(other).await,
    };
    let lends = refresh(&state).await;
    let count = state
        .kernel
        .model_catalog
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .models_by_provider("uas")
        .len();
    let rows = settings["providers"].as_array().into_iter().flatten();
    let plans: Vec<Value> = rows
        .filter(|p| p["kind"] == "plan" && p["locked"] != true)
        .map(|p| {
            json!({
                "id": p["id"], "name": p["name"], "on": p["enabled"],
                "signedIn": p["credential"] == "login", "terminal": p["external"] == true,
            })
        })
        .collect();
    Json(json!({ "lends": lends, "count": count, "plans": plans })).into_response()
}

/// GET /api/uas/plans/{id}: how the sign-in goes. UAS does it and keeps it.
pub async fn plan(Path(id): Path<String>) -> Response {
    if !good_id(&id) {
        return refuse(StatusCode::BAD_REQUEST, "This is not a plan");
    }
    pass(call(&format!("settings/providers/{id}/sign-in"), None).await).await
}

/// POST /api/uas/plans/{id} `{"do": "sign-in"}` or `{"do": "use"}`
pub async fn plan_act(Path(id): Path<String>, Json(body): Json<Value>) -> Response {
    let (path, sent) = match body["do"].as_str() {
        Some("sign-in") => ("/sign-in", json!({})),
        Some("use") => ("", json!({ "enabled": true })),
        _ => return refuse(StatusCode::BAD_REQUEST, "Chord cannot ask this of UAS"),
    };
    if !good_id(&id) {
        return refuse(StatusCode::BAD_REQUEST, "This is not a plan");
    }
    pass(call(&format!("settings/providers/{id}{path}"), Some(sent)).await).await
}

/// GET /api/uas/chats
pub async fn chats() -> Response {
    pass(call("chats?limit=100", None).await).await
}

/// POST /api/uas/chats `{"folder": "~/project"}`
pub async fn create(Json(body): Json<Value>) -> Response {
    let folder = match uas::folder(body["folder"].as_str(), None) {
        Ok(f) => f,
        Err(why) => return refuse(StatusCode::BAD_REQUEST, &why),
    };
    pass(call("chats", Some(json!({ "cwd": folder }))).await).await
}

/// GET /api/uas/chats/{id}
pub async fn chat(Path(id): Path<String>) -> Response {
    if !good_id(&id) {
        return refuse(StatusCode::BAD_REQUEST, "This is not a chat");
    }
    pass(call(&format!("chats/{id}"), None).await).await
}

/// GET /api/uas/chats/{id}/stream: the chat now, then every change.
pub async fn stream(
    State(state): State<Arc<AppState>>,
    Path((id, action)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if !good_id(&id) || action != "stream" {
        return refuse(StatusCode::NOT_FOUND, "Not found");
    }
    let answer = match call(&format!("chats/{id}/stream"), None).await {
        Ok(a) if a.status().is_success() => a,
        other => return pass(other).await,
    };
    // It ends when the door shuts, or when this phone is removed.
    let phone = crate::phone::sender(&headers);
    let shut = async move {
        let closed = async {
            while on() {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        };
        tokio::select! {
            _ = closed => {}
            _ = crate::phone::removed(&state, phone.as_deref()) => {}
        }
    };
    let events = answer.bytes_stream().take_until(Box::pin(shut));
    (
        [
            (header::CONTENT_TYPE, "text/event-stream"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        Body::from_stream(events),
    )
        .into_response()
}

/// What the page may ask of one chat. Each part is copied by name, so nothing
/// else gets through: no "always allow", no other mode, no files.
fn asked(action: &str, body: &Value) -> Option<Value> {
    match action {
        "messages" => {
            let text = body["text"].as_str().filter(|t| !t.trim().is_empty())?;
            Some(json!({ "text": text }))
        }
        "approvals" => {
            let decision = body["decision"]
                .as_str()
                .filter(|d| ["approve", "deny"].contains(d))?;
            Some(json!({ "id": body["id"].as_str()?, "decision": decision }))
        }
        "stop" => Some(json!({})),
        _ => None,
    }
}

/// POST /api/uas/chats/{id}/messages, /approvals or /stop
pub async fn act(Path((id, action)): Path<(String, String)>, Json(body): Json<Value>) -> Response {
    let Some(body) = asked(&action, &body).filter(|_| good_id(&id)) else {
        return refuse(StatusCode::BAD_REQUEST, "Chord cannot ask this of UAS");
    };
    pass(call(&format!("chats/{id}/{action}"), Some(body)).await).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_wishes_get_through() {
        let sent = asked(
            "messages",
            &json!({ "text": "hi", "files": ["/etc/passwd"] }),
        );
        assert_eq!(sent, Some(json!({ "text": "hi" })));
        assert_eq!(asked("messages", &json!({ "text": "  " })), None);
        assert_eq!(
            asked("approvals", &json!({ "id": "a", "decision": "always" })),
            None
        );
        assert!(asked("approvals", &json!({ "id": "a", "decision": "deny" })).is_some());
        assert_eq!(asked("merge", &json!({})), None);
        assert!(good_id("3f2a-b_c"));
        for id in ["", "..", "a/b", "a%2Fb", "a?b"] {
            assert!(!good_id(id), "{id}");
        }
    }
}
