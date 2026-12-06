mod common;

use axum::http::StatusCode;
use common::{call, register, setup_with_uploads, upload};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nnot a real image";

#[tokio::test]
async fn an_avatar_must_come_from_your_own_uploads() {
    let (app, _pool, _dir) = setup_with_uploads().await;
    let (token, _) = register(&app, "alice", "correct horse battery").await;
    let (_, bob) = register(&app, "bob", "correct horse battery").await;
    let bob_token = call(&app, "POST", "/auth/login", None, Some(serde_json::json!({
        "username": "bob", "password": "correct horse battery"
    })))
    .await
    .1["token"]
        .as_str()
        .expect("bob token")
        .to_string();
    let _ = bob;

    let (_, stolen) = upload(&app, &bob_token, "cat.png", "image/png", PNG).await;
    let stolen_url = stolen["url"].as_str().expect("url").to_string();

    let (status, body) = call(
        &app,
        "PATCH",
        "/me",
        Some(&token),
        Some(serde_json::json!({ "avatar": stolen_url })),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "image must be one of your uploads");
}

#[tokio::test]
async fn an_avatar_shows_on_the_profile_and_in_lists() {
    let (app, _pool, _dir) = setup_with_uploads().await;
    let (token, _) = register(&app, "alice", "correct horse battery").await;
    let (_, file) = upload(&app, &token, "me.png", "image/png", PNG).await;
    let url = file["url"].as_str().expect("url").to_string();

    let (status, user) = call(
        &app,
        "PATCH",
        "/me",
        Some(&token),
        Some(serde_json::json!({ "avatar": url })),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(user["avatar_url"], url);

    let (_, members) = call(&app, "GET", "/guilds/1/members", Some(&token), None).await;
    assert_eq!(members[0]["user"]["avatar_url"], url);
}

#[tokio::test]
async fn an_empty_avatar_clears_it() {
    let (app, _pool, _dir) = setup_with_uploads().await;
    let (token, _) = register(&app, "alice", "correct horse battery").await;
    let (_, file) = upload(&app, &token, "me.png", "image/png", PNG).await;

    call(&app, "PATCH", "/me", Some(&token), Some(serde_json::json!({ "avatar": file["url"] }))).await;
    let (status, user) = call(&app, "PATCH", "/me", Some(&token), Some(serde_json::json!({ "avatar": "" }))).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(user["avatar_url"], serde_json::Value::Null);
}
