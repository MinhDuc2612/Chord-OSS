//! Chord on the phone.
//!
//! The page itself is the same one. This module opens a second door for it on
//! the home network. The door is shut until the person opens it, and it lets in
//! only phones that scanned a one-time code. Each phone gets its own key in a
//! cookie; Chord keeps only the hash, so one phone can be removed at any time.

use crate::routes::AppState;
use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use openfang_runtime::gate::PHONE_PORT;
use sha2::{Digest, Sha256};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const COOKIE: &str = "chord_phone";
/// Set by [`guard`] only, so the chat socket knows which phone it serves.
const PHONE_HEADER: &str = "x-chord-phone";

/// Why the door did not open, for the settings page.
static PROBLEM: Mutex<Option<String>> = Mutex::new(None);

/// A new key for one phone.
pub fn new_key() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// The hash of a phone's key. It is the phone's id in the list of devices.
pub fn key_id(key: &str) -> String {
    hex::encode(Sha256::digest(key.as_bytes()))
}

/// The cookie that signs one phone in. Page scripts cannot read it.
pub fn cookie(key: &str) -> String {
    format!("{COOKIE}={key}; Path=/; Max-Age=31536000; HttpOnly; SameSite=Strict")
}

/// The phone behind a request that came through [`guard`].
pub fn sender(headers: &HeaderMap) -> Option<String> {
    headers
        .get(PHONE_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(String::from)
}

/// Returns when this phone may no longer be connected. Never, for the computer.
pub async fn removed(state: &AppState, phone: Option<&str>) {
    let Some(id) = phone else {
        return std::future::pending().await;
    };
    while allowed(state, id) {
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

fn allowed(state: &AppState, id: &str) -> bool {
    state.kernel.pairing.enabled() && state.kernel.pairing.has_device(id)
}

/// The same page and API, for phones only.
pub fn door(state: Arc<AppState>, app: Router) -> Router {
    app.layer(axum::middleware::from_fn_with_state(state, guard))
}

/// Keep the door in step with the switch, for as long as Chord runs.
pub fn start(state: Arc<AppState>, app: Router) {
    let door = door(state.clone(), app);
    tokio::spawn(async move {
        let on = || state.kernel.pairing.enabled();
        loop {
            while !on() {
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            match tokio::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, PHONE_PORT)).await {
                Ok(listener) => {
                    *PROBLEM.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    let service = door
                        .clone()
                        .into_make_service_with_connect_info::<SocketAddr>();
                    tokio::select! {
                        _ = async { axum::serve(listener, service).await } => {}
                        _ = async { while on() { tokio::time::sleep(Duration::from_millis(300)).await } } => {}
                    }
                }
                Err(e) => {
                    tracing::warn!("Phone access: cannot open port {PHONE_PORT}: {e}");
                    *PROBLEM.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!(
                        "Port {PHONE_PORT} is in use. Is another Chord open? Close it."
                    ));
                    tokio::time::sleep(Duration::from_secs(3)).await;
                }
            }
        }
    });
}

fn refuse(code: StatusCode, why: &str) -> Response {
    (code, Json(serde_json::json!({ "error": why }))).into_response()
}

/// Home networks and Tailscale. Not the open internet.
fn is_near(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            ip.is_loopback() || ip.is_private() || ip.is_link_local() || is_tailscale(ip)
        }
        IpAddr::V6(_) => false,
    }
}

fn is_tailscale(ip: Ipv4Addr) -> bool {
    ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1])
}

fn same_origin(headers: &HeaderMap) -> bool {
    let text = |name| headers.get(name).and_then(|v| v.to_str().ok());
    match text(header::ORIGIN) {
        Some(origin) => origin.split_once("://").map(|(_, h)| h) == text(header::HOST),
        None => !headers.contains_key(header::ORIGIN),
    }
}

fn phone_key(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('='))
}

/// Everything that comes through the door passes here first.
async fn guard(State(state): State<Arc<AppState>>, mut req: Request<Body>, next: Next) -> Response {
    let near = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .is_some_and(|c| is_near(c.0.ip()));
    if !near || !state.kernel.pairing.enabled() {
        return refuse(StatusCode::FORBIDDEN, "Phone access is off");
    }

    // Another website may not use this phone's cookie.
    if !same_origin(req.headers()) {
        return refuse(StatusCode::FORBIDDEN, "Wrong origin");
    }
    let id = phone_key(req.headers())
        .map(key_id)
        .filter(|id| allowed(&state, id));

    req.headers_mut().remove(header::AUTHORIZATION);
    req.headers_mut().remove("x-api-key");
    req.headers_mut().remove(PHONE_HEADER);

    let path = req.uri().path().to_string();
    let is_get = req.method() == Method::GET;
    let free = is_get
        && matches!(
            path.as_str(),
            "/" | "/logo.png" | "/favicon.ico" | "/touch-icon.png" | "/manifest.json"
        );
    let pairs = path == "/api/pairing/complete" && req.method() == Method::POST;
    if id.is_none() && !free && !pairs {
        if path == "/api/auth/check" {
            return Json(serde_json::json!({ "mode": "phone" })).into_response();
        }
        return refuse(StatusCode::UNAUTHORIZED, "Unauthorized");
    }
    // Only the person at the computer lets phones in, opens UAS or shuts Chord down.
    if !pairs
        && (path.starts_with("/api/phone")
            || path.starts_with("/api/pairing")
            || path == "/api/shutdown"
            || ((path == "/api/uas" || path.starts_with("/api/uas/plans")) && !is_get))
    {
        return refuse(StatusCode::FORBIDDEN, "Do this on the computer");
    }

    // From here on the phone counts as the computer's own page.
    let key = state.kernel.config.api_key.trim();
    if key.is_empty() {
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 0))));
    } else if let Ok(v) = HeaderValue::from_str(&format!("Bearer {key}")) {
        req.headers_mut().insert(header::AUTHORIZATION, v);
    }
    if let Some(v) = id.and_then(|id| HeaderValue::from_str(&id).ok()) {
        req.headers_mut().insert(PHONE_HEADER, v);
    }
    next.run(req).await
}

/// This computer's address on the way to `target`. Sends nothing.
fn address_towards(target: Ipv4Addr) -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((target, 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if is_near(IpAddr::V4(ip)) && !ip.is_loopback() => Some(ip),
        _ => None,
    }
}

/// GET /api/phone: is the door open, and which phones may come in.
pub async fn status(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let mut phones = state.kernel.pairing.list_devices();
    phones.sort_by_key(|d| d.paired_at);
    let phones: Vec<_> = phones
        .into_iter()
        .map(|d| {
            serde_json::json!({
                "id": d.device_id,
                "name": d.display_name,
                "since": d.paired_at.to_rfc3339(),
            })
        })
        .collect();
    let on = state.kernel.pairing.enabled();
    let problem = PROBLEM.lock().unwrap_or_else(|e| e.into_inner()).clone();
    Json(serde_json::json!({ "on": on, "problem": problem.filter(|_| on), "phones": phones }))
}

/// POST /api/phone `{"on": true}`: open or shut the door, and remember it.
pub async fn switch(
    State(state): State<Arc<AppState>>,
    Json(body): Json<serde_json::Value>,
) -> Response {
    let Some(on) = body["on"].as_bool() else {
        return refuse(StatusCode::BAD_REQUEST, "\"on\" must be true or false");
    };
    // Shut first: if saving fails, the door is still shut now.
    if !on {
        state.kernel.pairing.set_enabled(false);
    }
    let saved = crate::routes::config_set(
        State(state.clone()),
        Json(serde_json::json!({ "path": "pairing.enabled", "value": on })),
    )
    .await
    .into_response();
    if !saved.status().is_success() {
        return saved;
    }
    state.kernel.pairing.set_enabled(on);
    status(State(state)).await.into_response()
}

/// POST /api/phone/code: a one-time link for one phone, as a picture to scan.
pub async fn code(State(state): State<Arc<AppState>>) -> Response {
    let request = match state.kernel.pairing.create_pairing_request() {
        Ok(r) => r,
        Err(e) => return refuse(StatusCode::BAD_REQUEST, &e),
    };
    let lan = address_towards(Ipv4Addr::new(192, 0, 2, 1)).filter(|ip| !is_tailscale(*ip));
    let tailscale =
        address_towards(Ipv4Addr::new(100, 100, 100, 100)).filter(|ip| is_tailscale(*ip));
    let mut links = Vec::new();
    for (kind, ip) in [("wifi", lan), ("tailscale", tailscale)] {
        let Some(ip) = ip else { continue };
        let url = format!("http://{ip}:{PHONE_PORT}/#pair={}", request.token);
        let Ok(qr) = qrcode::QrCode::new(&url) else {
            continue;
        };
        let picture = qr
            .render::<qrcode::render::svg::Color>()
            .min_dimensions(240, 240)
            .build();
        links.push(serde_json::json!({ "kind": kind, "url": url, "picture": picture }));
    }
    if links.is_empty() {
        return refuse(
            StatusCode::SERVICE_UNAVAILABLE,
            "This computer is not on a network. Connect it to Wi-Fi first.",
        );
    }
    Json(serde_json::json!({ "links": links, "until": request.expires_at.to_rfc3339() }))
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_near_addresses_may_knock() {
        for (ip, near) in [
            ("192.168.1.20", true),
            ("10.0.0.4", true),
            ("172.20.10.2", true),
            ("100.101.2.3", true),
            ("100.20.2.3", false),
            ("8.8.8.8", false),
            ("::1", false),
        ] {
            assert_eq!(is_near(ip.parse().unwrap()), near, "{ip}");
        }
    }

    #[test]
    fn the_id_does_not_show_the_key() {
        let key = new_key();
        assert_eq!(key.len(), 64);
        assert_ne!(key_id(&key), key);
        assert!(cookie(&key).contains("HttpOnly; SameSite=Strict"));
    }
}
