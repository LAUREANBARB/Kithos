mod api;

fn main() {
    let state = api::AppState::new();
    #[cfg(debug_assertions)]
    api::dev_auto_login(&state);

    tauri::Builder::default()
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            api::configure,
            api::register,
            api::login,
            api::logout,
            api::me,
            api::update_profile,
            api::guilds,
            api::list_messages,
            api::send_message,
            api::connect_events,
        ])
        .run(tauri::generate_context!())
        .expect("failed to start Kithos");
}
