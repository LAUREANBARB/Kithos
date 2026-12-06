use sqlx::sqlite::{SqlitePool, SqlitePoolOptions};

const SCHEMA: &str = "
create table if not exists users (
  id            integer primary key,
  username      text not null unique,
  display_name  text not null,
  password_hash text not null,
  bio           text not null default '',
  avatar_path   text,
  banner_path   text,
  created_at    integer not null
);

create table if not exists sessions (
  token_hash text primary key,
  user_id    integer not null references users(id) on delete cascade,
  created_at integer not null,
  expires_at integer not null
);

create table if not exists guilds (
  id   integer primary key,
  name text not null
);

create table if not exists channels (
  id       integer primary key,
  guild_id integer references guilds(id) on delete cascade,
  name     text not null,
  kind     text not null check (kind in ('text', 'voice', 'dm'))
);

create table if not exists dm_hidden (
  channel_id integer not null references channels(id) on delete cascade,
  user_id    integer not null references users(id) on delete cascade,
  primary key (channel_id, user_id)
);

create table if not exists dm_members (
  channel_id integer not null references channels(id) on delete cascade,
  user_id    integer not null references users(id) on delete cascade,
  primary key (channel_id, user_id)
);

create table if not exists members (
  guild_id integer not null references guilds(id) on delete cascade,
  user_id  integer not null references users(id) on delete cascade,
  role     text not null check (role in ('admin', 'member')),
  primary key (guild_id, user_id)
);

create table if not exists messages (
  id         integer primary key,
  channel_id integer not null references channels(id) on delete cascade,
  author_id  integer not null references users(id),
  body       text not null,
  created_at integer not null
);

create table if not exists uploads (
  id         integer primary key,
  user_id    integer not null references users(id) on delete cascade,
  token      text not null unique,
  filename   text not null,
  mime       text not null,
  bytes      integer not null,
  created_at integer not null
);

create table if not exists attachments (
  id         integer primary key,
  message_id integer not null references messages(id) on delete cascade,
  upload_id  integer not null unique references uploads(id) on delete cascade
);

create index if not exists sessions_user_id on sessions(user_id);
create index if not exists messages_channel_id on messages(channel_id, id);
create index if not exists channels_guild_id on channels(guild_id);
create index if not exists uploads_user_id on uploads(user_id);
create index if not exists attachments_message_id on attachments(message_id);
";

const FTS_SCHEMA: &str = "
create virtual table if not exists messages_fts using fts5(
  body, content='messages', content_rowid='id'
);

create trigger if not exists messages_fts_insert after insert on messages begin
  insert into messages_fts(rowid, body) values (new.id, new.body);
end;

create trigger if not exists messages_fts_delete after delete on messages begin
  insert into messages_fts(messages_fts, rowid, body) values ('delete', old.id, old.body);
end;

create trigger if not exists messages_fts_update after update on messages begin
  insert into messages_fts(messages_fts, rowid, body) values ('delete', old.id, old.body);
  insert into messages_fts(rowid, body) values (new.id, new.body);
end;
";

const SCHEMA_VERSION: i64 = 2;

const REBUILD_CHANNELS: &str = "
pragma foreign_keys = off;
create table channels_new (
  id       integer primary key,
  guild_id integer references guilds(id) on delete cascade,
  name     text not null,
  kind     text not null check (kind in ('text', 'voice', 'dm'))
);
insert into channels_new (id, guild_id, name, kind) select id, guild_id, name, kind from channels;
drop table channels;
alter table channels_new rename to channels;
create index if not exists channels_guild_id on channels(guild_id);
pragma foreign_keys = on;
";

async fn apply_schema(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    sqlx::raw_sql(SCHEMA).execute(pool).await?;
    sqlx::raw_sql(FTS_SCHEMA).execute(pool).await?;

    let not_null: Option<i64> =
        sqlx::query_scalar("select \"notnull\" from pragma_table_info('channels') where name = 'guild_id'")
            .fetch_optional(pool)
            .await?;
    if not_null == Some(1) {
        sqlx::raw_sql(REBUILD_CHANNELS).execute(pool).await?;
    }

    let version: i64 = sqlx::query_scalar("pragma user_version").fetch_one(pool).await?;
    if version < SCHEMA_VERSION {
        sqlx::raw_sql("insert into messages_fts(messages_fts) values('rebuild')")
            .execute(pool)
            .await?;
        sqlx::query(sqlx::AssertSqlSafe(format!("pragma user_version = {SCHEMA_VERSION}")))
            .execute(pool)
            .await?;
    }

    Ok(())
}

pub async fn init_db(url: &str) -> Result<SqlitePool, sqlx::Error> {
    let pool = SqlitePoolOptions::new().max_connections(4).connect(url).await?;
    sqlx::query("pragma journal_mode = wal").execute(&pool).await?;
    apply_schema(&pool).await?;
    Ok(pool)
}

pub async fn init_memory_db() -> Result<SqlitePool, sqlx::Error> {
    let pool = SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await?;
    apply_schema(&pool).await?;
    Ok(pool)
}
