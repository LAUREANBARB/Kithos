mod common;

use axum::http::StatusCode;
use common::{call, first_text_channel, register, setup};

fn encode(query: &str) -> String {
    query
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

async fn send(router: &axum::Router, token: &str, channel: i64, body: &str) {
    let (status, _) = call(
        router,
        "POST",
        &format!("/channels/{channel}/messages"),
        Some(token),
        Some(serde_json::json!({ "body": body })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn search_finds_matching_messages_in_the_channel_only() {
    let (app, pool) = setup().await;
    let (token, _) = register(&app, "dvrkxn", "correct horse battery").await;
    let channel = first_text_channel(&app, &token).await;

    let other: i64 = sqlx::query_scalar(
        "insert into channels (guild_id, name, kind)
         select guild_id, 'second', 'text' from channels where id = ? returning id",
    )
    .bind(channel)
    .fetch_one(&pool)
    .await
    .unwrap();

    send(&app, &token, channel, "hello in the first channel").await;
    send(&app, &token, channel, "unrelated chatter").await;
    send(&app, &token, other, "hello in the second channel").await;

    let (status, page) = call(
        &app,
        "GET",
        &format!("/channels/{channel}/messages/search?q=hello"),
        Some(&token),
        None,
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    let bodies: Vec<&str> = page["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["body"].as_str().unwrap())
        .collect();
    assert_eq!(bodies, vec!["hello in the first channel"]);
}

#[tokio::test]
async fn search_is_case_insensitive() {
    let (app, _) = setup().await;
    let (token, _) = register(&app, "dvrkxn", "correct horse battery").await;
    let channel = first_text_channel(&app, &token).await;

    send(&app, &token, channel, "Pineapple Pizza").await;

    let (status, page) = call(
        &app,
        "GET",
        &format!("/channels/{channel}/messages/search?q={}", encode("pINeAppLe")),
        Some(&token),
        None,
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["messages"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn search_terms_are_not_read_as_fts_operators() {
    let (app, _) = setup().await;
    let (token, _) = register(&app, "dvrkxn", "correct horse battery").await;
    let channel = first_text_channel(&app, &token).await;

    send(&app, &token, channel, "talking about -and- operators").await;

    for query in ["-and", "\"quoted\"", "NOT", "a*", "operators"] {
        let (status, _) = call(
            &app,
            "GET",
            &format!("/channels/{channel}/messages/search?q={}", encode(query)),
            Some(&token),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "query {query:?} was refused");
    }

    let (status, page) = call(
        &app,
        "GET",
        &format!("/channels/{channel}/messages/search?q={}", encode("operators")),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["messages"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn search_requires_membership() {
    let (app, pool) = setup().await;
    let (token, _) = register(&app, "dvrkxn", "correct horse battery").await;

    let guild_id: i64 = sqlx::query_scalar("insert into guilds (name) values ('Elsewhere') returning id")
        .fetch_one(&pool)
        .await
        .unwrap();
    let channel: i64 = sqlx::query_scalar(
        "insert into channels (guild_id, name, kind) values (?, 'secret', 'text') returning id",
    )
    .bind(guild_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let (status, _) = call(
        &app,
        "GET",
        &format!("/channels/{channel}/messages/search?q=hello"),
        Some(&token),
        None,
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn an_empty_search_query_is_rejected() {
    let (app, _) = setup().await;
    let (token, _) = register(&app, "dvrkxn", "correct horse battery").await;
    let channel = first_text_channel(&app, &token).await;

    let (status, body) = call(
        &app,
        "GET",
        &format!("/channels/{channel}/messages/search?q=%20%20"),
        Some(&token),
        None,
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "search query is empty");
}
