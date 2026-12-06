mod common;

use std::time::Duration;

use axum::http::StatusCode;
use common::{call, register, setup};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

#[tokio::test]
async fn members_are_listed_with_their_role() {
    let (app, _) = setup().await;
    let (alice, _) = register(&app, "alice", "correct horse battery").await;
    register(&app, "bob", "correct horse battery").await;

    let (status, members) = call(&app, "GET", "/guilds/1/members", Some(&alice), None).await;

    assert_eq!(status, StatusCode::OK);
    let listed = members.as_array().expect("members");
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0]["role"], "admin");
    assert_eq!(listed[0]["user"]["username"], "alice");
    assert_eq!(listed[1]["role"], "member");
    assert_eq!(listed[1]["user"]["online"], false);
}

#[tokio::test]
async fn a_connected_socket_marks_its_user_online() {
    let (app, _) = setup().await;
    let (alice, _) = register(&app, "alice", "correct horse battery").await;
    let (bob, _) = register(&app, "bob", "correct horse battery").await;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let server = app.clone();
    tokio::spawn(async move {
        let _ = axum::serve(listener, server).await;
    });

    let mut request = format!("ws://{address}/events").into_client_request().expect("request");
    request
        .headers_mut()
        .insert("x-kithos-protocol", "1".parse().expect("header"));
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {alice}").parse().expect("header"));
    let (_socket, _) = tokio_tungstenite::connect_async(request).await.expect("websocket connect");
    tokio::time::sleep(Duration::from_millis(300)).await;

    let (status, members) = call(&app, "GET", "/guilds/1/members", Some(&bob), None).await;
    assert_eq!(status, StatusCode::OK);
    let listed = members.as_array().expect("members");
    let alice_row = listed
        .iter()
        .find(|member| member["user"]["username"] == "alice")
        .expect("alice listed");
    assert_eq!(alice_row["user"]["online"], true);
}
