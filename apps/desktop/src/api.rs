use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use kithos_proto::{
    AuthResponse, CreateDmRequest, DmChannel, Event, Guild, JoinRoom, LoginRequest, Member, Message,
    MessagePage, RegisterRequest, SendMessageRequest, UpdateProfileRequest, User, UserSummary,
    UploadResponse, VoiceOccupancy, PROTOCOL_HEADER, PROTOCOL_VERSION,
};
use livekit::options::TrackPublishOptions;
use livekit::prelude::{
    LocalAudioTrack, LocalTrack, RemoteTrack, Room, RoomEvent, RoomOptions, TrackSource, TrackSid,
};
use livekit::PlatformAudio;
use serde::de::DeserializeOwned;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::Mutex;
use tauri::async_runtime::JoinHandle;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

pub const MESSAGE_NEW: &str = "message_new";
pub const VOICE_STATE: &str = "voice_state";
pub const VOICE_CHANGED: &str = "voice_changed";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ShareSource {
    Screen,
    Window,
}
pub const PRESENCE_CHANGED: &str = "presence_changed";


#[derive(Clone, serde::Serialize)]
pub struct PresenceChange {
    pub user_id: i64,
    pub online: bool,
}

#[derive(Clone, serde::Serialize)]
pub struct VoiceState {
    pub channel_id: Option<i64>,
    pub sharing: bool,
    pub mic: bool,
    pub deafened: bool,
    pub error: Option<String>,
}

pub struct VoiceSession {
    channel_id: i64,
    room: std::sync::Arc<Room>,
    share: Option<Share>,
    _audio: Option<PlatformAudio>,
    mic: Option<LocalAudioTrack>,
}

pub struct Share {
    pump: livekit_capture::pump::RunningPump,
    sid: TrackSid,
}

impl Drop for VoiceSession {
    fn drop(&mut self) {
        if let Some(share) = &self.share {
            share.pump.stop();
        }
    }
}

pub struct Session {
    base: String,
    token: Option<String>,
}

pub struct Preferences {
    mic: bool,
    deafened: bool,
}

pub struct AppState {
    prefs: Mutex<Preferences>,
    session: Mutex<Session>,
    events: Mutex<Option<JoinHandle<()>>>,
    voice: Mutex<Option<VoiceSession>>,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            prefs: Mutex::new(Preferences { mic: true, deafened: false }),
            session: Mutex::new(Session {
                base: option_env!("KITHOS_DEFAULT_SERVER")
                    .unwrap_or("http://127.0.0.1:8080")
                    .to_string(),
                token: None,
            }),
            events: Mutex::new(None),
            voice: Mutex::new(None),
        }
    }

    async fn base_and_token(&self) -> Result<(String, String), String> {
        let session = self.session.lock().await;
        let token = session
            .token
            .clone()
            .ok_or("not signed in")?;
        Ok((session.base.clone(), token))
    }

    async fn authed(&self, method: reqwest::Method, path: &str) -> Result<reqwest::RequestBuilder, String> {
        let (base, token) = self.base_and_token().await?;
        Ok(http_client()
            .request(method, format!("{base}{path}"))
            .header(PROTOCOL_HEADER, PROTOCOL_VERSION.to_string())
            .bearer_auth(token))
    }
}

#[cfg(debug_assertions)]
pub fn dev_auto_login(state: &AppState) {
    let Ok(credentials) = std::env::var("KITHOS_DEV_LOGIN") else {
        return;
    };
    let Some((username, password)) = credentials.split_once(':') else {
        eprintln!("dev login: expected user:password");
        return;
    };

    let base = tauri::async_runtime::block_on(async { state.session.lock().await.base.clone() });
    let response = tauri::async_runtime::block_on(async {
        http_client()
            .post(format!("{base}/auth/login"))
            .header(PROTOCOL_HEADER, PROTOCOL_VERSION.to_string())
            .json(&LoginRequest { username: username.to_string(), password: password.to_string() })
            .send()
            .await
    });

    let Ok(response) = response else {
        eprintln!("dev login: server unreachable");
        return;
    };

    match tauri::async_runtime::block_on(decode::<AuthResponse>(response)) {
        Ok(auth) => {
            tauri::async_runtime::block_on(async {
                state.session.lock().await.token = Some(auth.token);
            });
            eprintln!("dev login: signed in as {}", auth.user.username);
        }
        Err(error) => eprintln!("dev login failed: {error}"),
    }
}

#[tauri::command]
pub async fn configure(state: State<'_, AppState>, base: String) -> Result<(), String> {
    let trimmed = base.trim().trim_end_matches('/').to_string();
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err("server address must start with http:// or https://".to_string());
    }
    state.session.lock().await.base = trimmed;
    Ok(())
}

#[tauri::command]
pub async fn register(
    state: State<'_, AppState>,
    username: String,
    display_name: String,
    password: String,
    invite: Option<String>,
) -> Result<User, String> {
    let base = state.session.lock().await.base.clone();
    let response = http_client()
        .post(format!("{base}/auth/register"))
        .header(PROTOCOL_HEADER, PROTOCOL_VERSION.to_string())
        .json(&RegisterRequest { username, display_name, password, invite })
        .send()
        .await
        .map_err(network_error)?;

    let auth: AuthResponse = decode(response).await?;
    finish_login(&state, auth).await
}

#[tauri::command]
pub async fn login(
    state: State<'_, AppState>,
    username: String,
    password: String,
) -> Result<User, String> {
    let base = state.session.lock().await.base.clone();
    let response = http_client()
        .post(format!("{base}/auth/login"))
        .header(PROTOCOL_HEADER, PROTOCOL_VERSION.to_string())
        .json(&LoginRequest { username, password })
        .send()
        .await
        .map_err(network_error)?;

    let auth: AuthResponse = decode(response).await?;
    finish_login(&state, auth).await
}

async fn finish_login(state: &State<'_, AppState>, auth: AuthResponse) -> Result<User, String> {
    if let Some(handle) = state.events.lock().await.take() {
        handle.abort();
    }
    state.session.lock().await.token = Some(auth.token);
    Ok(auth.user)
}

#[tauri::command]
pub async fn logout(state: State<'_, AppState>) -> Result<(), String> {
    if let Ok(request) = state.authed(reqwest::Method::POST, "/auth/logout").await {
        let _ = request.send().await;
    }
    if let Some(handle) = state.events.lock().await.take() {
        handle.abort();
    }
    state.session.lock().await.token = None;
    Ok(())
}

#[tauri::command]
pub async fn me(state: State<'_, AppState>) -> Result<User, String> {
    let response = state.authed(reqwest::Method::GET, "/me").await?.send().await.map_err(network_error)?;
    decode(response).await
}

#[tauri::command]
pub async fn update_profile(
    state: State<'_, AppState>,
    display_name: Option<String>,
    bio: Option<String>,
    avatar: Option<String>,
    banner: Option<String>,
) -> Result<User, String> {
    let response = state
        .authed(reqwest::Method::PATCH, "/me")
        .await?
        .json(&UpdateProfileRequest { display_name, bio, avatar, banner })
        .send()
        .await
        .map_err(network_error)?;
    decode(response).await
}

#[tauri::command]
pub async fn guilds(state: State<'_, AppState>) -> Result<Vec<Guild>, String> {
    let response = state.authed(reqwest::Method::GET, "/guilds").await?.send().await.map_err(network_error)?;
    decode(response).await
}

#[tauri::command]
pub async fn guild_members(state: State<'_, AppState>, guild_id: i64) -> Result<Vec<Member>, String> {
    let response = state
        .authed(reqwest::Method::GET, &format!("/guilds/{guild_id}/members"))
        .await?
        .send()
        .await
        .map_err(network_error)?;
    decode(response).await
}

#[tauri::command]
pub async fn users(state: State<'_, AppState>) -> Result<Vec<UserSummary>, String> {
    let response = state.authed(reqwest::Method::GET, "/users").await?.send().await.map_err(network_error)?;
    decode(response).await
}

#[tauri::command]
pub async fn dms(state: State<'_, AppState>) -> Result<Vec<DmChannel>, String> {
    let response = state.authed(reqwest::Method::GET, "/dms").await?.send().await.map_err(network_error)?;
    decode(response).await
}

#[tauri::command]
pub async fn create_dm(state: State<'_, AppState>, user_id: i64) -> Result<DmChannel, String> {
    let response = state
        .authed(reqwest::Method::POST, "/dms")
        .await?
        .json(&CreateDmRequest { user_id })
        .send()
        .await
        .map_err(network_error)?;
    decode(response).await
}

#[tauri::command]
pub async fn list_messages(
    state: State<'_, AppState>,
    channel_id: i64,
    before: Option<i64>,
    limit: Option<i64>,
) -> Result<MessagePage, String> {
    let mut path = format!("/channels/{channel_id}/messages");
    let mut query = Vec::new();
    if let Some(before) = before {
        query.push(format!("before={before}"));
    }
    if let Some(limit) = limit {
        query.push(format!("limit={limit}"));
    }
    if !query.is_empty() {
        path.push('?');
        path.push_str(&query.join("&"));
    }

    let response = state.authed(reqwest::Method::GET, &path).await?.send().await.map_err(network_error)?;
    decode(response).await
}

#[tauri::command]
pub async fn send_message(
    state: State<'_, AppState>,
    channel_id: i64,
    body: String,
) -> Result<Message, String> {
    let response = state
        .authed(reqwest::Method::POST, &format!("/channels/{channel_id}/messages"))
        .await?
        .json(&SendMessageRequest { body, attachment_ids: Vec::new() })
        .send()
        .await
        .map_err(network_error)?;
    decode(response).await
}

async fn stop_voice(state: &AppState) {
    let channel = {
        let guard = state.voice.lock().await;
        guard.as_ref().map(|session| session.channel_id)
    };

    if let Some(channel_id) = channel {
        if let Ok(request) = state
            .authed(reqwest::Method::POST, &format!("/channels/{channel_id}/voice/leave"))
            .await
        {
            let _ = request.send().await;
        }
    }

    if let Some(session) = state.voice.lock().await.take() {
        let _ = session.room.close().await;
    }
}

#[tauri::command]
pub async fn join_voice(
    app: AppHandle,
    state: State<'_, AppState>,
    channel_id: i64,
) -> Result<(), String> {
    join_voice_inner(&app, &state, channel_id).await
}

#[cfg(debug_assertions)]
pub fn dev_auto_join(app: &AppHandle) {
    let Ok(raw) = std::env::var("KITHOS_DEV_JOIN") else {
        return;
    };
    let Ok(channel_id) = raw.parse::<i64>() else {
        return;
    };

    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = handle.state::<AppState>();
        match join_voice_inner(&handle, &state, channel_id).await {
            Ok(()) => {
                eprintln!("dev join: joined channel {channel_id}");
                match share_screen(handle.clone(), state.clone(), "screen".to_string()).await {
                    Ok(()) => eprintln!("dev join: sharing"),
                    Err(error) => eprintln!("dev share failed: {error}"),
                }

            }
            Err(error) => eprintln!("dev join failed: {error}"),
        }
    });
}

async fn join_voice_inner(
    app: &AppHandle,
    state: &AppState,
    channel_id: i64,
) -> Result<(), String> {
    stop_voice(&state).await;

    let response = state
        .authed(reqwest::Method::POST, &format!("/channels/{channel_id}/join"))
        .await?
        .send()
        .await
        .map_err(network_error)?;
    let join: JoinRoom = decode(response).await?;

    let (room, events) = Room::connect(&join.url, &join.token, RoomOptions::default())
        .await
        .map_err(|e| format!("cannot join the voice room: {e}"))?;

    let (audio, mic, warning) = start_microphone(&room).await;
    let (mic_on, deafened) = {
        let prefs = state.prefs.lock().await;
        (prefs.mic && !prefs.deafened, prefs.deafened)
    };

    if let Some(track) = &mic {
        if mic_on {
            track.enable();
        } else {
            track.disable();
        }
    }

    if deafened {
        apply_deafen(&room, true);
    }

    let mut room_events = events;
    tauri::async_runtime::spawn(async move { watch_remote_video(&mut room_events).await });

    let room = std::sync::Arc::new(room);
    *state.voice.lock().await = Some(VoiceSession {
        channel_id,
        room: std::sync::Arc::clone(&room),
        share: None,
        _audio: audio,
        mic,
    });

    let _ = app.emit(
        VOICE_STATE,
        VoiceState {
            channel_id: Some(channel_id),
            sharing: false,
            mic: mic_on,
            deafened,
            error: warning,
        },
    );
    Ok(())
}

async fn watch_remote_video(events: &mut tokio::sync::mpsc::UnboundedReceiver<RoomEvent>) {
    while let Some(event) = events.recv().await {
        let RoomEvent::TrackSubscribed { track, .. } = event else {
            continue;
        };
        let RemoteTrack::Video(video) = track else {
            continue;
        };

        let mut stream =
            livekit::webrtc::video_stream::native::NativeVideoStream::new(video.rtc_track());

        tauri::async_runtime::spawn(async move {
            use futures_util::StreamExt;
            let mut frames = 0u64;
            let start = std::time::Instant::now();

            while let Some(frame) = stream.next().await {
                frames += 1;
                if frames % 60 == 0 && cfg!(debug_assertions) {
                    let secs = start.elapsed().as_secs_f64();
                    eprintln!(
                        "remote video: {frames} frames at {}x{} ({:.1} fps)",
                        frame.buffer.as_ref().width(),
                        frame.buffer.as_ref().height(),
                        frames as f64 / secs
                    );
                }
            }
        });
    }
}

async fn start_microphone(
    room: &Room,
) -> (Option<PlatformAudio>, Option<LocalAudioTrack>, Option<String>) {
    let audio = match PlatformAudio::new() {
        Ok(audio) => audio,
        Err(error) => return (None, None, Some(format!("no microphone: {error}"))),
    };

    let track = LocalAudioTrack::create_audio_track("microphone", audio.rtc_source());
    let published = room
        .local_participant()
        .publish_track(
            LocalTrack::Audio(track.clone()),
            TrackPublishOptions {
                source: TrackSource::Microphone,
                ..Default::default()
            },
        )
        .await;

    match published {
        Ok(_) => (Some(audio), Some(track), None),
        Err(error) => (None, None, Some(format!("microphone unavailable: {error}"))),
    }
}

#[tauri::command]
pub async fn set_mic(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), String> {
    let (channel_id, sharing, deafened) = {
        let mut prefs = state.prefs.lock().await;
        if prefs.deafened && enabled {
            prefs.deafened = false;
        }
        prefs.mic = enabled;

        let guard = state.voice.lock().await;
        if let Some(session) = guard.as_ref() {
            if let Some(track) = &session.mic {
                if enabled {
                    track.enable();
                } else {
                    track.disable();
                }
            }
        }

        let deafened = prefs.deafened;
        (guard.as_ref().map(|session| session.channel_id), guard.as_ref().and_then(|session| session.share.as_ref()).is_some(), deafened)
    };

    let _ = app.emit(
        VOICE_STATE,
        VoiceState { channel_id, sharing, mic: enabled, deafened, error: None },
    );
    Ok(())
}

#[tauri::command]
pub async fn set_deafen(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), String> {
    let (channel_id, sharing, mic_on) = {
        let mut prefs = state.prefs.lock().await;
        prefs.deafened = enabled;
        if enabled {
            prefs.mic = false;
        }

        let mic_on = prefs.mic;
        let guard = state.voice.lock().await;

        if let Some(session) = guard.as_ref() {
            if let Some(track) = &session.mic {
                if mic_on {
                    track.enable();
                } else {
                    track.disable();
                }
            }
            apply_deafen(&session.room, enabled);
        }

        (guard.as_ref().map(|session| session.channel_id), guard.as_ref().and_then(|session| session.share.as_ref()).is_some(), mic_on)
    };

    let _ = app.emit(
        VOICE_STATE,
        VoiceState {
            channel_id,
            sharing,
            mic: mic_on,
            deafened: enabled,
            error: None,
        },
    );
    Ok(())
}

fn apply_deafen(room: &Room, deafened: bool) {
    for participant in room.remote_participants().values() {
        for publication in participant.track_publications().values() {
            if let Some(RemoteTrack::Audio(track)) = publication.track() {
                if deafened {
                    track.disable();
                } else {
                    track.enable();
                }
            }
        }
    }
}

#[tauri::command]
pub async fn share_screen(app: AppHandle, state: State<'_, AppState>, mode: String) -> Result<(), String> {
    let (room, channel_id) = {
        let guard = state.voice.lock().await;
        let session = guard.as_ref().ok_or("join a voice channel first")?;
        (std::sync::Arc::clone(&session.room), session.channel_id)
    };

    let source = if mode == "window" { ShareSource::Window } else { ShareSource::Screen };
    let (pump, sid) = crate::voice::publish_screen(&room, source).await?;

    {
        let mut guard = state.voice.lock().await;
        match guard.as_mut() {
            Some(session) if session.channel_id == channel_id => {
                if let Some(previous) = session.share.replace(Share { pump, sid }) {
                    previous.pump.stop();
                    let _ = room.local_participant().unpublish_track(&previous.sid).await;
                }
            }
            _ => {
                pump.stop();
                return Err("voice session ended before sharing started".to_string());
            }
        }
    }

    let _ = app.emit(
        VOICE_STATE,
        VoiceState {
            channel_id: Some(channel_id),
            sharing: true,
            mic: true,
            deafened: false,
            error: None,
        },
    );
    Ok(())
}

#[tauri::command]
pub async fn server_base(state: State<'_, AppState>) -> Result<String, String> {
    Ok(state.session.lock().await.base.clone())
}

#[tauri::command]
pub async fn upload_bytes(
    state: State<'_, AppState>,
    filename: String,
    mime: String,
    bytes: Vec<u8>,
) -> Result<UploadResponse, String> {
    let part = reqwest::multipart::Part::bytes(bytes)
        .file_name(filename)
        .mime_str(&mime)
        .map_err(|e| format!("unsupported file type: {e}"))?;
    let form = reqwest::multipart::Form::new().part("file", part);

    let response = state
        .authed(reqwest::Method::POST, "/upload")
        .await?
        .multipart(form)
        .send()
        .await
        .map_err(network_error)?;
    decode(response).await
}

#[tauri::command]
pub async fn hide_dm(state: State<'_, AppState>, channel_id: i64) -> Result<(), String> {
    let response = state
        .authed(reqwest::Method::POST, &format!("/channels/{channel_id}/dm/hide"))
        .await?
        .send()
        .await
        .map_err(network_error)?;

    if response.status().is_success() {
        Ok(())
    } else {
        Err(format!("could not remove the conversation ({})", response.status()))
    }
}

#[tauri::command]
pub async fn voice_occupancy(state: State<'_, AppState>) -> Result<Vec<VoiceOccupancy>, String> {
    let response = state.authed(reqwest::Method::GET, "/voice").await?.send().await.map_err(network_error)?;
    decode(response).await
}

#[tauri::command]
pub async fn stop_share(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let mut guard = state.voice.lock().await;
    let Some(session) = guard.as_mut() else {
        return Ok(());
    };

    let channel_id = session.channel_id;
    let room = std::sync::Arc::clone(&session.room);

    if let Some(share) = session.share.take() {
        share.pump.stop();
        let _ = room.local_participant().unpublish_track(&share.sid).await;
    }
    drop(guard);

    let _ = app.emit(
        VOICE_STATE,
        VoiceState {
            channel_id: Some(channel_id),
            sharing: false,
            mic: true,
            deafened: false,
            error: None,
        },
    );
    Ok(())
}

#[tauri::command]
pub async fn leave_voice(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    stop_voice(&state).await;
    let _ = app.emit(
        VOICE_STATE,
        VoiceState {
            channel_id: None,
            sharing: false,
            mic: false,
            deafened: false,
            error: None,
        },
    );
    Ok(())
}

#[tauri::command]
pub async fn connect_events(app: AppHandle) -> Result<(), String> {
    let events_app = app.clone();
    let state = app.state::<AppState>();
    let (base, token) = state.base_and_token().await?;
    let url = format!("{}/events", websocket_base(&base));

    let mut request = url.into_client_request().map_err(|e| e.to_string())?;
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().map_err(|e| format!("{e}"))?);
    request.headers_mut().insert(
        PROTOCOL_HEADER,
        PROTOCOL_VERSION.to_string().parse().map_err(|e| format!("{e}"))?,
    );

    let (socket, _) = tokio_tungstenite::connect_async(request).await.map_err(network_error)?;
    let (mut sink, mut stream) = socket.split();

    if let Some(handle) = state.events.lock().await.take() {
        handle.abort();
    }

    let handle = tauri::async_runtime::spawn(async move {
        while let Some(Ok(frame)) = stream.next().await {
            let Ok(text) = frame.into_text() else {
                continue;
            };
            let Ok(event) = serde_json::from_str::<Event>(&text) else {
                continue;
            };
            match event {
                Event::MessageNew(message) => {
                    let _ = events_app.emit(MESSAGE_NEW, message);
                }
                Event::PresenceChanged { user_id, online } => {
                    let _ = events_app.emit(PRESENCE_CHANGED, PresenceChange { user_id, online });
                }
                Event::VoiceChanged { .. } => {
                    let _ = events_app.emit(VOICE_CHANGED, ());
                }
            }
        }
        let _ = sink.close().await;
    });

    *state.events.lock().await = Some(handle);
    Ok(())
}

fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .expect("http client")
}

fn websocket_base(base: &str) -> String {
    if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        base.to_string()
    }
}

async fn decode<T: DeserializeOwned>(response: reqwest::Response) -> Result<T, String> {
    let status = response.status();
    let bytes = response.bytes().await.map_err(network_error)?;

    if !status.is_success() {
        let message = serde_json::from_slice::<kithos_proto::ErrorBody>(&bytes)
            .map(|body| body.error)
            .unwrap_or_else(|_| format!("request failed with {status}"));
        return Err(message);
    }

    serde_json::from_slice(&bytes).map_err(|e| format!("unreadable response: {e}"))
}

fn network_error(error: impl std::fmt::Display) -> String {
    format!("cannot reach the server: {error}")
}
