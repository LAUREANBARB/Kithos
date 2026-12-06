mod common;

use axum::http::StatusCode;
use common::{call, register, setup};

#[tokio::test]
async fn profile_changes_are_persisted() {
    let (app, _) = setup().await;
    let (token, _) = register(&app, "dvrkxn", "correct horse battery").await;

    let (status, updated) = call(
        &app,
        "PATCH",
        "/me",
        Some(&token),
        Some(serde_json::json!({ "display_name": "  Renamed  ", "bio": "  about me  " })),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["display_name"], "Renamed");
    assert_eq!(updated["bio"], "about me");

    let (_, me) = call(&app, "GET", "/me", Some(&token), None).await;
    assert_eq!(me["display_name"], "Renamed");
    assert_eq!(me["bio"], "about me");
}

#[tokio::test]
async fn profile_update_can_change_one_field_alone() {
    let (app, _) = setup().await;
    let (token, _) = register(&app, "dvrkxn", "correct horse battery").await;

    let (status, updated) = call(
        &app,
        "PATCH",
        "/me",
        Some(&token),
        Some(serde_json::json!({ "bio": "only the bio" })),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["display_name"], "Test User");
    assert_eq!(updated["bio"], "only the bio");
}

#[tokio::test]
async fn profile_rejects_invalid_values() {
    let (app, _) = setup().await;
    let (token, _) = register(&app, "dvrkxn", "correct horse battery").await;

    let (empty_name, _) = call(
        &app,
        "PATCH",
        "/me",
        Some(&token),
        Some(serde_json::json!({ "display_name": "   " })),
    )
    .await;
    assert_eq!(empty_name, StatusCode::BAD_REQUEST);

    let (long_bio, _) = call(
        &app,
        "PATCH",
        "/me",
        Some(&token),
        Some(serde_json::json!({ "bio": "x".repeat(501) })),
    )
    .await;
    assert_eq!(long_bio, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn profile_update_requires_a_token() {
    let (app, _) = setup().await;

    let (status, _) = call(
        &app,
        "PATCH",
        "/me",
        None,
        Some(serde_json::json!({ "display_name": "Nobody" })),
    )
    .await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn logout_revokes_the_session_token() {
    let (app, _) = setup().await;
    let (token, _) = register(&app, "dvrkxn", "correct horse battery").await;

    let (status, _) = call(&app, "POST", "/auth/logout", Some(&token), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (me_after, _) = call(&app, "GET", "/me", Some(&token), None).await;
    assert_eq!(me_after, StatusCode::UNAUTHORIZED);

    let (again, _) = call(&app, "POST", "/auth/logout", Some(&token), None).await;
    assert_eq!(again, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn logout_without_a_token_is_refused() {
    let (app, _) = setup().await;

    let (status, _) = call(&app, "POST", "/auth/logout", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
