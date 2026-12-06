mod common;

use axum::http::StatusCode;
use common::{call, register, setup, INVITE};
use kithos_server::{app, init_memory_db, AppState};

async fn router_without_invite() -> axum::Router {
    let pool = init_memory_db().await.expect("in-memory database");
    let dir = std::env::temp_dir().join("kithos-test-closed");
    let state = AppState::with_livekit(pool, dir, None).with_invite(None);
    app(state)
}

fn body(username: &str, invite: Option<&str>) -> serde_json::Value {
    let mut value = serde_json::json!({
        "username": username,
        "display_name": "Test User",
        "password": "correct horse battery"
    });
    if let Some(invite) = invite {
        value["invite"] = serde_json::Value::String(invite.to_string());
    }
    value
}

#[tokio::test]
async fn registration_requires_the_configured_invite() {
    let (app, _) = setup().await;

    let (missing, _) = call(&app, "POST", "/auth/register", None, Some(body("alice", None))).await;
    assert_eq!(missing, StatusCode::FORBIDDEN);

    let (wrong, _) = call(&app, "POST", "/auth/register", None, Some(body("alice", Some("nope")))).await;
    assert_eq!(wrong, StatusCode::FORBIDDEN);

    let (right, _) = call(&app, "POST", "/auth/register", None, Some(body("alice", Some(INVITE)))).await;
    assert_eq!(right, StatusCode::OK);
}

#[tokio::test]
async fn registration_closes_after_the_first_account_when_no_invite_is_configured() {
    let app = router_without_invite().await;

    let (first, _) = call(&app, "POST", "/auth/register", None, Some(body("owner", None))).await;
    assert_eq!(first, StatusCode::OK);

    let (second, body) = call(&app, "POST", "/auth/register", None, Some(body("stranger", None))).await;
    assert_eq!(second, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "registration is closed");
}

#[tokio::test]
async fn repeated_failed_logins_are_throttled() {
    let (app, _) = setup().await;
    register(&app, "dvrkxn", "correct horse battery").await;

    let wrong = serde_json::json!({ "username": "dvrkxn", "password": "wrong horse battery" });
    let mut last = StatusCode::OK;
    for _ in 0..11 {
        let (status, _) = call(&app, "POST", "/auth/login", None, Some(wrong.clone())).await;
        last = status;
    }

    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn a_successful_login_clears_the_throttle() {
    let (app, _) = setup().await;
    register(&app, "dvrkxn", "correct horse battery").await;

    let wrong = serde_json::json!({ "username": "dvrkxn", "password": "wrong horse battery" });
    for _ in 0..5 {
        call(&app, "POST", "/auth/login", None, Some(wrong.clone())).await;
    }

    let right = serde_json::json!({ "username": "dvrkxn", "password": "correct horse battery" });
    let (status, _) = call(&app, "POST", "/auth/login", None, Some(right)).await;
    assert_eq!(status, StatusCode::OK);

    for _ in 0..5 {
        let (status, _) = call(&app, "POST", "/auth/login", None, Some(wrong.clone())).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
}
