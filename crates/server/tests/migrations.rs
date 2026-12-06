use kithos_server::init_db;

#[tokio::test]
async fn messages_written_before_the_search_index_are_indexed_on_startup() {
    let dir = tempfile::tempdir().expect("temp dir");
    let url = format!("sqlite:{}/kithos.db?mode=rwc", dir.path().display());
    let pool = init_db(&url).await.expect("file database");

    sqlx::query("insert into users (username, display_name, password_hash, created_at) values ('old', 'Old', 'x', 0)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("insert into guilds (name) values ('Kithos')").execute(&pool).await.unwrap();
    sqlx::query("insert into channels (guild_id, name, kind) values (1, 'general', 'text')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("insert into messages (channel_id, author_id, body, created_at) values (1, 1, 'legacy hello', 0)")
        .execute(&pool)
        .await
        .unwrap();

    sqlx::raw_sql("drop table messages_fts; pragma user_version = 0")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;

    let pool = init_db(&url).await.expect("file database reopened");
    let hits: i64 = sqlx::query_scalar("select count(*) from messages_fts where messages_fts match 'legacy'")
        .fetch_one(&pool)
        .await
        .unwrap();

    assert_eq!(hits, 1);
}
