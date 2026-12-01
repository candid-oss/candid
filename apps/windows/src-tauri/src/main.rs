#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod local_channel;

use local_channel::{LocalRequest, LocalResponse};

#[tauri::command]
async fn local_request(
    state: tauri::State<'_, local_channel::Core>,
    request: LocalRequest,
) -> Result<LocalResponse, String> {
    let core = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || core.request(request))
        .await
        .map_err(|_| "读取核心回复失败。".to_string())?
        .map_err(|error| error.to_string())
}

fn main() {
    tauri::Builder::default()
        .manage(local_channel::Core::default())
        .invoke_handler(tauri::generate_handler![local_request])
        .build(tauri::generate_context!())
        .expect("build Candid")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                use tauri::Manager;
                app.state::<local_channel::Core>().stop();
            }
        });
}
