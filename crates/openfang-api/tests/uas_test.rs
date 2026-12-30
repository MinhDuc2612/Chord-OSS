//! The door to UAS, with a pretend UAS behind it.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use hmac::{Hmac, Mac};
use openfang_kernel::OpenFangKernel;
use openfang_runtime::llm_driver::{CompletionRequest, DriverConfig};
use openfang_types::config::KernelConfig;
use openfang_types::message::{ContentBlock, Message};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

const KEY: &str = "key-of-uas";
type Seen = Arc<Mutex<Vec<String>>>;

/// It proves that it knows `key`, and writes down what it is asked.
async fn pretend_uas(key: &'static str, seen: Seen) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let health = move |headers: HeaderMap| async move {
        let nonce = headers["x-uas-challenge"].to_str().unwrap().to_string();
        let mut mac = Hmac::<sha2::Sha256>::new_from_slice(key.as_bytes()).unwrap();
        mac.update(format!("uas:{nonce}:7:{port}").as_bytes());
        let proof = hex::encode(mac.finalize().into_bytes());
        [("x-uas-proof", proof)]
    };
    let list = |State(seen): State<Seen>, headers: HeaderMap| async move {
        let sent = headers["authorization"].to_str().unwrap().to_string();
        seen.lock().unwrap().push(sent.clone());
        if sent != format!("Bearer {KEY}") {
            return (StatusCode::UNAUTHORIZED, Json(json!({}))).into_response();
        }
        Json(json!({ "chats": [{ "id": "c1" }] })).into_response()
    };
    let act = |State(seen): State<Seen>, Path(p): Path<(String, String)>, Json(b): Json<Value>| async move {
        seen.lock().unwrap().push(format!("{} {} {b}", p.0, p.1));
        Json(json!({ "ok": true }))
    };
    let stream = || async {
        let events = futures::stream::once(async { Ok::<_, std::io::Error>("data: {}\n\n") });
        let open = futures::StreamExt::chain(events, futures::stream::pending());
        axum::body::Body::from_stream(open)
    };
    let routes = || async { Json(json!({ "routes": [{ "path": "/api/v1/models/chat" }] })) };
    let models = || async {
        Json(json!({ "prices": {}, "models": [
            { "id": "chatgpt/m1", "name": "M1", "capabilities": { "toolCalling": true } },
            { "id": "paint", "name": "Paint", "pictures": "only" },
        ]}))
    };
    let settings = || async {
        Json(json!({ "secret": 1, "providers": [
            { "id": "chatgpt", "name": "ChatGPT", "kind": "plan", "enabled": true, "locked": false, "credential": "login" },
            { "id": "claude", "name": "Claude", "kind": "plan", "enabled": false, "locked": true, "credential": "none" },
        ]}))
    };
    let lend = |State(seen): State<Seen>, Json(b): Json<Value>| async move {
        seen.lock().unwrap().push(b.to_string());
        let events = [
            json!({ "type": "thinkingDelta", "text": "hm" }),
            json!({ "type": "textDelta", "text": "h\u{e9}llo" }),
            json!({ "type": "done", "response": { "stopReason": "toolCall",
                "content": [{ "type": "text", "text": "h\u{e9}llo" },
                    { "type": "toolCall", "id": "t1", "name": "look", "input": { "at": "x" } }],
                "usage": { "inputTokens": 3, "outputTokens": 4 } } }),
        ];
        let all: String = events.iter().map(|e| format!("data: {e}\n\n")).collect();
        // In small pieces, also in the middle of a letter.
        let bits: Vec<_> = all
            .into_bytes()
            .chunks(7)
            .map(|c| Ok::<_, std::io::Error>(c.to_vec()))
            .collect();
        axum::body::Body::from_stream(futures::stream::iter(bits))
    };
    let app = axum::Router::new()
        .route("/api/v1/routes", axum::routing::get(routes))
        .route("/api/v1/models", axum::routing::get(models))
        .route("/api/v1/settings", axum::routing::get(settings))
        .route("/api/v1/models/chat", axum::routing::post(lend))
        .route("/health", axum::routing::get(health))
        .route("/api/v1/chats", axum::routing::get(list))
        .route(
            "/api/v1/chats/{id}/{action}",
            axum::routing::get(stream).post(act),
        )
        .with_state(seen);
    tokio::spawn(async move { axum::serve(listener, app).await });
    port
}

#[tokio::test(flavor = "multi_thread")]
async fn the_door_to_uas() {
    let tmp = tempfile::tempdir().unwrap();
    let uas = tmp.path().join(".uas");
    std::fs::create_dir(&uas).unwrap();
    std::fs::write(
        uas.join(".env"),
        format!("OTHER=1\nUAS_API_KEY=\"{KEY}\"\n"),
    )
    .unwrap();
    // This file has one test, so nothing else reads the variable now.
    std::env::set_var("HOME", tmp.path());
    let runs_on = |port: u16| {
        let row = json!({ "pid": 7, "port": port }).to_string();
        std::fs::write(uas.join("service.json"), row).unwrap();
    };

    let mut config = KernelConfig {
        home_dir: tmp.path().to_path_buf(),
        data_dir: tmp.path().join("data"),
        api_key: "computer-key".into(),
        ..KernelConfig::default()
    };
    config.pairing.enabled = true;
    let kernel = Arc::new(OpenFangKernel::boot_with_config(config).unwrap());
    kernel.set_self_handle();
    let (app, state) =
        openfang_api::server::build_router(kernel.clone(), "127.0.0.1:0".parse().unwrap()).await;
    let serve = |router: axum::Router| async move {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let service = router.into_make_service_with_connect_info::<SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, service).await });
        base
    };
    let phone_door = serve(openfang_api::phone::door(state, app.clone())).await;
    let base = serve(app).await;
    let web = reqwest::Client::new();
    let get = |path: &str| {
        web.get(format!("{base}{path}"))
            .bearer_auth("computer-key")
            .send()
    };
    let post = |path: &str, body: Value| {
        web.post(format!("{base}{path}"))
            .bearer_auth("computer-key")
            .json(&body)
            .send()
    };

    let seen = Seen::default();
    runs_on(pretend_uas(KEY, seen.clone()).await);

    // Shut at first, and shut for strangers.
    assert_eq!(get("/api/uas/chats").await.unwrap().status(), 403);
    let r = web.get(format!("{base}/api/uas/chats")).send().await;
    assert_eq!(r.unwrap().status(), 401);
    assert!(seen.lock().unwrap().is_empty());

    // Open: the list comes, with the key of UAS and not the key of Chord.
    let r = post("/api/uas", json!({ "on": true })).await.unwrap();
    let r: Value = r.json().await.unwrap();
    assert_eq!(r, json!({ "on": true, "installed": true, "running": true }));
    let r: Value = get("/api/uas/chats").await.unwrap().json().await.unwrap();
    assert_eq!(r["chats"][0]["id"], "c1");
    assert_eq!(seen.lock().unwrap().pop().unwrap(), "Bearer key-of-uas");

    // Only the known wishes get through, and only their known parts.
    let yes = json!({ "id": "a1", "decision": "approve", "more": 1 });
    let r = post("/api/uas/chats/c1/approvals", yes).await.unwrap();
    assert_eq!(r.status(), 200);
    let sent = seen.lock().unwrap().pop().unwrap();
    assert_eq!(sent, r#"c1 approvals {"decision":"approve","id":"a1"}"#);
    let always = json!({ "id": "a1", "decision": "always" });
    for (path, body) in [
        ("c1/approvals", always),
        ("c1/merge", json!({})),
        ("..%2Fsettings/stop", json!({})),
    ] {
        let r = post(&format!("/api/uas/chats/{path}"), body).await.unwrap();
        assert_eq!(r.status(), 400, "{path}");
    }
    assert!(seen.lock().unwrap().is_empty());

    // The models of UAS are in the list of Chord, and an agent can think with one.
    let r: Value = get("/api/uas/models").await.unwrap().json().await.unwrap();
    let plan = json!({ "id": "chatgpt", "name": "ChatGPT", "on": true, "signedIn": true, "terminal": false });
    assert_eq!(r, json!({ "lends": true, "count": 1, "plans": [plan] }));
    let r = get("/api/models?provider=uas&available=true")
        .await
        .unwrap();
    let r: Value = r.json().await.unwrap();
    assert_eq!(r["models"][0]["id"], "uas/chatgpt/m1");
    let agent = kernel.registry.list()[0].id;
    kernel
        .registry
        .update_model_provider_config(
            agent,
            "x".into(),
            "y".into(),
            None,
            Some("http://127.0.0.1:1".into()),
        )
        .unwrap();
    let r = web
        .put(format!("{base}/api/agents/{agent}/model"))
        .bearer_auth("computer-key")
        .json(&json!({ "model": "uas/chatgpt/m1" }))
        .send()
        .await
        .unwrap();
    let r: Value = r.json().await.unwrap();
    assert_eq!(
        (&r["model"], &r["provider"]),
        (&json!("uas/chatgpt/m1"), &json!("uas"))
    );
    seen.lock().unwrap().clear();
    let driver = openfang_runtime::drivers::create_driver(&DriverConfig {
        provider: "uas".into(),
        api_key: None,
        base_url: None,
        skip_permissions: false,
        subprocess_timeout_secs: None,
    })
    .unwrap();
    let used = Message::user_with_blocks(vec![ContentBlock::ToolResult {
        tool_use_id: "t0".into(),
        tool_name: "look".into(),
        content: "seen".into(),
        is_error: false,
    }]);
    let question = CompletionRequest {
        model: "uas/chatgpt/m1".into(),
        messages: vec![Message::user("hi"), used],
        tools: vec![],
        max_tokens: 9,
        temperature: 0.5,
        system: Some("be kind".into()),
        thinking: None,
    };
    let answer = driver.complete(question.clone()).await.unwrap();
    assert_eq!(answer.text(), "h\u{e9}llo");
    assert_eq!(answer.tool_calls[0].input, json!({ "at": "x" }));
    assert_eq!(answer.usage.total(), 7);
    let sent: Value = serde_json::from_str(&seen.lock().unwrap().pop().unwrap()).unwrap();
    assert_eq!(sent["model"], "chatgpt/m1");
    let roles: Vec<_> = sent["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| &m["role"])
        .collect();
    assert_eq!(roles, ["system", "user", "tool"]);

    // A paired phone may read. It may not open or shut the door.
    let code = kernel.pairing.create_pairing_request().unwrap().token;
    let r = web
        .post(format!("{phone_door}/api/pairing/complete"))
        .json(&json!({ "token": code, "display_name": "Phone" }))
        .send()
        .await
        .unwrap();
    let cookie = r.headers()["set-cookie"].to_str().unwrap();
    let cookie = cookie.split(';').next().unwrap().to_string();
    let r = web
        .get(format!("{phone_door}/api/uas/chats"))
        .header("cookie", &cookie)
        .send()
        .await;
    assert_eq!(r.unwrap().status(), 200);
    let r = web
        .post(format!("{phone_door}/api/uas"))
        .header("cookie", &cookie)
        .json(&json!({ "on": false }))
        .send()
        .await;
    assert_eq!(r.unwrap().status(), 403);

    let r = web
        .post(format!("{phone_door}/api/uas/plans/chatgpt"))
        .header("cookie", &cookie)
        .json(&json!({ "do": "use" }))
        .send()
        .await;
    assert_eq!(r.unwrap().status(), 403);

    // The live stream ends when the door shuts.
    let mut live = get("/api/uas/chats/c1/stream").await.unwrap();
    assert_eq!(live.headers()["content-type"], "text/event-stream");
    assert_eq!(live.chunk().await.unwrap().unwrap(), "data: {}\n\n");
    post("/api/uas", json!({ "on": false })).await.unwrap();
    let end = tokio::time::timeout(std::time::Duration::from_secs(5), live.chunk()).await;
    assert_eq!(end.expect("the stream must end").unwrap(), None);
    assert_eq!(get("/api/uas/chats").await.unwrap().status(), 403);
    assert!(driver.complete(question).await.is_err());
    let r = get("/api/models?provider=uas&available=true")
        .await
        .unwrap();
    let r: Value = r.json().await.unwrap();
    assert_eq!(r["models"], json!([]));
    let saved = std::fs::read_to_string(tmp.path().join("config.toml")).unwrap();
    assert!(saved.contains("remote = false"), "{saved}");

    // Another program took the port. It must not get the key.
    seen.lock().unwrap().clear();
    runs_on(pretend_uas("a wrong key", seen.clone()).await);
    post("/api/uas", json!({ "on": true })).await.unwrap();
    assert_eq!(get("/api/uas/chats").await.unwrap().status(), 503);
    assert!(seen.lock().unwrap().is_empty());
}
