mod common;

use axum::http::StatusCode;
use common::{call, first_text_channel, first_voice_channel, register, setup_with_livekit, setup_with_uploads};

#[tokio::test]
async fn joining_a_voice_channel_returns_a_scoped_token() {
    let (app, _pool, _dir) = setup_with_livekit().await;
    let (token, _) = register(&app, "dvrkxn", "correct horse battery").await;
    let channel = first_voice_channel(&app, &token).await;

    let (status, joined) = call(&app, "POST", &format!("/channels/{channel}/join"), Some(&token), None).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(joined["room"], format!("channel-{channel}"));
    assert_eq!(joined["url"], "ws://127.0.0.1:7880");
    let jwt = joined["token"].as_str().expect("token");
    assert_eq!(jwt.split('.').count(), 3);
}

#[tokio::test]
async fn joining_a_text_channel_is_refused() {
    let (app, _pool, _dir) = setup_with_livekit().await;
    let (token, _) = register(&app, "dvrkxn", "correct horse battery").await;
    let channel = first_text_channel(&app, &token).await;

    let (status, body) = call(&app, "POST", &format!("/channels/{channel}/join"), Some(&token), None).await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "not a voice channel");
}

#[tokio::test]
async fn joining_without_a_token_is_refused() {
    let (app, _pool, _dir) = setup_with_livekit().await;
    let (token, _) = register(&app, "dvrkxn", "correct horse battery").await;
    let channel = first_voice_channel(&app, &token).await;

    let (status, _) = call(&app, "POST", &format!("/channels/{channel}/join"), None, None).await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn joining_fails_clearly_when_voice_is_not_configured() {
    let (app, _pool, _dir) = setup_with_uploads().await;
    let (token, _) = register(&app, "dvrkxn", "correct horse battery").await;
    let channel = first_voice_channel(&app, &token).await;

    let (status, body) = call(&app, "POST", &format!("/channels/{channel}/join"), Some(&token), None).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "voice is not configured");
}
