use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use kithos_proto::{
    normalize_username, validate_username, Attachment, AuthResponse, Channel, ChannelKind, ErrorBody,
    CreateDmRequest, DmChannel, Event, Guild, JoinRoom, LoginRequest, Member, Message, MessagePage,
    VoiceOccupancy,
    RegisterRequest, SendMessageRequest, UpdateProfileRequest, UploadResponse, User, UserSummary,
    ATTACHMENTS_PER_MESSAGE, BIO_MAX, DISPLAY_NAME_MAX,
    MESSAGE_MAX, PAGE_DEFAULT, PAGE_MAX, PASSWORD_MIN, PROTOCOL_HEADER, PROTOCOL_VERSION,
    UPLOAD_MAX_BYTES,
};
use serde::Deserialize;
use livekit_token::{AccessToken, VideoGrants};
use sqlx::sqlite::SqlitePool;
use std::time::Duration;
use sqlx::{QueryBuilder, Row};
use tokio::sync::broadcast;

use crate::auth::{
    hash_password, hash_token, new_session_token, random_token, verify_password,
    SESSION_TTL_SECONDS,
};

const EVENT_BUFFER: usize = 256;
const MULTIPART_OVERHEAD: usize = 64 * 1024;
const MAX_ATTACHMENT_NAME: usize = 120;
const ALLOWED_MIME_TYPES: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "application/pdf",
    "application/zip",
    "text/plain",
    "video/mp4",
];

#[derive(Clone)]
pub struct LiveKitConfig {
    pub url: String,
    pub key: String,
    pub secret: String,
}

#[derive(Default)]
struct Attempts {
    count: u32,
    window_start: i64,
}

#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub events: broadcast::Sender<Event>,
    pub uploads: PathBuf,
    pub livekit: Option<LiveKitConfig>,
    invite: Option<String>,
    attempts: std::sync::Arc<std::sync::Mutex<HashMap<String, Attempts>>>,
    online: std::sync::Arc<std::sync::Mutex<HashSet<i64>>>,
    voice: std::sync::Arc<std::sync::Mutex<HashMap<i64, HashSet<i64>>>>,
}

impl AppState {
    pub fn new(pool: SqlitePool) -> Self {
        let uploads = std::env::var("KITHOS_UPLOADS")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("uploads"));
        Self::with_uploads(pool, uploads)
    }

    pub fn with_uploads(pool: SqlitePool, uploads: PathBuf) -> Self {
        Self::with_livekit(pool, uploads, livekit_from_env())
    }

    pub fn with_livekit(pool: SqlitePool, uploads: PathBuf, livekit: Option<LiveKitConfig>) -> Self {
        let (events, _) = broadcast::channel(EVENT_BUFFER);
        Self {
            pool,
            events,
            uploads,
            livekit,
            invite: std::env::var("KITHOS_INVITE").ok().filter(|v| !v.trim().is_empty()),
            attempts: std::sync::Arc::new(std::sync::Mutex::new(HashMap::new())),
            online: std::sync::Arc::new(std::sync::Mutex::new(HashSet::new())),
            voice: std::sync::Arc::new(std::sync::Mutex::new(HashMap::new())),
        }
    }

    fn set_voice(&self, channel_id: i64, user_id: i64, joined: bool) {
        let changed = {
            let mut map = self.voice.lock().unwrap_or_else(|e| e.into_inner());
            let members = map.entry(channel_id).or_default();
            if joined {
                members.insert(user_id)
            } else {
                members.remove(&user_id)
            }
        };

        if changed {
            let _ = self.events.send(Event::VoiceChanged { channel_id, user_id, joined });
        }
    }

    fn clear_voice(&self, user_id: i64) {
        let mut emptied = Vec::new();
        {
            let mut map = self.voice.lock().unwrap_or_else(|e| e.into_inner());
            for (channel_id, members) in map.iter_mut() {
                if members.remove(&user_id) {
                    emptied.push(*channel_id);
                }
            }
        }

        for channel_id in emptied {
            let _ = self.events.send(Event::VoiceChanged { channel_id, user_id, joined: false });
        }
    }

    fn online_ids(&self) -> HashSet<i64> {
        self.online.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set_online(&self, user_id: i64, online: bool) {
        let changed = {
            let mut ids = self.online.lock().unwrap_or_else(|e| e.into_inner());
            if online {
                ids.insert(user_id)
            } else {
                ids.remove(&user_id)
            }
        };

        if changed {
            let _ = self.events.send(Event::PresenceChanged { user_id, online });
        }
    }

    pub fn with_invite(mut self, invite: Option<String>) -> Self {
        self.invite = invite;
        self
    }

    fn throttle(&self, key: &str, max: u32, window_secs: i64) -> Result<(), ApiError> {
        let now = now_secs();
        let mut attempts = self.attempts.lock().unwrap_or_else(|e| e.into_inner());
        let entry = attempts.entry(key.to_string()).or_default();
        if now - entry.window_start >= window_secs {
            entry.count = 0;
            entry.window_start = now;
        }
        entry.count += 1;
        if entry.count > max {
            return Err(ApiError::new(StatusCode::TOO_MANY_REQUESTS, "too many attempts"));
        }
        Ok(())
    }

    fn clear_throttle(&self, key: &str) {
        self.attempts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
    }
}

pub fn app(state: AppState) -> Router {
    let api = Router::new()
        .route("/auth/register", post(register))
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/me", get(me).patch(update_me))
        .route("/guilds", get(guilds))
        .route("/users", get(users))
        .route("/dms", get(dms).post(create_dm))
        .route("/guilds/{id}/members", get(guild_members))
        .route("/voice", get(voice_occupancy))
        .route("/channels/{id}/voice/leave", post(leave_voice_channel))
        .route("/channels/{id}/dm/hide", post(hide_dm))
        .route("/channels/{id}/messages", get(list_messages).post(post_message))
        .route("/channels/{id}/messages/search", get(search_messages))
        .route("/channels/{id}/join", post(join_channel))
        .route(
            "/upload",
            post(upload).layer(DefaultBodyLimit::max(UPLOAD_MAX_BYTES + MULTIPART_OVERHEAD)),
        )
        .route("/events", get(events))
        .route_layer(middleware::from_fn(require_protocol));

    Router::new()
        .route("/health", get(health))
        .route("/files/{token}", get(serve_file))
        .merge(api)
        .with_state(state)
}

pub struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(ErrorBody { error: self.message })).into_response()
    }
}

async fn require_protocol(request: axum::extract::Request, next: Next) -> Response {
    let supplied = request
        .headers()
        .get(PROTOCOL_HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u32>().ok());

    if supplied == Some(PROTOCOL_VERSION) {
        return next.run(request).await;
    }

    (
        StatusCode::UPGRADE_REQUIRED,
        Json(ErrorBody {
            error: format!("this server speaks protocol {PROTOCOL_VERSION}; send {PROTOCOL_HEADER}"),
        }),
    )
        .into_response()
}

async fn health() -> &'static str {
    "ok"
}

async fn register(
    State(state): State<AppState>,
    Json(body): Json<RegisterRequest>,
) -> Result<Json<AuthResponse>, ApiError> {
    state.throttle("register", 10, 3600)?;

    if !registration_allowed(&state, body.invite.as_deref()).await? {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "registration is closed"));
    }

    let username = normalize_username(&body.username);
    validate_username(&username).map_err(|e| {
        ApiError::new(StatusCode::BAD_REQUEST, format!("invalid username: {e:?}"))
    })?;

    let display_name = body.display_name.trim().to_string();
    if display_name.is_empty() || display_name.chars().count() > DISPLAY_NAME_MAX {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "invalid display name"));
    }
    if body.password.chars().count() < PASSWORD_MIN {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "password too short"));
    }

    let password_hash = hash_password(&body.password)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "hashing failed"))?;
    let now = now_secs();

    let inserted = sqlx::query_scalar::<_, i64>(
        "insert into users (username, display_name, password_hash, created_at)
         values (?, ?, ?, ?) returning id",
    )
    .bind(&username)
    .bind(&display_name)
    .bind(&password_hash)
    .bind(now)
    .fetch_one(&state.pool)
    .await;

    let id = match inserted {
        Ok(id) => id,
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
            return Err(ApiError::new(StatusCode::CONFLICT, "username taken"));
        }
        Err(_) => {
            return Err(ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "could not create user"));
        }
    };

    join_default_guild(&state.pool, id).await?;
    let token = create_session(&state.pool, id).await?;

    Ok(Json(AuthResponse {
        token,
        user: User {
            id,
            username,
            display_name,
            bio: String::new(),
            avatar_url: None,
            banner_url: None,
        },
    }))
}

async fn login(
    State(state): State<AppState>,
    Json(body): Json<LoginRequest>,
) -> Result<Json<AuthResponse>, ApiError> {
    let username = normalize_username(&body.username);
    let key = format!("login:{username}");
    state.throttle(&key, 10, 300)?;

    let row = sqlx::query(
        "select id, username, display_name, bio, avatar_path, banner_path, password_hash
         from users where username = ?",
    )
    .bind(&username)
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "lookup failed"))?;

    let Some(row) = row else {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "invalid credentials"));
    };

    let stored: String = row.try_get("password_hash").unwrap_or_default();
    if !verify_password(&body.password, &stored) {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "invalid credentials"));
    }
    state.clear_throttle(&key);

    let id: i64 = row.try_get("id").unwrap_or_default();
    let token = create_session(&state.pool, id).await?;

    Ok(Json(AuthResponse {
        token,
        user: User {
            id,
            username: row.try_get("username").unwrap_or_default(),
            display_name: row.try_get("display_name").unwrap_or_default(),
            bio: row.try_get("bio").unwrap_or_default(),
            avatar_url: file_url(row.try_get("avatar_path").ok().flatten()),
            banner_url: file_url(row.try_get("banner_path").ok().flatten()),
        },
    }))
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Result<StatusCode, ApiError> {
    let token = bearer_token(&headers)
        .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "missing token"))?;

    let deleted = sqlx::query("delete from sessions where token_hash = ? and expires_at > ?")
        .bind(hash_token(token))
        .bind(now_secs())
        .execute(&state.pool)
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "could not end session"))?
        .rows_affected();

    if deleted == 0 {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "invalid or expired token"));
    }

    Ok(StatusCode::NO_CONTENT)
}

async fn me(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<User>, ApiError> {
    Ok(Json(current_user(&state, &headers).await?))
}

async fn registration_allowed(state: &AppState, supplied: Option<&str>) -> Result<bool, ApiError> {
    if let Some(expected) = &state.invite {
        return Ok(supplied.is_some_and(|value| value.trim() == expected));
    }

    let users: i64 = sqlx::query_scalar("select count(*) from users")
        .fetch_one(&state.pool)
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "lookup failed"))?;

    Ok(users == 0)
}

async fn update_me(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<UpdateProfileRequest>,
) -> Result<Json<User>, ApiError> {
    let user = current_user(&state, &headers).await?;

    let display_name = body.display_name.map(|name| name.trim().to_string());
    if let Some(name) = &display_name
        && (name.is_empty() || name.chars().count() > DISPLAY_NAME_MAX)
    {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "invalid display name"));
    }

    let bio = body.bio.map(|text| text.trim().to_string());
    if let Some(text) = &bio
        && text.chars().count() > BIO_MAX
    {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "bio too long"));
    }

    sqlx::query("update users set display_name = coalesce(?, display_name), bio = coalesce(?, bio) where id = ?")
        .bind(&display_name)
        .bind(&bio)
        .bind(user.id)
        .execute(&state.pool)
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "could not update profile"))?;

    if let Some(avatar) = body.avatar {
        let path = owned_image(&state.pool, user.id, &avatar).await?;
        sqlx::query("update users set avatar_path = ? where id = ?")
            .bind(path)
            .bind(user.id)
            .execute(&state.pool)
            .await
            .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "could not update avatar"))?;
    }

    if let Some(banner) = body.banner {
        let path = owned_image(&state.pool, user.id, &banner).await?;
        sqlx::query("update users set banner_path = ? where id = ?")
            .bind(path)
            .bind(user.id)
            .execute(&state.pool)
            .await
            .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "could not update banner"))?;
    }

    Ok(Json(current_user(&state, &headers).await?))
}

async fn owned_image(pool: &SqlitePool, user_id: i64, reference: &str) -> Result<Option<String>, ApiError> {
    let trimmed = reference.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    let token = trimmed.rsplit('/').next().unwrap_or(trimmed);
    let owned = sqlx::query_scalar::<_, i64>("select 1 from uploads where token = ? and user_id = ?")
        .bind(token)
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "lookup failed"))?;

    match owned {
        Some(_) => Ok(Some(token.to_string())),
        None => Err(ApiError::new(StatusCode::BAD_REQUEST, "image must be one of your uploads")),
    }
}

async fn hide_dm(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(channel_id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    let user = current_user(&state, &headers).await?;
    require_membership(&state.pool, user.id, channel_id).await?;

    let kind = sqlx::query_scalar::<_, String>("select kind from channels where id = ?")
        .bind(channel_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "lookup failed"))?;

    if kind.as_deref() != Some("dm") {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "not a conversation"));
    }

    sqlx::query("insert or ignore into dm_hidden (channel_id, user_id) values (?, ?)")
        .bind(channel_id)
        .bind(user.id)
        .execute(&state.pool)
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "could not hide the conversation"))?;

    Ok(StatusCode::NO_CONTENT)
}

async fn guilds(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<Guild>>, ApiError> {
    let user = current_user(&state, &headers).await?;

    let rows = sqlx::query(
        "select g.id, g.name from guilds g join members m on m.guild_id = g.id
         where m.user_id = ? order by g.id",
    )
    .bind(user.id)
    .fetch_all(&state.pool)
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "lookup failed"))?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let guild_id: i64 = row.try_get("id").unwrap_or_default();
        let channels = channel_rows(&state.pool, guild_id).await?;
        out.push(Guild {
            id: guild_id,
            name: row.try_get("name").unwrap_or_default(),
            channels,
        });
    }

    Ok(Json(out))
}

#[derive(Debug, Deserialize)]
struct PageQuery {
    before: Option<i64>,
    limit: Option<i64>,
}

async fn list_messages(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(channel_id): Path<i64>,
    Query(query): Query<PageQuery>,
) -> Result<Json<MessagePage>, ApiError> {
    let user = current_user(&state, &headers).await?;
    require_membership(&state.pool, user.id, channel_id).await?;

    let limit = query.limit.unwrap_or(PAGE_DEFAULT).clamp(1, PAGE_MAX);

    let rows = match query.before {
        Some(before) => {
            sqlx::query(
                "select id, channel_id, author_id, body, created_at from messages
                 where channel_id = ? and id < ? order by id desc limit ?",
            )
            .bind(channel_id)
            .bind(before)
            .bind(limit + 1)
            .fetch_all(&state.pool)
            .await
        }
        None => {
            sqlx::query(
                "select id, channel_id, author_id, body, created_at from messages
                 where channel_id = ? order by id desc limit ?",
            )
            .bind(channel_id)
            .bind(limit + 1)
            .fetch_all(&state.pool)
            .await
        }
    }
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "lookup failed"))?;

    let has_more = rows.len() as i64 > limit;
    let mut messages: Vec<Message> = rows.into_iter().take(limit as usize).map(row_to_message).collect();
    messages.reverse();
    load_attachments(&state.pool, &mut messages).await?;

    Ok(Json(MessagePage { messages, has_more }))
}

async fn search_messages(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(channel_id): Path<i64>,
    Query(query): Query<SearchQuery>,
) -> Result<Json<MessagePage>, ApiError> {
    let user = current_user(&state, &headers).await?;
    require_membership(&state.pool, user.id, channel_id).await?;

    let expression = fts_expression(&query.q);
    if expression.is_empty() {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "search query is empty"));
    }

    let limit = query.limit.unwrap_or(PAGE_DEFAULT).clamp(1, PAGE_MAX);
    let rows = sqlx::query(
        "select m.id, m.channel_id, m.author_id, m.body, m.created_at
         from messages_fts join messages m on m.id = messages_fts.rowid
         where messages_fts match ? and m.channel_id = ? order by m.id desc limit ?",
    )
    .bind(&expression)
    .bind(channel_id)
    .bind(limit)
    .fetch_all(&state.pool)
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "search failed"))?;

    let mut messages: Vec<Message> = rows.into_iter().map(row_to_message).collect();
    load_attachments(&state.pool, &mut messages).await?;

    Ok(Json(MessagePage { messages, has_more: false }))
}

#[derive(Debug, Deserialize)]
struct SearchQuery {
    q: String,
    limit: Option<i64>,
}

fn fts_expression(input: &str) -> String {
    input
        .split_whitespace()
        .map(|term| format!("\"{}\"", term.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" ")
}

async fn post_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(channel_id): Path<i64>,
    Json(body): Json<SendMessageRequest>,
) -> Result<Json<Message>, ApiError> {
    let user = current_user(&state, &headers).await?;
    require_membership(&state.pool, user.id, channel_id).await?;

    let text = body.body.trim().to_string();
    let mut attachment_ids = body.attachment_ids;
    let mut seen = HashSet::new();
    attachment_ids.retain(|id| seen.insert(*id));

    if attachment_ids.len() > ATTACHMENTS_PER_MESSAGE {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "too many attachments"));
    }
    if text.is_empty() && attachment_ids.is_empty() {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "message is empty"));
    }
    if text.chars().count() > MESSAGE_MAX {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "message too long"));
    }

    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "could not store message"))?;

    let attachments = claim_uploads(&mut tx, user.id, &attachment_ids).await?;

    let created_at = now_secs();
    let id = sqlx::query_scalar::<_, i64>(
        "insert into messages (channel_id, author_id, body, created_at)
         values (?, ?, ?, ?) returning id",
    )
    .bind(channel_id)
    .bind(user.id)
    .bind(&text)
    .bind(created_at)
    .fetch_one(&mut *tx)
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "could not store message"))?;

    for attachment in &attachments {
        sqlx::query("insert into attachments (message_id, upload_id) values (?, ?)")
            .bind(id)
            .bind(attachment.id)
            .execute(&mut *tx)
            .await
            .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "could not store attachment"))?;
    }

    tx.commit()
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "could not store message"))?;

    let message = Message { id, channel_id, author_id: user.id, body: text, created_at, attachments };
    let _ = state.events.send(Event::MessageNew(message.clone()));

    Ok(Json(message))
}

async fn claim_uploads(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    user_id: i64,
    ids: &[i64],
) -> Result<Vec<Attachment>, ApiError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }

    let mut builder = QueryBuilder::new("select id, token, filename, mime, bytes from uploads where user_id = ");
    builder.push_bind(user_id);
    builder.push(" and id in (");
    let mut separated = builder.separated(", ");
    for id in ids {
        separated.push_bind(id);
    }
    separated.push_unseparated(")");

    let rows = builder
        .build()
        .fetch_all(&mut **tx)
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "upload lookup failed"))?;

    if rows.len() != ids.len() {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "unknown attachment"));
    }

    let mut by_id = HashMap::with_capacity(rows.len());
    for row in rows {
        let token: String = row.try_get("token").unwrap_or_default();
        by_id.insert(
            row.try_get::<i64, _>("id").unwrap_or_default(),
            Attachment {
                id: row.try_get("id").unwrap_or_default(),
                filename: row.try_get("filename").unwrap_or_default(),
                mime: row.try_get("mime").unwrap_or_default(),
                bytes: row.try_get("bytes").unwrap_or_default(),
                url: format!("/files/{token}"),
            },
        );
    }

    let mut builder = QueryBuilder::new("select upload_id from attachments where upload_id in (");
    let mut separated = builder.separated(", ");
    for id in ids {
        separated.push_bind(id);
    }
    separated.push_unseparated(")");

    let claimed = builder
        .build()
        .fetch_all(&mut **tx)
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "attachment lookup failed"))?;

    if !claimed.is_empty() {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "attachment already used"));
    }

    Ok(ids.iter().map(|id| by_id.remove(id).expect("validated above")).collect())
}

async fn upload(
    State(state): State<AppState>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Json<UploadResponse>, ApiError> {
    let user = current_user(&state, &headers).await?;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(upload_error)?
    {
        if field.name() != Some("file") {
            continue;
        }

        let filename = field.file_name().unwrap_or("file").to_string();
        let mime = normalize_mime(field.content_type().unwrap_or(""));
        if !ALLOWED_MIME_TYPES.contains(&mime.as_str()) {
            return Err(ApiError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, "file type not allowed"));
        }

        let bytes = field
            .bytes()
            .await
            .map_err(upload_error)?;
        if bytes.is_empty() {
            return Err(ApiError::new(StatusCode::BAD_REQUEST, "empty file"));
        }
        if bytes.len() > UPLOAD_MAX_BYTES {
            return Err(ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "file too large"));
        }

        let token = random_token();
        let path = state.uploads.join(&token);
        tokio::fs::write(&path, &bytes)
            .await
            .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "could not store file"))?;

        let inserted = sqlx::query_scalar::<_, i64>(
            "insert into uploads (user_id, token, filename, mime, bytes, created_at)
             values (?, ?, ?, ?, ?, ?) returning id",
        )
        .bind(user.id)
        .bind(&token)
        .bind(safe_filename(&filename))
        .bind(&mime)
        .bind(bytes.len() as i64)
        .bind(now_secs())
        .fetch_one(&state.pool)
        .await;

        let id = match inserted {
            Ok(id) => id,
            Err(_) => {
                let _ = tokio::fs::remove_file(&path).await;
                return Err(ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "could not store file"));
            }
        };

        return Ok(Json(UploadResponse { id, url: format!("/files/{token}") }));
    }

    Err(ApiError::new(StatusCode::BAD_REQUEST, "upload has no file"))
}

async fn serve_file(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Response, ApiError> {
    if !is_file_token(&token) {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "not found"));
    }

    let row = sqlx::query("select filename, mime from uploads where token = ?")
        .bind(&token)
        .fetch_optional(&state.pool)
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "lookup failed"))?;

    let Some(row) = row else {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "not found"));
    };

    let filename: String = row.try_get("filename").unwrap_or_default();
    let mime: String = row.try_get("mime").unwrap_or_default();
    let bytes = tokio::fs::read(state.uploads.join(&token))
        .await
        .map_err(|_| ApiError::new(StatusCode::NOT_FOUND, "not found"))?;

    let disposition = if mime.starts_with("image/") { "inline" } else { "attachment" };
    Ok((
        [
            (header::CONTENT_TYPE, mime),
            (
                header::CONTENT_DISPOSITION,
                format!("{disposition}; filename=\"{}\"", safe_filename(&filename)),
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::CACHE_CONTROL, "private, max-age=31536000, immutable".to_string()),
        ],
        bytes,
    )
        .into_response())
}

fn upload_error(error: axum::extract::multipart::MultipartError) -> ApiError {
    if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
        ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "file too large")
    } else {
        ApiError::new(StatusCode::BAD_REQUEST, "unreadable upload")
    }
}

fn normalize_mime(value: &str) -> String {
    value.split(';').next().unwrap_or("").trim().to_ascii_lowercase()
}

fn safe_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '-' | '_' | '(' | ')') {
                c
            } else {
                '_'
            }
        })
        .take(MAX_ATTACHMENT_NAME)
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    if trimmed.is_empty() { "file".to_string() } else { trimmed.to_string() }
}

fn is_file_token(token: &str) -> bool {
    token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

async fn users(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Vec<UserSummary>>, ApiError> {
    let user = current_user(&state, &headers).await?;

    let online = state.online_ids();
    let rows = sqlx::query(
        "select id, username, display_name, avatar_path from users where id != ?
         order by display_name collate nocase",
    )
    .bind(user.id)
    .fetch_all(&state.pool)
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "lookup failed"))?;

    Ok(Json(rows.into_iter().map(|row| row_to_summary(row, &online)).collect()))
}

async fn dms(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Vec<DmChannel>>, ApiError> {
    let user = current_user(&state, &headers).await?;

    let rows = sqlx::query(
        "select c.id, u.id as user_id, u.username, u.display_name, u.avatar_path
         from channels c
         join dm_members mine on mine.channel_id = c.id and mine.user_id = ?
         join dm_members other on other.channel_id = c.id and other.user_id != ?
         join users u on u.id = other.user_id
         where c.kind = 'dm'
           and not exists (select 1 from dm_hidden h where h.channel_id = c.id and h.user_id = ?)
         order by c.id desc",
    )
    .bind(user.id)
    .bind(user.id)
    .bind(user.id)
    .fetch_all(&state.pool)
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "lookup failed"))?;

    let online = state.online_ids();

    Ok(Json(
        rows.into_iter()
            .map(|row| {
                let id: i64 = row.try_get("user_id").unwrap_or_default();
                DmChannel {
                    id: row.try_get("id").unwrap_or_default(),
                    user: UserSummary {
                        id,
                        username: row.try_get("username").unwrap_or_default(),
                        display_name: row.try_get("display_name").unwrap_or_default(),
                        online: online.contains(&id),
                        avatar_url: file_url(row.try_get("avatar_path").ok().flatten()),
                    },
                }
            })
            .collect(),
    ))
}

async fn create_dm(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateDmRequest>,
) -> Result<Json<DmChannel>, ApiError> {
    let user = current_user(&state, &headers).await?;
    if body.user_id == user.id {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "cannot message yourself"));
    }

    let other = sqlx::query("select id, username, display_name, avatar_path from users where id = ?")
        .bind(body.user_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "lookup failed"))?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such user"))?;

    let existing = sqlx::query_scalar::<_, i64>(
        "select c.id from channels c
         where c.kind = 'dm'
           and exists (select 1 from dm_members d where d.channel_id = c.id and d.user_id = ?)
           and exists (select 1 from dm_members d where d.channel_id = c.id and d.user_id = ?)
         limit 1",
    )
    .bind(user.id)
    .bind(body.user_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "lookup failed"))?;

    let channel_id = match existing {
        Some(id) => id,
        None => {
            let id = sqlx::query_scalar::<_, i64>(
                "insert into channels (guild_id, name, kind) values (null, '', 'dm') returning id",
            )
            .fetch_one(&state.pool)
            .await
            .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "could not create the conversation"))?;

            sqlx::query("insert into dm_members (channel_id, user_id) values (?, ?), (?, ?)")
                .bind(id)
                .bind(user.id)
                .bind(id)
                .bind(body.user_id)
                .execute(&state.pool)
                .await
                .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "could not create the conversation"))?;

            id
        }
    };

    let online = state.online_ids();
    sqlx::query("delete from dm_hidden where channel_id = ? and user_id in (?, ?)")
        .bind(channel_id)
        .bind(user.id)
        .bind(body.user_id)
        .execute(&state.pool)
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "could not reopen the conversation"))?;

    Ok(Json(DmChannel { id: channel_id, user: row_to_summary(other, &online) }))
}

fn row_to_summary(row: sqlx::sqlite::SqliteRow, online: &HashSet<i64>) -> UserSummary {
    let id: i64 = row.try_get("id").unwrap_or_default();
    UserSummary {
        id,
        username: row.try_get("username").unwrap_or_default(),
        display_name: row.try_get("display_name").unwrap_or_default(),
        online: online.contains(&id),
        avatar_url: file_url(row.try_get("avatar_path").ok().flatten()),
    }
}

fn file_url(token: Option<String>) -> Option<String> {
    token
        .filter(|value| !value.is_empty())
        .map(|value| format!("/files/{value}"))
}

async fn guild_members(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(guild_id): Path<i64>,
) -> Result<Json<Vec<Member>>, ApiError> {
    let user = current_user(&state, &headers).await?;

    let member = sqlx::query_scalar::<_, i64>(
        "select 1 from members where guild_id = ? and user_id = ?",
    )
    .bind(guild_id)
    .bind(user.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "lookup failed"))?;

    if member.is_none() {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "not a member of this server"));
    }

    let online = state.online_ids();
    let rows = sqlx::query(
        "select u.id, u.username, u.display_name, u.avatar_path, m.role
         from members m join users u on u.id = m.user_id
         where m.guild_id = ?
         order by case m.role when 'admin' then 0 else 1 end, u.display_name collate nocase",
    )
    .bind(guild_id)
    .fetch_all(&state.pool)
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "lookup failed"))?;

    Ok(Json(
        rows.into_iter()
            .map(|row| {
                let role = row.try_get("role").unwrap_or_default();
                Member { user: row_to_summary(row, &online), role }
            })
            .collect(),
    ))
}

async fn join_channel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(channel_id): Path<i64>,
) -> Result<Json<JoinRoom>, ApiError> {
    let user = current_user(&state, &headers).await?;
    require_membership(&state.pool, user.id, channel_id).await?;

    if channel_kind(&state.pool, channel_id).await? != ChannelKind::Voice {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "not a voice channel"));
    }

    let config = state
        .livekit
        .as_ref()
        .ok_or_else(|| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "voice is not configured"))?;

    let room = format!("channel-{channel_id}");
    let token = AccessToken::with_api_key(&config.key, &config.secret)
        .with_identity(&user.id.to_string())
        .with_name(&user.display_name)
        .with_ttl(Duration::from_secs(3600))
        .with_grants(VideoGrants {
            room_join: true,
            room: room.clone(),
            can_publish: Some(true),
            can_subscribe: Some(true),
            ..Default::default()
        })
        .to_jwt()
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "could not sign the join token"))?;

    state.set_voice(channel_id, user.id, true);

    Ok(Json(JoinRoom { url: config.url.clone(), room, token }))
}

async fn leave_voice_channel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(channel_id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    let user = current_user(&state, &headers).await?;
    require_membership(&state.pool, user.id, channel_id).await?;
    state.set_voice(channel_id, user.id, false);
    Ok(StatusCode::NO_CONTENT)
}

async fn voice_occupancy(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<VoiceOccupancy>>, ApiError> {
    let user = current_user(&state, &headers).await?;

    let channels = sqlx::query_scalar::<_, i64>(
        "select c.id from channels c
         where c.kind = 'voice'
           and exists (select 1 from members m where m.guild_id = c.guild_id and m.user_id = ?)",
    )
    .bind(user.id)
    .fetch_all(&state.pool)
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "lookup failed"))?;

    let occupancy = state.voice.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let online = state.online_ids();
    let mut out = Vec::new();

    for channel_id in channels {
        let Some(members) = occupancy.get(&channel_id) else {
            continue;
        };
        if members.is_empty() {
            continue;
        }

        let mut users = Vec::new();
        for user_id in members {
            let row = sqlx::query("select id, username, display_name, avatar_path from users where id = ?")
                .bind(user_id)
                .fetch_optional(&state.pool)
                .await
                .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "lookup failed"))?;
            if let Some(row) = row {
                users.push(row_to_summary(row, &online));
            }
        }

        users.sort_by(|a, b| a.display_name.cmp(&b.display_name));
        out.push(VoiceOccupancy { channel_id, users });
    }

    Ok(Json(out))
}

async fn channel_kind(pool: &SqlitePool, channel_id: i64) -> Result<ChannelKind, ApiError> {
    let kind = sqlx::query_scalar::<_, String>("select kind from channels where id = ?")
        .bind(channel_id)
        .fetch_optional(pool)
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "lookup failed"))?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such channel"))?;

    Ok(if kind == "voice" { ChannelKind::Voice } else { ChannelKind::Text })
}

fn livekit_from_env() -> Option<LiveKitConfig> {
    Some(LiveKitConfig {
        url: std::env::var("KITHOS_LIVEKIT_URL").ok()?,
        key: std::env::var("KITHOS_LIVEKIT_API_KEY").ok()?,
        secret: std::env::var("KITHOS_LIVEKIT_API_SECRET").ok()?,
    })
}

async fn events(
    State(state): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let user = current_user(&state, &headers).await?;
    let visible = visible_channels(&state.pool, user.id).await?;
    let receiver = state.events.subscribe();
    let socket_state = state.clone();
    let user_id = user.id;

    Ok(ws.on_upgrade(move |socket| async move {
        socket_state.set_online(user_id, true);
        crate::ws::run(socket, receiver, visible).await;
        socket_state.set_online(user_id, false);
        socket_state.clear_voice(user_id);
    }))
}

async fn visible_channels(pool: &SqlitePool, user_id: i64) -> Result<HashSet<i64>, ApiError> {
    let rows = sqlx::query_scalar::<_, i64>(
        "select c.id from channels c
         where exists (select 1 from members m where m.guild_id = c.guild_id and m.user_id = ?)
            or exists (select 1 from dm_members d where d.channel_id = c.id and d.user_id = ?)",
    )
    .bind(user_id)
    .bind(user_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "lookup failed"))?;

    Ok(rows.into_iter().collect())
}

async fn load_attachments(pool: &SqlitePool, messages: &mut [Message]) -> Result<(), ApiError> {
    if messages.is_empty() {
        return Ok(());
    }

    let mut builder = QueryBuilder::new(
        "select a.message_id, u.id, u.token, u.filename, u.mime, u.bytes
         from attachments a join uploads u on u.id = a.upload_id where a.message_id in (",
    );
    let mut separated = builder.separated(", ");
    for message in messages.iter() {
        separated.push_bind(message.id);
    }
    separated.push_unseparated(") order by a.id");

    let rows = builder
        .build()
        .fetch_all(pool)
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "attachment lookup failed"))?;

    let mut by_message: HashMap<i64, Vec<Attachment>> = HashMap::new();
    for row in rows {
        let token: String = row.try_get("token").unwrap_or_default();
        by_message
            .entry(row.try_get("message_id").unwrap_or_default())
            .or_default()
            .push(Attachment {
                id: row.try_get("id").unwrap_or_default(),
                filename: row.try_get("filename").unwrap_or_default(),
                mime: row.try_get("mime").unwrap_or_default(),
                bytes: row.try_get("bytes").unwrap_or_default(),
                url: format!("/files/{token}"),
            });
    }

    for message in messages.iter_mut() {
        message.attachments = by_message.remove(&message.id).unwrap_or_default();
    }

    Ok(())
}

async fn current_user(state: &AppState, headers: &HeaderMap) -> Result<User, ApiError> {
    let token = bearer_token(headers)
        .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "missing token"))?;
    let token_hash = hash_token(token);

    let row = sqlx::query(
        "select u.id, u.username, u.display_name, u.bio, u.avatar_path, u.banner_path
         from sessions s join users u on u.id = s.user_id
         where s.token_hash = ? and s.expires_at > ?",
    )
    .bind(&token_hash)
    .bind(now_secs())
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "lookup failed"))?;

    let Some(row) = row else {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "invalid or expired token"));
    };

    Ok(User {
        id: row.try_get("id").unwrap_or_default(),
        username: row.try_get("username").unwrap_or_default(),
        display_name: row.try_get("display_name").unwrap_or_default(),
        bio: row.try_get("bio").unwrap_or_default(),
        avatar_url: file_url(row.try_get("avatar_path").ok().flatten()),
        banner_url: file_url(row.try_get("banner_path").ok().flatten()),
    })
}

async fn require_membership(pool: &SqlitePool, user_id: i64, channel_id: i64) -> Result<(), ApiError> {
    let row = sqlx::query_scalar::<_, i64>(
        "select 1 from channels c
         where c.id = ?
           and (
             exists (select 1 from members m where m.guild_id = c.guild_id and m.user_id = ?)
             or exists (select 1 from dm_members d where d.channel_id = c.id and d.user_id = ?)
           )",
    )
    .bind(channel_id)
    .bind(user_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "lookup failed"))?;

    match row {
        Some(_) => Ok(()),
        None => Err(ApiError::new(StatusCode::FORBIDDEN, "not a member of this channel")),
    }
}

async fn channel_rows(pool: &SqlitePool, guild_id: i64) -> Result<Vec<Channel>, ApiError> {
    let rows = sqlx::query("select id, guild_id, name, kind from channels where guild_id = ? order by id")
        .bind(guild_id)
        .fetch_all(pool)
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "lookup failed"))?;

    Ok(rows
        .into_iter()
        .map(|row| {
            let kind: String = row.try_get("kind").unwrap_or_default();
            Channel {
                id: row.try_get("id").unwrap_or_default(),
                guild_id: row.try_get("guild_id").unwrap_or_default(),
                name: row.try_get("name").unwrap_or_default(),
                kind: if kind == "voice" { ChannelKind::Voice } else { ChannelKind::Text },
            }
        })
        .collect())
}

async fn join_default_guild(pool: &SqlitePool, user_id: i64) -> Result<(), ApiError> {
    let existing = sqlx::query_scalar::<_, i64>("select id from guilds order by id limit 1")
        .fetch_optional(pool)
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "guild lookup failed"))?;

    let (guild_id, role) = match existing {
        Some(id) => {
            let members: i64 = sqlx::query_scalar("select count(*) from members where guild_id = ?")
                .bind(id)
                .fetch_one(pool)
                .await
                .unwrap_or_default();
            (id, if members == 0 { "admin" } else { "member" })
        }
        None => {
            let id = sqlx::query_scalar::<_, i64>(
                "insert into guilds (name) values ('Kithos') returning id",
            )
            .fetch_one(pool)
            .await
            .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "guild creation failed"))?;

            sqlx::query(
                "insert into channels (guild_id, name, kind)
                 values (?, 'general', 'text'), (?, 'voice', 'voice')",
            )
            .bind(id)
            .bind(id)
            .execute(pool)
            .await
            .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "channel creation failed"))?;

            (id, "admin")
        }
    };

    sqlx::query("insert into members (guild_id, user_id, role) values (?, ?, ?)")
        .bind(guild_id)
        .bind(user_id)
        .bind(role)
        .execute(pool)
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "membership failed"))?;

    Ok(())
}

async fn create_session(pool: &SqlitePool, user_id: i64) -> Result<String, ApiError> {
    let token = new_session_token();
    let now = now_secs();

    sqlx::query(
        "insert into sessions (token_hash, user_id, created_at, expires_at) values (?, ?, ?, ?)",
    )
    .bind(hash_token(&token))
    .bind(user_id)
    .bind(now)
    .bind(now + SESSION_TTL_SECONDS)
    .execute(pool)
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "session failed"))?;

    Ok(token)
}

fn row_to_message(row: sqlx::sqlite::SqliteRow) -> Message {
    Message {
        id: row.try_get("id").unwrap_or_default(),
        channel_id: row.try_get("channel_id").unwrap_or_default(),
        author_id: row.try_get("author_id").unwrap_or_default(),
        body: row.try_get("body").unwrap_or_default(),
        created_at: row.try_get("created_at").unwrap_or_default(),
        attachments: Vec::new(),
    }
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(axum::http::header::AUTHORIZATION)?.to_str().ok()?;
    value.strip_prefix("Bearer ").map(str::trim).filter(|t| !t.is_empty())
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}
