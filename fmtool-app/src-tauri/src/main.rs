#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use fmtool_sync::reader::{GameStatus, attach_readonly, extract_snapshot, inspect_status};
use fmtool_sync::{AgentConfig, pair_device, upload_snapshot};

#[tauri::command]
fn game_status() -> GameStatus {
    inspect_status(None)
}

#[tauri::command]
fn pair_with_code(server_url: String, code: String) -> Result<String, String> {
    let host = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "FM Desktop".to_owned());
    let cfg = pair_device(&server_url, &code, &host).map_err(|e| format!("{e:#}"))?;
    Ok(format!("Paired device {}", cfg.device_id))
}

#[tauri::command]
fn sync_now() -> Result<String, String> {
    let cfg = AgentConfig::load().map_err(|e| format!("{e:#}"))?;
    let session = attach_readonly(None).map_err(|e| format!("{e:#}"))?;
    let payload = extract_snapshot(&session, cfg.share_crowd_slice).map_err(|e| format!("{e:#}"))?;
    let resp = upload_snapshot(&cfg, &payload).map_err(|e| format!("{e:#}"))?;
    Ok(format!(
        "Synced {} ({}) -> snapshot #{}",
        payload.club.name, payload.header.game_date, resp.snapshot_id
    ))
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![game_status, pair_with_code, sync_now])
        .run(tauri::generate_context!())
        .expect("error running FMTool Sync Agent");
}
