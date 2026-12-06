#![allow(dead_code)]

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use kithos_server::{app, init_memory_db, AppState};
use serde_json::Value;
use sqlx::sqlite::SqlitePool;
use tempfile::TempDir;
use tower::ServiceExt;

pub const PROTOCOL: &str = "1";
pub const INVITE: &str = "test-invite";

pub async fn setup() -> (Router, SqlitePool) {
    let pool = init_memory_db().await.expect("in-memory database");
    let state = AppState::new(pool.clone()).with_invite(Some(INVITE.to_string()));
    (app(state), pool)
}

pub async fn setup_with_uploads() -> (Router, SqlitePool, TempDir) {
    let dir = tempfile::tempdir().expect("temp dir");
    let pool = init_memory_db().await.expect("in-memory database");
    let state = AppState::with_livekit(pool.clone(), dir.path().to_path_buf(), None)
        .with_invite(Some(INVITE.to_string()));
    let router = app(state);
    (router, pool, dir)
}

pub async fn call(
    router: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("x-kithos-protocol", PROTOCOL);

    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }

    let request = match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };

    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, json)
}

pub async fn register(router: &Router, username: &str, password: &str) -> (String, i64) {    let body = serde_json::json!({
        "username": username,
        "display_name": "Test User",
        "password": password,
        "invite": INVITE
    });
    let (status, response) = call(router, "POST", "/auth/register", None, Some(body)).await;
    assert_eq!(status, StatusCode::OK, "registration failed: {response}");
    (
        response["token"].as_str().expect("token").to_string(),
        response["user"]["id"].as_i64().expect("user id"),
    )
}

pub async fn setup_with_livekit() -> (Router, SqlitePool, tempfile::TempDir) {
    let pool = init_memory_db().await.expect("in-memory database");
    let dir = tempfile::tempdir().expect("temp dir");
    let livekit = kithos_server::routes::LiveKitConfig {
        url: "ws://127.0.0.1:7880".to_string(),
        key: "devkey".to_string(),
        secret: "secret".to_string(),
    };
    let state = AppState::with_livekit(pool.clone(), dir.path().to_path_buf(), Some(livekit))
        .with_invite(Some(INVITE.to_string()));
    let router = app(state);
    (router, pool, dir)
}

pub async fn first_voice_channel(router: &Router, token: &str) -> i64 {
    let (status, guilds) = call(router, "GET", "/guilds", Some(token), None).await;
    assert_eq!(status, StatusCode::OK, "guild listing failed: {guilds}");
    guilds[0]["channels"]
        .as_array()
        .expect("channels")
        .iter()
        .find(|channel| channel["kind"] == "voice")
        .and_then(|channel| channel["id"].as_i64())
        .expect("a voice channel")
}

pub async fn first_text_channel(router: &Router, token: &str) -> i64 {
    let (status, guilds) = call(router, "GET", "/guilds", Some(token), None).await;
    assert_eq!(status, StatusCode::OK, "guild listing failed: {guilds}");
    guilds[0]["channels"]
        .as_array()
        .expect("channels")
        .iter()
        .find(|channel| channel["kind"] == "text")
        .and_then(|channel| channel["id"].as_i64())
        .expect("a text channel")
}

pub async fn upload(
    router: &Router,
    token: &str,
    filename: &str,
    mime: &str,
    bytes: &[u8],
) -> (StatusCode, Value) {
    const BOUNDARY: &str = "kithos-test-boundary";
    let mut body = format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: {mime}\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{BOUNDARY}--\r\n").as_bytes());

    let request = Request::builder()
        .method("POST")
        .uri("/upload")
        .header("x-kithos-protocol", PROTOCOL)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", format!("multipart/form-data; boundary={BOUNDARY}"))
        .body(Body::from(body))
        .unwrap();

    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

pub async fn get_bytes(router: &Router, uri: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
    let request = Request::builder().uri(uri).body(Body::empty()).unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, headers, bytes.to_vec())
}
