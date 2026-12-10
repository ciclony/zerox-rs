#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;

use std::sync::Mutex;

use commands::AppEnv;
use tauri::Manager;

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let env = AppEnv::init(app.handle())?;
            app.manage(Mutex::new(env));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::env_info,
            commands::list_targets,
            commands::plan_target,
            commands::install_target,
            commands::uninstall_target,
            commands::restore_target,
            commands::repair_targets,
            commands::memory_read,
            commands::memory_write,
            commands::skills_list,
            commands::skill_read,
            commands::skill_write,
            commands::skill_create,
            commands::skill_delete,
            commands::mcp_load,
            commands::mcp_save,
            commands::mcp_apply,
            commands::open_url,
            commands::open_path,
            commands::win_minimize,
            commands::win_close,
            commands::win_toggle_maximize,
        ])
        .run(tauri::generate_context!())
        .expect("falha ao iniciar o ZERO-X");
}
