mod common;

use axum::http::StatusCode;
use common::{call, register, setup};

async fn open_dm(app: &axum::Router, token: &str, other: i64) -> i64 {
    let (status, dm) = call(&app, "POST", "/dms", Some(token), Some(serde_json::json!({ "user_id": other }))).await;
    assert_eq!(status, StatusCode::OK, "creating a dm failed: {dm}");
    dm["id"].as_i64().expect("dm channel id")
}

#[tokio::test]
async fn users_can_be_listed_for_starting_a_conversation() {
    let (app, _) = setup().await;
    let (alice, alice_id) = register(&app, "alice", "correct horse battery").await;
    register(&app, "bob", "correct horse battery").await;

    let (status, users) = call(&app, "GET", "/users", Some(&alice), None).await;

    assert_eq!(status, StatusCode::OK);
    let listed = users.as_array().expect("users");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["username"], "bob");
    assert_ne!(listed[0]["id"].as_i64(), Some(alice_id));
}

#[tokio::test]
async fn opening_a_conversation_twice_reuses_it() {
    let (app, _) = setup().await;
    let (alice, _) = register(&app, "alice", "correct horse battery").await;
    let (_, bob_id) = register(&app, "bob", "correct horse battery").await;

    let first = open_dm(&app, &alice, bob_id).await;
    let second = open_dm(&app, &alice, bob_id).await;

    assert_eq!(first, second);
}

#[tokio::test]
async fn the_conversation_list_names_the_other_person() {
    let (app, _) = setup().await;
    let (alice, _) = register(&app, "alice", "correct horse battery").await;
    let (_, bob_id) = register(&app, "bob", "correct horse battery").await;
    open_dm(&app, &alice, bob_id).await;

    let (status, dms) = call(&app, "GET", "/dms", Some(&alice), None).await;

    assert_eq!(status, StatusCode::OK);
    let listed = dms.as_array().expect("dms");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["user"]["username"], "bob");
}

#[tokio::test]
async fn messaging_yourself_is_refused() {
    let (app, _) = setup().await;
    let (alice, alice_id) = register(&app, "alice", "correct horse battery").await;

    let (status, body) = call(&app, "POST", "/dms", Some(&alice), Some(serde_json::json!({ "user_id": alice_id }))).await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "cannot message yourself");
}

#[tokio::test]
async fn a_conversation_is_private_to_its_two_members() {
    let (app, _) = setup().await;
    let (alice, _) = register(&app, "alice", "correct horse battery").await;
    let (bob, bob_id) = register(&app, "bob", "correct horse battery").await;
    let (carol, _) = register(&app, "carol", "correct horse battery").await;

    let dm = open_dm(&app, &alice, bob_id).await;

    let (sent, _) = call(&app, "POST", &format!("/channels/{dm}/messages"), Some(&alice), Some(serde_json::json!({ "body": "just us" }))).await;
    assert_eq!(sent, StatusCode::OK);

    let (read, page) = call(&app, "GET", &format!("/channels/{dm}/messages"), Some(&bob), None).await;
    assert_eq!(read, StatusCode::OK);
    assert_eq!(page["messages"][0]["body"], "just us");

    let (leak, _) = call(&app, "GET", &format!("/channels/{dm}/messages"), Some(&carol), None).await;
    assert_eq!(leak, StatusCode::FORBIDDEN);

    let (write, _) = call(&app, "POST", &format!("/channels/{dm}/messages"), Some(&carol), Some(serde_json::json!({ "body": "hello?" }))).await;
    assert_eq!(write, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_conversation_can_be_removed_from_your_list_and_reopened() {
    let (app, _) = setup().await;
    let (alice, _) = register(&app, "alice", "correct horse battery").await;
    let (bob, bob_id) = register(&app, "bob", "correct horse battery").await;
    let dm = open_dm(&app, &alice, bob_id).await;

    let (status, _) = call(&app, "POST", &format!("/channels/{dm}/dm/hide"), Some(&alice), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, mine) = call(&app, "GET", "/dms", Some(&alice), None).await;
    assert_eq!(mine.as_array().expect("dms").len(), 0);

    let (_, theirs) = call(&app, "GET", "/dms", Some(&bob), None).await;
    assert_eq!(theirs.as_array().expect("dms").len(), 1);

    let reopened = open_dm(&app, &alice, bob_id).await;
    assert_eq!(reopened, dm);

    let (_, mine) = call(&app, "GET", "/dms", Some(&alice), None).await;
    assert_eq!(mine.as_array().expect("dms").len(), 1);
}
