// Dews — desktop RSS reader. Ported data layer (Fever deliberately absent) + command bridge.
pub mod commands;
pub mod data;
pub mod desktop;

use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(commands::AppState::new())
        // Serve downloaded article images and favicons from disk instead of
        // shipping base64 through IPC and WebView srcDoc strings.
        .register_uri_scheme_protocol("dews-img", |ctx, request| {
            match ctx.app_handle().try_state::<commands::AppState>() {
                Some(state) => {
                    commands::serve_stored_image(state.inner(), &request.uri().to_string())
                }
                None => tauri::http::Response::builder()
                    .status(503)
                    .body(Vec::new())
                    .unwrap(),
            }
        })
        .setup(|app| {
            // The tray exists only on Windows: macOS uses the Dock icon, which
            // is already the platform convention for a hidden window.
            #[cfg(target_os = "windows")]
            {
                if let Err(e) = desktop::setup_tray(app.handle()) {
                    eprintln!("创建系统托盘失败：{e}");
                }
            }
            // Push queued remote writes in the background: read/star marks,
            // subscriptions, edits and unsubscribes are applied locally right
            // away and reach the server here, so the UI never waits on the
            // network. Back off when all four queues are empty.
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut idle = false;
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(if idle { 6 } else { 2 }))
                        .await;
                    let state = handle.state::<commands::AppState>();
                    commands::pump_remote_queue(state.inner()).await;
                    idle = !commands::has_pending_remote_work(state.inner());
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::bootstrap,
            commands::save_settings,
            commands::apply_filter_rules,
            commands::get_fonts,
            commands::is_portable,
            commands::is_windows,
            commands::set_unread_badge,
            commands::restart_app,
            commands::search_articles,
            commands::get_article_html,
            commands::get_article_layout,
            commands::set_article_gallery,
            commands::fetch_image_data,
            commands::fetch_favicon,
            commands::fetch_full_text,
            commands::mark_article,
            commands::mark_articles_read,
            commands::sync_all,
            commands::sync_subscriptions,
            commands::sync_feed_articles,
            commands::add_feed,
            commands::check_feed,
            commands::remove_feed,
            commands::update_feed,
            commands::batch_move_feeds,
            commands::batch_delete_feeds,
            commands::create_group,
            commands::rename_group,
            commands::reorder_groups,
            commands::delete_group,
            commands::set_feed_group,
            commands::import_opml,
            commands::export_opml,
            commands::save_text_file,
            commands::validate_account,
            commands::save_account,
            commands::switch_account,
            commands::delete_account,
            commands::open_external,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(desktop::handle_run_event);
}
