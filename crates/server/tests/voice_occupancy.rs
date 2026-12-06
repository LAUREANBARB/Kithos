mod common;

use axum::http::StatusCode;
use common::{call, first_text_channel, first_voice_channel, register, setup_with_livekit};

#[tokio::test]
async fn joining_marks_occupancy_for_everyone() {
    let (app, _pool, _dir) = setup_with_livekit().await;
    let (alice, _) = register(&app, "alice", "correct horse battery").await;
    let (bob, _) = register(&app, "bob", "correct horse battery").await;
    let channel = first_voice_channel(&app, &alice).await;

    let (status, _) = call(&app, "POST", &format!("/channels/{channel}/join"), Some(&alice), None).await;
    assert_eq!(status, StatusCode::OK);

    let (status, occupancy) = call(&app, "GET", "/voice", Some(&bob), None).await;
    assert_eq!(status, StatusCode::OK);

    let listed = occupancy.as_array().expect("occupancy");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["channel_id"], channel);
    assert_eq!(listed[0]["users"][0]["username"], "alice");
}

#[tokio::test]
async fn leaving_removes_the_user() {
    let (app, _pool, _dir) = setup_with_livekit().await;
    let (alice, _) = register(&app, "alice", "correct horse battery").await;
    let channel = first_voice_channel(&app, &alice).await;

    call(&app, "POST", &format!("/channels/{channel}/join"), Some(&alice), None).await;
    let (status, _) = call(&app, "POST", &format!("/channels/{channel}/voice/leave"), Some(&alice), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, occupancy) = call(&app, "GET", "/voice", Some(&alice), None).await;
    assert_eq!(occupancy.as_array().expect("occupancy").len(), 0);
}

#[tokio::test]
async fn a_text_channel_cannot_be_joined_as_voice() {
    let (app, _pool, _dir) = setup_with_livekit().await;
    let (alice, _) = register(&app, "alice", "correct horse battery").await;
    let channel = first_text_channel(&app, &alice).await;

    let (status, _) = call(&app, "POST", &format!("/channels/{channel}/join"), Some(&alice), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (_, occupancy) = call(&app, "GET", "/voice", Some(&alice), None).await;
    assert_eq!(occupancy.as_array().expect("occupancy").len(), 0);
}
