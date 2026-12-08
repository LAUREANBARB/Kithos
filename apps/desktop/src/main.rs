mod api;
#[cfg(target_os = "linux")]
mod voice;
#[cfg(not(target_os = "linux"))]
#[path = "voice_stub.rs"]
mod voice;

fn main() {
    let state = api::AppState::new();
    #[cfg(debug_assertions)]
    api::dev_auto_login(&state);

    tauri::Builder::default()
        .manage(state)
        .setup(|app| {
            #[cfg(debug_assertions)]
            api::dev_auto_join(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            api::configure,
            api::register,
            api::login,
            api::logout,
            api::me,
            api::update_profile,
            api::guilds,
            api::guild_members,
            api::users,
            api::dms,
            api::create_dm,
            api::list_messages,
            api::send_message,
            api::connect_events,
            api::join_voice,
            api::set_mic,
            api::set_deafen,
            api::share_screen,
            api::voice_occupancy,
            api::server_base,
            api::upload_bytes,
            api::hide_dm,
            api::stop_share,
            api::leave_voice,
        ])
        .run(tauri::generate_context!())
        .expect("failed to start Kithos");
}
