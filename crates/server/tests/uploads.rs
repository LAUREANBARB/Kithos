mod common;

use axum::http::StatusCode;
use common::{call, first_text_channel, get_bytes, register, setup_with_uploads, upload};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nnot a real image";

#[tokio::test]
async fn an_uploaded_image_attaches_to_a_message_and_is_served() {
    let (app, _pool, _dir) = setup_with_uploads().await;
    let (token, _) = register(&app, "dvrkxn", "correct horse battery").await;
    let channel = first_text_channel(&app, &token).await;

    let (status, file) = upload(&app, &token, "cat.png", "image/png", PNG).await;
    assert_eq!(status, StatusCode::OK);
    let id = file["id"].as_i64().expect("upload id");
    let url = file["url"].as_str().expect("upload url").to_string();

    let (status, sent) = call(
        &app,
        "POST",
        &format!("/channels/{channel}/messages"),
        Some(&token),
        Some(serde_json::json!({ "body": "", "attachment_ids": [id] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(sent["body"], "");
    let attached = sent["attachments"].as_array().expect("attachments");
    assert_eq!(attached.len(), 1);
    assert_eq!(attached[0]["filename"], "cat.png");
    assert_eq!(attached[0]["mime"], "image/png");
    assert_eq!(attached[0]["url"], url);

    let (status, page) = call(&app, "GET", &format!("/channels/{channel}/messages"), Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["messages"][0]["attachments"][0]["url"], url);

    let (status, headers, bytes) = get_bytes(&app, &url).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, PNG);
    assert_eq!(headers["content-type"], "image/png");
    assert!(headers["content-disposition"].to_str().unwrap().starts_with("inline"));
    assert_eq!(headers["x-content-type-options"], "nosniff");
}

#[tokio::test]
async fn non_image_files_download_instead_of_rendering() {
    let (app, _pool, _dir) = setup_with_uploads().await;
    let (token, _) = register(&app, "dvrkxn", "correct horse battery").await;

    let (status, file) = upload(&app, &token, "notes.txt", "text/plain", b"hello").await;
    assert_eq!(status, StatusCode::OK);

    let url = file["url"].as_str().expect("upload url");
    let (status, headers, bytes) = get_bytes(&app, url).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, b"hello");
    assert_eq!(headers["content-type"], "text/plain");
    assert!(headers["content-disposition"].to_str().unwrap().starts_with("attachment"));
}

#[tokio::test]
async fn disallowed_file_types_are_rejected() {
    let (app, _pool, _dir) = setup_with_uploads().await;
    let (token, _) = register(&app, "dvrkxn", "correct horse battery").await;

    let (status, body) = upload(
        &app,
        &token,
        "payload.svg",
        "image/svg+xml",
        b"<svg onload=\"alert(1)\"></svg>",
    )
    .await;

    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(body["error"], "file type not allowed");
}

#[tokio::test]
async fn empty_files_are_rejected() {
    let (app, _pool, _dir) = setup_with_uploads().await;
    let (token, _) = register(&app, "dvrkxn", "correct horse battery").await;

    let (status, body) = upload(&app, &token, "empty.png", "image/png", b"").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "empty file");
}

#[tokio::test]
async fn uploads_require_a_token() {
    let (app, _pool, _dir) = setup_with_uploads().await;

    let (status, _) = upload(&app, "not-a-token", "cat.png", "image/png", PNG).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn another_user_cannot_attach_your_upload() {
    let (app, _pool, _dir) = setup_with_uploads().await;
    let (alice, _) = register(&app, "alice", "correct horse battery").await;
    let (bob, _) = register(&app, "bob", "correct horse battery").await;
    let channel = first_text_channel(&app, &bob).await;

    let (_, file) = upload(&app, &alice, "cat.png", "image/png", PNG).await;
    let id = file["id"].as_i64().unwrap();

    let (status, body) = call(
        &app,
        "POST",
        &format!("/channels/{channel}/messages"),
        Some(&bob),
        Some(serde_json::json!({ "body": "stealing", "attachment_ids": [id] })),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "unknown attachment");
}

#[tokio::test]
async fn an_upload_can_only_be_attached_once() {
    let (app, _pool, _dir) = setup_with_uploads().await;
    let (token, _) = register(&app, "dvrkxn", "correct horse battery").await;
    let channel = first_text_channel(&app, &token).await;
    let (_, file) = upload(&app, &token, "cat.png", "image/png", PNG).await;
    let id = file["id"].as_i64().unwrap();

    let (first, _) = call(
        &app,
        "POST",
        &format!("/channels/{channel}/messages"),
        Some(&token),
        Some(serde_json::json!({ "body": "first", "attachment_ids": [id] })),
    )
    .await;
    assert_eq!(first, StatusCode::OK);

    let (second, body) = call(
        &app,
        "POST",
        &format!("/channels/{channel}/messages"),
        Some(&token),
        Some(serde_json::json!({ "body": "second", "attachment_ids": [id] })),
    )
    .await;
    assert_eq!(second, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "attachment already used");
}

#[tokio::test]
async fn an_oversized_upload_is_refused() {
    let (app, _pool, _dir) = setup_with_uploads().await;
    let (token, _) = register(&app, "dvrkxn", "correct horse battery").await;

    let huge = vec![0u8; 26 * 1024 * 1024];
    let (status, _) = upload(&app, &token, "huge.png", "image/png", &huge).await;

    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}
