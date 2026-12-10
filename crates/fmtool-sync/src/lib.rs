//! Read-only FM27 save sync engine for FMTool.
//!
//! Strictly read-only: opens FM27 exclusively via `Process::open_read` and never
//! invokes any memory-writing API. Derived from FMLibreEditor (GPL-3.0-or-later),
//! which credits fm-editor by barak14.

pub mod reader;

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

pub const CURRENT_SCHEMA_VERSION: u32 = 1;
pub const AGENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Wire-format snapshot matching FMTool backend `internal/ingest/schema.go`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotPayload {
    pub header: Header,
    pub club: ClubPayload,
    pub players: Vec<PlayerPayload>,
    pub staff: Vec<StaffPayload>,
    pub tactics: Vec<TacticPayload>,
    pub selections: Vec<SelectionPayload>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub db_slice: Vec<DbSlicePlayer>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Header {
    pub schema_version: u32,
    pub agent_version: String,
    pub game_build: String,
    pub storefront: String,
    pub db_version: String,
    pub save_fingerprint: String,
    pub saves_loaded: u64,
    pub game_date: String,
    pub manager_name: String,
    pub health: HealthChecks,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub running_editors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthChecks {
    pub passed: bool,
    pub checks: BTreeMap<String, bool>,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClubPayload {
    pub uid: i64,
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub short_name: String,
    pub reputation: i32,
    pub facilities: BTreeMap<String, serde_json::Value>,
    pub finances: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerPayload {
    pub uid: i64,
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub full_name: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub nationality: String,
    pub club_uid: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_loan_from: Option<i64>,
    pub is_loaned_out: bool,
    pub age: i16,
    pub ca: i16,
    pub pa: i16,
    /// 14 canonical ratings: [gk, dl, dc, dr, wbl, wbr, dm, ml, mc, mr, aml, amc, amr, st]
    pub ratings: [i16; 14],
    pub attributes: BTreeMap<String, i32>,
    pub personality: BTreeMap<String, i32>,
    pub contract: BTreeMap<String, serde_json::Value>,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub contract_ends: String,
    pub value_gbp: i64,
    pub wage_gbp: i32,
    pub injured: bool,
    pub banned: bool,
    pub made_by_game: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StaffPayload {
    pub uid: i64,
    pub name: String,
    pub job_code: i32,
    pub job: String,
    pub human_manager: bool,
    pub ca: i16,
    pub pa: i16,
    pub attributes: BTreeMap<String, i32>,
    pub contract: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TacticSlotPayload {
    pub key: String,
    pub pos: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub role_in: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub role_out: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TacticPayload {
    pub idx: i16,
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub formation: String,
    pub slots: Vec<TacticSlotPayload>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SelectionPayload {
    pub tactic_idx: i16,
    pub xi: Vec<i64>,
    pub subs: Vec<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbSlicePlayer {
    pub uid: i64,
    pub club_uid: i64,
    pub age: i16,
    pub ca: i16,
    pub pa: i16,
    pub value_gbp: i64,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub best_pos: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub nation: String,
    pub made_by_game: bool,
}

/// Persisted local pairing config for the desktop sync agent.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentConfig {
    pub server_url: String,
    pub device_id: String,
    pub device_token: String,
    #[serde(default = "default_true")]
    pub share_crowd_slice: bool,
    #[serde(default = "default_interval")]
    pub sync_interval_days: i64,
}

fn default_true() -> bool {
    true
}

fn default_interval() -> i64 {
    7
}

impl AgentConfig {
    pub fn default_path() -> Result<PathBuf> {
        #[cfg(windows)]
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .context("APPDATA env var not set")?;
        #[cfg(not(windows))]
        let base = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join(".config"))
            .context("HOME env var not set")?;
        Ok(base.join("fmtool-agent").join("config.json"))
    }

    pub fn load() -> Result<Self> {
        let path = Self::default_path()?;
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("not paired yet (missing {})", path.display()))?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub fn save(&self) -> Result<PathBuf> {
        let path = Self::default_path()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, serde_json::to_string_pretty(self)?)?;
        Ok(path)
    }
}

/// Maps upstream's 15-position FM order (`gk, sw, dl, dc, dr, dm, ml, mc, mr, aml, amc, amr, st, wbl, wbr`)
/// into FMTool's 14 canonical positions (`gk, dl, dc, dr, wbl, wbr, dm, ml, mc, mr, aml, amc, amr, st`).
pub fn map_position_ratings(raw15: &[u8; 15]) -> [i16; 14] {
    [
        i16::from(raw15[0]),  // gk
        i16::from(raw15[2]),  // dl (skipping sw at [1])
        i16::from(raw15[3]),  // dc
        i16::from(raw15[4]),  // dr
        i16::from(raw15[13]), // wbl
        i16::from(raw15[14]), // wbr
        i16::from(raw15[5]),  // dm
        i16::from(raw15[6]),  // ml
        i16::from(raw15[7]),  // mc
        i16::from(raw15[8]),  // mr
        i16::from(raw15[9]),  // aml
        i16::from(raw15[10]), // amc
        i16::from(raw15[11]), // amr
        i16::from(raw15[12]), // st
    ]
}

/// Compresses a validated SnapshotPayload into zstd-compressed JSON bytes.
pub fn encode_snapshot_zstd(payload: &SnapshotPayload) -> Result<Vec<u8>> {
    if !payload.header.health.passed {
        bail!(
            "refusing to encode snapshot: health checks failed ({})",
            payload.header.health.message
        );
    }
    let json = serde_json::to_vec(payload)?;
    let compressed = zstd::encode_all(&json[..], 3)?;
    Ok(compressed)
}

#[derive(Debug, Deserialize)]
pub struct PairResponse {
    pub device_id: String,
    pub device_token: String,
}

#[derive(Debug, Deserialize)]
pub struct IngestResponse {
    pub save_id: String,
    pub snapshot_id: i64,
    pub status: String,
    pub edited: bool,
}

/// Redeems a short pairing code from the phone/web app for a revocable device token.
pub fn pair_device(server_url: &str, code: &str, device_name: &str) -> Result<AgentConfig> {
    let url = format!("{}/v1/agent/pair", server_url.trim_end_matches('/'));
    let platform = if cfg!(windows) { "windows" } else { "macos" };
    let resp: PairResponse = ureq::post(&url)
        .send_json(serde_json::json!({
            "code": code.trim().to_uppercase(),
            "device_name": device_name,
            "platform": platform,
            "agent_version": AGENT_VERSION,
        }))
        .context("pairing request failed")?
        .into_json()
        .context("invalid pairing response")?;

    let cfg = AgentConfig {
        server_url: server_url.trim_end_matches('/').to_owned(),
        device_id: resp.device_id,
        device_token: resp.device_token,
        share_crowd_slice: true,
        sync_interval_days: 7,
    };
    cfg.save()?;
    Ok(cfg)
}

/// Uploads a health-verified, zstd-compressed snapshot to the FMTool backend.
pub fn upload_snapshot(cfg: &AgentConfig, payload: &SnapshotPayload) -> Result<IngestResponse> {
    let body = encode_snapshot_zstd(payload)?;
    let url = format!("{}/v1/ingest/snapshot", cfg.server_url.trim_end_matches('/'));
    let resp: IngestResponse = ureq::post(&url)
        .set("Authorization", &format!("Bearer {}", cfg.device_token))
        .set("Content-Type", "application/zstd")
        .set("Content-Encoding", "zstd")
        .send_bytes(&body)
        .context("snapshot upload failed")?
        .into_json()
        .context("invalid ingest response")?;
    Ok(resp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_15_fm_positions_to_14_canonical_positions() {
        let mut raw = [1u8; 15];
        raw[0] = 20;  // gk
        raw[1] = 19;  // sw (ignored)
        raw[2] = 15;  // dl
        raw[13] = 17; // wbl
        raw[14] = 18; // wbr
        raw[12] = 20; // st
        let mapped = map_position_ratings(&raw);
        assert_eq!(mapped[0], 20);  // gk
        assert_eq!(mapped[1], 15);  // dl
        assert_eq!(mapped[4], 17);  // wbl
        assert_eq!(mapped[5], 18);  // wbr
        assert_eq!(mapped[13], 20); // st
    }

    #[test]
    fn refuses_to_encode_failed_health_checks() {
        let payload = SnapshotPayload {
            header: Header {
                schema_version: CURRENT_SCHEMA_VERSION,
                agent_version: AGENT_VERSION.into(),
                game_build: "test".into(),
                storefront: "gamepass".into(),
                db_version: "2700".into(),
                save_fingerprint: "gamepass:1".into(),
                saves_loaded: 1,
                game_date: "2026-11-15".into(),
                manager_name: "Test".into(),
                health: HealthChecks {
                    passed: false,
                    checks: BTreeMap::new(),
                    message: "players check failed".into(),
                },
                running_editors: vec![],
            },
            club: ClubPayload {
                uid: 1,
                name: "Test FC".into(),
                short_name: String::new(),
                reputation: 5000,
                facilities: BTreeMap::new(),
                finances: BTreeMap::new(),
            },
            players: vec![],
            staff: vec![],
            tactics: vec![],
            selections: vec![],
            db_slice: vec![],
        };
        assert!(encode_snapshot_zstd(&payload).is_err());
    }
}
