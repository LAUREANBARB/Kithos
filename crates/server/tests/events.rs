mod common;

use std::time::Duration;

use axum::http::StatusCode;
use common::{call, first_text_channel, register, setup};
use futures_util::StreamExt;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

type Socket = tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
>;

async fn read_until(socket: &mut Socket, wanted: &str, within: Duration) -> Option<serde_json::Value> {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return None;
        }
        let frame = tokio::time::timeout(remaining, socket.next()).await.ok()??.ok()?;
        let value: serde_json::Value = serde_json::from_str(&frame.into_text().ok()?).ok()?;
        if value["type"] == wanted {
            return Some(value);
        }
    }
}

async fn serve(router: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    address.to_string()
}

#[tokio::test]
async fn a_posted_message_reaches_a_connected_listener() {
    let (router, _pool) = setup().await;
    let address = serve(router.clone()).await;

    let (token, _) = register(&router, "dvrkxn", "correct horse battery").await;
    let channel = first_text_channel(&router, &token).await;

    let mut request = format!("ws://{address}/events").into_client_request().expect("request");
    request
        .headers_mut()
        .insert("x-kithos-protocol", "1".parse().expect("header"));
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().expect("header"));

    let (mut socket, _) = tokio_tungstenite::connect_async(request).await.expect("websocket connect");

    let (status, _) = call(
        &router,
        "POST",
        &format!("/channels/{channel}/messages"),
        Some(&token),
        Some(serde_json::json!({ "body": "live message" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let event = read_until(&mut socket, "message_new", Duration::from_secs(5))
        .await
        .expect("event timed out");
    assert_eq!(event["data"]["body"], "live message");
    assert_eq!(event["data"]["channel_id"], channel);

    let _ = socket.close(None).await;
}

#[tokio::test]
async fn a_websocket_without_a_token_is_refused() {
    let (router, _pool) = setup().await;
    let address = serve(router.clone()).await;

    let mut request = format!("ws://{address}/events").into_client_request().expect("request");
    request
        .headers_mut()
        .insert("x-kithos-protocol", "1".parse().expect("header"));

    let result = tokio_tungstenite::connect_async(request).await;
    assert!(result.is_err(), "an unauthenticated socket must not be accepted");
}

#[tokio::test]
async fn events_do_not_leak_across_guilds() {
    let (router, pool) = setup().await;
    let address = serve(router.clone()).await;

    let (alice, _) = register(&router, "alice", "correct horse battery").await;
    let (bob, bob_id) = register(&router, "bob", "correct horse battery").await;
    let alice_channel = first_text_channel(&router, &alice).await;

    let guild_id: i64 = sqlx::query_scalar("insert into guilds (name) values ('Elsewhere') returning id")
        .fetch_one(&pool)
        .await
        .unwrap();
    let foreign_channel: i64 = sqlx::query_scalar(
        "insert into channels (guild_id, name, kind) values (?, 'secret', 'text') returning id",
    )
    .bind(guild_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query("insert into members (guild_id, user_id, role) values (?, ?, 'member')")
        .bind(guild_id)
        .bind(bob_id)
        .execute(&pool)
        .await
        .unwrap();

    let mut request = format!("ws://{address}/events").into_client_request().expect("request");
    request
        .headers_mut()
        .insert("x-kithos-protocol", "1".parse().expect("header"));
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {alice}").parse().expect("header"));
    let (mut socket, _) = tokio_tungstenite::connect_async(request).await.expect("websocket connect");

    let (status, _) = call(
        &router,
        "POST",
        &format!("/channels/{foreign_channel}/messages"),
        Some(&bob),
        Some(serde_json::json!({ "body": "not for alice" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let leaked = read_until(&mut socket, "message_new", Duration::from_millis(500)).await;
    assert!(leaked.is_none(), "alice received an event from a guild she is not in");

    let (status, _) = call(
        &router,
        "POST",
        &format!("/channels/{alice_channel}/messages"),
        Some(&alice),
        Some(serde_json::json!({ "body": "for alice" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let event = read_until(&mut socket, "message_new", Duration::from_secs(5))
        .await
        .expect("event timed out");
    assert_eq!(event["data"]["body"], "for alice");
}
