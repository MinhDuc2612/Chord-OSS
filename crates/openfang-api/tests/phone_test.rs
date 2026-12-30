//! The phone door: who gets in, and who does not.

use openfang_kernel::OpenFangKernel;
use openfang_types::config::KernelConfig;
use std::net::SocketAddr;
use std::sync::Arc;

#[tokio::test(flavor = "multi_thread")]
async fn only_paired_phones_get_in() {
    let tmp = tempfile::tempdir().unwrap();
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
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let door = openfang_api::phone::door(state, app);
    tokio::spawn(async move {
        axum::serve(
            listener,
            door.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
    });

    let web = reqwest::Client::new();
    let get = |path: &str| web.get(format!("{base}{path}"));

    // A stranger sees the empty page and nothing else, even with the computer's key.
    assert_eq!(get("/").send().await.unwrap().status(), 200);
    assert_eq!(get("/api/agents").send().await.unwrap().status(), 401);
    let r = get("/api/agents").bearer_auth("computer-key").send().await;
    assert_eq!(r.unwrap().status(), 401);
    let r = get("/api/agents").header("x-chord-phone", "x").send().await;
    assert_eq!(r.unwrap().status(), 401);
    let shown: serde_json::Value = get("/api/auth/check")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(shown["mode"], "phone");

    // A code works once.
    let code = kernel.pairing.create_pairing_request().unwrap().token;
    let pair = |code: String| {
        web.post(format!("{base}/api/pairing/complete"))
            .json(&serde_json::json!({ "token": code, "display_name": "Phone" }))
            .send()
    };
    assert_eq!(pair("0".repeat(64)).await.unwrap().status(), 400);
    let r = pair(code.clone()).await.unwrap();
    assert_eq!(r.status(), 200);
    let cookie = r.headers()["set-cookie"].to_str().unwrap();
    let cookie = cookie.split(';').next().unwrap().to_string();
    assert_eq!(pair(code).await.unwrap().status(), 400);

    // The paired phone works, but may not let others in or shut Chord down.
    let get = |path: &str| get(path).header("cookie", &cookie);
    assert_eq!(get("/api/tools").send().await.unwrap().status(), 200);
    assert_eq!(get("/api/phone").send().await.unwrap().status(), 403);
    for path in [
        "/api/phone",
        "/api/phone/code",
        "/api/pairing/request",
        "/api/shutdown",
    ] {
        let r = web.post(format!("{base}{path}")).header("cookie", &cookie);
        assert_eq!(r.send().await.unwrap().status(), 403, "{path}");
    }
    let r = get("/api/tools").header("origin", "http://evil.example");
    assert_eq!(r.send().await.unwrap().status(), 403);

    // Removed, or switched off: out at once.
    kernel.pairing.set_enabled(false);
    assert_eq!(get("/api/tools").send().await.unwrap().status(), 403);
    kernel.pairing.set_enabled(true);
    assert_eq!(get("/api/tools").send().await.unwrap().status(), 200);
    let id = kernel.pairing.list_devices()[0].device_id.clone();
    kernel.pairing.remove_device(&id).unwrap();
    assert_eq!(get("/api/tools").send().await.unwrap().status(), 401);
    kernel.shutdown();
}
