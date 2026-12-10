//! Strictly read-only FM27 process attachment and snapshot extraction.
//!
//! Only ever calls `Process::open_read`. Never opens a writable handle or calls
//! any mutation method on `Session`.

use std::collections::{BTreeMap, HashMap};

use anyhow::{Context, Result, bail};
use fmlibre_core::{
    ArraySource, Check, FmDate, PlayerIndex, Session, Storefront, find_game, job_name,
};
use fmlibre_mem::{Process, find_processes};

use crate::{
    AGENT_VERSION, CURRENT_SCHEMA_VERSION, ClubPayload, DbSlicePlayer, Header, HealthChecks,
    PlayerPayload, SelectionPayload, SnapshotPayload, StaffPayload, TacticPayload,
    TacticSlotPayload, map_position_ratings,
};

/// Required upstream sanity checks before trusting any read (Rule 4: Check before trust).
const REQUIRED_CHECKS: [Check; 8] = [
    Check::GameDate,
    Check::Players,
    Check::Positions,
    Check::Attributes,
    Check::Contracts,
    Check::Teams,
    Check::Staff,
    Check::Clubs,
];

/// Known live editors whose presence marks a save as potentially edited for crowd stats.
const KNOWN_EDITOR_PROCESSES: &[(&str, &str)] = &[
    ("FMRTE.exe", "FMRTE"),
    ("FMRTE27.exe", "FMRTE"),
    ("FMLibreEditor.exe", "FMLibreEditor"),
    ("FMLibreEditor", "FMLibreEditor"),
    ("cheatengine-x86_64.exe", "CheatEngine"),
    ("cheatengine-x86_64-SSE4-AVX2.exe", "CheatEngine"),
];

/// Summary of the running FM27 game and its health status.
#[derive(Debug, Clone, serde::Serialize)]
pub struct GameStatus {
    pub running: bool,
    pub pid: Option<u32>,
    pub storefront: String,
    pub game_build: String,
    pub known_build: bool,
    pub game_date: Option<String>,
    pub health_passed: bool,
    pub failed_checks: Vec<String>,
    pub club_name: Option<String>,
    pub manager_name: Option<String>,
    pub running_editors: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Attaches to the running FM27 process in strictly read-only mode.
pub fn attach_readonly(pid: Option<u32>) -> Result<Session> {
    let game_pid = find_game(pid).map_err(|e| anyhow::anyhow!("{e}"))?;
    let process = Process::open_read(game_pid).context("failed to open FM27 read-only")?;
    debug_assert!(!process.can_write(), "fmtool-sync must never hold a writable handle");
    let session =
        Session::connect(process, ArraySource::ProfileFirst).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(session)
}

/// Checks running processes for known live editors (read-only process enumeration).
pub fn detect_running_editors() -> Vec<String> {
    let mut found = Vec::new();
    for &(exe, label) in KNOWN_EDITOR_PROCESSES {
        if let Ok(list) = find_processes(exe)
            && !list.is_empty()
            && !found.iter().any(|x| x == label)
        {
            found.push(label.to_owned());
        }
    }
    found
}

/// Evaluates required upstream health checks.
pub fn evaluate_health(session: &Session) -> HealthChecks {
    let health = session.health();
    let mut checks = BTreeMap::new();
    let mut failed = Vec::new();
    for r in &health.results {
        checks.insert(r.check.key().to_owned(), r.passed);
    }
    for req in REQUIRED_CHECKS {
        let ok = checks.get(req.key()).copied().unwrap_or(false);
        if !ok {
            failed.push(req.key().to_owned());
        }
    }
    let passed = failed.is_empty();
    let message = if passed {
        String::new()
    } else {
        format!("failed required checks: {}", failed.join(", "))
    };
    HealthChecks { passed, checks, message }
}

/// Inspects the running game without building or uploading a snapshot.
pub fn inspect_status(pid: Option<u32>) -> GameStatus {
    let running_editors = detect_running_editors();
    let game_pid = match find_game(pid) {
        Ok(p) => p,
        Err(_) => {
            return GameStatus {
                running: false,
                pid: None,
                storefront: String::new(),
                game_build: String::new(),
                known_build: false,
                game_date: None,
                health_passed: false,
                failed_checks: vec![],
                club_name: None,
                manager_name: None,
                running_editors,
                error: None,
            };
        }
    };
    let session = match attach_readonly(Some(game_pid)) {
        Ok(s) => s,
        Err(err) => {
            return GameStatus {
                running: true,
                pid: Some(game_pid),
                storefront: String::new(),
                game_build: String::new(),
                known_build: false,
                game_date: None,
                health_passed: false,
                failed_checks: vec![],
                club_name: None,
                manager_name: None,
                running_editors,
                error: Some(err.to_string()),
            };
        }
    };

    let health = evaluate_health(&session);
    let failed_checks: Vec<String> = health
        .checks
        .iter()
        .filter(|(k, v)| !**v && REQUIRED_CHECKS.iter().any(|r| r.key() == k.as_str()))
        .map(|(k, _)| k.clone())
        .collect();

    let (manager_name, club_name) = session
        .staff()
        .ok()
        .and_then(|all| all.into_iter().find(|s| s.is_human))
        .map(|m| (Some(m.name), m.club))
        .unwrap_or((None, None));

    GameStatus {
        running: true,
        pid: Some(session.game.pid),
        storefront: storefront_slug(session.game.storefront).to_owned(),
        game_build: build_label(&session),
        known_build: session.known_build(),
        game_date: session.game_date().map(iso_date),
        health_passed: health.passed,
        failed_checks,
        club_name,
        manager_name,
        running_editors,
        error: None,
    }
}

/// Reads a complete, health-verified snapshot from the running save.
pub fn extract_snapshot(session: &Session, include_db_slice: bool) -> Result<SnapshotPayload> {
    let health = evaluate_health(session);
    if !health.passed {
        bail!("health check gate blocked sync: {}", health.message);
    }

    let game_date = session
        .game_date()
        .context("in-game date unavailable despite health checks")?;
    let all_players = session.players().map_err(|e| anyhow::anyhow!("{e}"))?;
    let all_staff = session.staff().map_err(|e| anyhow::anyhow!("{e}"))?;
    let all_clubs = session.clubs().map_err(|e| anyhow::anyhow!("{e}"))?;

    // Find human managers -> save fingerprint and managed club
    let mut human_managers: Vec<_> = all_staff.iter().filter(|s| s.is_human).collect();
    if human_managers.is_empty() {
        bail!("no human manager found in loaded save");
    }
    human_managers.sort_by_key(|m| m.uid);
    let primary = human_managers[0];
    let club_uid = primary
        .club_uid
        .context("human manager is currently unemployed (no club_uid)")?;
    let club_summary = all_clubs
        .iter()
        .find(|c| c.uid == club_uid)
        .context("human manager's club not found in club list")?;

    let storefront = storefront_slug(session.game.storefront).to_owned();
    let uid_list: Vec<String> = human_managers.iter().map(|m| m.uid.to_string()).collect();
    let fingerprint = format!("{storefront}:{}", uid_list.join(","));

    // Club details (facilities + finances)
    let mut facilities = BTreeMap::new();
    let mut finances = BTreeMap::new();
    if let Ok(Some(cd)) = session.club_details(club_summary) {
        for (k, v) in cd.facilities {
            facilities.insert(k.to_owned(), serde_json::json!(v));
        }
        if let Some(fin) = cd.finances {
            finances.insert("balance_gbp".into(), serde_json::json!(fin.balance));
            finances.insert("transfer_budget_gbp".into(), serde_json::json!(fin.transfer_budget));
            finances.insert("wage_budget_per_week_gbp".into(), serde_json::json!(fin.wage_budget));
            finances.insert(
                "total_wage_budget_per_week_gbp".into(),
                serde_json::json!(fin.total_wage_budget),
            );
            finances.insert("ticket_price_gbp".into(), serde_json::json!(fin.ticket_price));
        }
        if let Some(st) = cd.stadium {
            facilities.insert("stadium_name".into(), serde_json::json!(st.name));
            facilities.insert("stadium_capacity".into(), serde_json::json!(st.capacity));
        }
    }

    let club_payload = ClubPayload {
        uid: i64::from(club_summary.uid),
        name: club_summary.name.clone(),
        short_name: club_summary.short_name.clone().unwrap_or_default(),
        reputation: i32::from(club_summary.reputation.unwrap_or(0)),
        facilities,
        finances,
    };

    // Full profiles for the managed club's players (including loanees)
    let mut club_players = Vec::new();
    for pl in all_players.iter().filter(|p| p.club_uid == Some(club_uid)) {
        let details = session.player_details(pl).ok().flatten();
        let mut attrs = BTreeMap::new();
        let mut pers = BTreeMap::new();
        let mut contract_map = BTreeMap::new();
        let mut wage_gbp = 0i32;
        let mut contract_ends = pl.contract_expires.map(iso_date).unwrap_or_default();
        let mut injured = false;
        let mut banned = false;
        let mut on_loan_from = None;
        let mut is_loaned_out = false;

        if let Some(ref d) = details {
            for (k, a) in &d.attributes {
                attrs.insert(k.clone(), i32::from(a.value));
            }
            for (k, v) in &d.personality {
                pers.insert((*k).to_owned(), i32::from(*v));
            }
            if let Some(ref c) = d.contract {
                wage_gbp = c.wage;
                if let Some(exp) = c.expires {
                    contract_ends = iso_date(exp);
                }
                contract_map.insert("squad_status".into(), serde_json::json!(c.squad_status));
                contract_map.insert("transfer_listed".into(), serde_json::json!(c.transfer_listed));
                contract_map.insert("loan_listed".into(), serde_json::json!(c.loan_listed));
                if let Some(num) = c.squad_number {
                    contract_map.insert("squad_number".into(), serde_json::json!(num));
                }
                if let Some(ct) = c.contract_type {
                    contract_map.insert("contract_type".into(), serde_json::json!(ct));
                }
                if !c.clauses.is_empty() {
                    contract_map.insert("clauses".into(), serde_json::to_value(&c.clauses).unwrap_or_default());
                }
            }
            injured = !d.injuries.is_empty();
            banned = !d.bans.is_empty();
            if let Some(ref loan) = d.loan {
                if loan.club_uid == Some(club_uid) && loan.parent_uid != Some(club_uid) {
                    on_loan_from = loan.parent_uid.map(i64::from);
                } else if loan.parent_uid == Some(club_uid) && loan.club_uid != Some(club_uid) {
                    is_loaned_out = true;
                }
            }
        }

        let ca = i16::try_from(pl.current_ability).unwrap_or(1).clamp(1, 200);
        let pa = pl.potential_ability.clamp(1, 200);

        club_players.push(PlayerPayload {
            uid: i64::from(pl.uid),
            name: pl.name.clone(),
            full_name: pl.full_name.clone().unwrap_or_default(),
            nationality: pl.nation.clone().unwrap_or_default(),
            club_uid: i64::from(club_uid),
            on_loan_from,
            is_loaned_out,
            age: i16::try_from(pl.age.unwrap_or(0)).unwrap_or(0),
            ca,
            pa,
            ratings: map_position_ratings(&pl.position_ratings),
            attributes: attrs,
            personality: pers,
            contract: contract_map,
            contract_ends,
            value_gbp: i64::from(pl.transfer_value.unwrap_or(-1)),
            wage_gbp,
            injured,
            banned,
            made_by_game: pl.made_by_game.unwrap_or(false),
        });
    }

    // Club staff
    let mut club_staff = Vec::new();
    for st in all_staff.iter().filter(|s| s.club_uid == Some(club_uid)) {
        let code = st.job.unwrap_or(0);
        club_staff.push(StaffPayload {
            uid: i64::from(st.uid),
            name: st.name.clone(),
            job_code: i32::from(code),
            job: job_name(code).unwrap_or("").to_owned(),
            human_manager: st.is_human,
            ca: i16::try_from(st.current_ability).unwrap_or(0),
            pa: st.potential_ability,
            attributes: BTreeMap::new(),
            contract: BTreeMap::new(),
        });
    }

    // Club tactics & selections via upstream `club_tactics`
    let player_index = PlayerIndex::new(all_players.clone());
    let mut tactics_out = Vec::new();
    let mut selections_out = Vec::new();
    if let Ok(found_tactics) = session.club_tactics(club_summary, &player_index) {
        for (idx, ct) in found_tactics.into_iter().take(3).enumerate() {
            let mut pos_totals: HashMap<String, usize> = HashMap::new();
            for sl in &ct.slots {
                let pos = sl.position.unwrap_or("mc").to_ascii_lowercase();
                *pos_totals.entry(pos).or_insert(0) += 1;
            }
            let mut pos_counts: HashMap<String, usize> = HashMap::new();
            let mut slots = Vec::with_capacity(ct.slots.len());
            let mut xi_uids = Vec::with_capacity(ct.slots.len());
            for sl in &ct.slots {
                let pos = sl.position.unwrap_or("mc").to_ascii_lowercase();
                let count = pos_counts.entry(pos.clone()).or_insert(0);
                *count += 1;
                let total = pos_totals.get(&pos).copied().unwrap_or(1);
                let key = slot_key_for(&pos, *count, total, sl.side);
                slots.push(TacticSlotPayload {
                    key,
                    pos,
                    role_in: sl.in_possession.unwrap_or("").to_owned(),
                    role_out: sl.out_of_possession.unwrap_or("").to_owned(),
                });
                if let Some(p_uid) = sl.player {
                    xi_uids.push(i64::from(p_uid));
                }
            }
            let style_name = ct.style.unwrap_or_else(|| format!("Tactic {}", idx + 1));
            tactics_out.push(TacticPayload {
                idx: idx as i16,
                name: style_name,
                formation: String::new(),
                slots,
            });
            selections_out.push(SelectionPayload {
                tactic_idx: idx as i16,
                xi: xi_uids,
                subs: Vec::new(),
            });
        }
    }

    // Optional slim whole-database slice for crowd PA/growth/transfer insights
    let db_slice = if include_db_slice {
        all_players
            .iter()
            .filter(|p| p.current_ability > 0 && p.potential_ability > 0)
            .map(|p| DbSlicePlayer {
                uid: i64::from(p.uid),
                club_uid: i64::from(p.club_uid.unwrap_or(0)),
                age: i16::try_from(p.age.unwrap_or(0)).unwrap_or(0),
                ca: i16::try_from(p.current_ability).unwrap_or(1).clamp(1, 200),
                pa: p.potential_ability.clamp(1, 200),
                value_gbp: i64::from(p.transfer_value.unwrap_or(-1)),
                best_pos: p.positions.first().copied().unwrap_or("").to_owned(),
                nation: p.nation.clone().unwrap_or_default(),
                made_by_game: p.made_by_game.unwrap_or(false),
            })
            .collect()
    } else {
        Vec::new()
    };

    Ok(SnapshotPayload {
        header: Header {
            schema_version: CURRENT_SCHEMA_VERSION,
            agent_version: AGENT_VERSION.to_owned(),
            game_build: build_label(session),
            storefront,
            db_version: "2700".to_owned(),
            save_fingerprint: fingerprint,
            saves_loaded: session.loads().unwrap_or(0),
            game_date: iso_date(game_date),
            manager_name: primary.name.clone(),
            health,
            running_editors: detect_running_editors(),
        },
        club: club_payload,
        players: club_players,
        staff: club_staff,
        tactics: tactics_out,
        selections: selections_out,
        db_slice,
    })
}

fn slot_key_for(pos: &str, occurrence: usize, total: usize, side: Option<fmlibre_core::Side>) -> String {
    let base = match pos {
        "dl" => "LB",
        "dr" => "RB",
        "dc" => "CB",
        other => {
            let upper = other.to_ascii_uppercase();
            if total == 1 {
                return upper;
            }
            if matches!(pos, "dm" | "mc" | "amc" | "st") {
                return match side {
                    Some(fmlibre_core::Side::Left) => format!("{upper}-L"),
                    Some(fmlibre_core::Side::Right) => format!("{upper}-R"),
                    None if total == 2 && occurrence == 1 => format!("{upper}-L"),
                    None if total == 2 && occurrence == 2 => format!("{upper}-R"),
                    None if occurrence == 1 => upper,
                    None => format!("{upper}-{occurrence}"),
                };
            }
            return if occurrence == 1 { upper } else { format!("{upper}-{occurrence}") };
        }
    };
    if base == "CB" {
        if total == 1 {
            return "CB".into();
        }
        return match side {
            Some(fmlibre_core::Side::Left) => "CB-L".into(),
            Some(fmlibre_core::Side::Right) => "CB-R".into(),
            None if occurrence == 1 => "CB-L".into(),
            None if occurrence == 2 => "CB-R".into(),
            None => format!("CB-{occurrence}"),
        };
    }
    base.to_owned()
}

fn storefront_slug(s: Storefront) -> &'static str {
    match s {
        Storefront::GamePass => "gamepass",
        Storefront::Steam => "steam",
        Storefront::Epic => "epic",
        Storefront::Unknown => "unknown",
    }
}

fn build_label(session: &Session) -> String {
    session
        .game
        .steam_build
        .clone()
        .or_else(|| session.game.package_version.clone())
        .or_else(|| session.profile.as_ref().map(|p| p.name.clone()))
        .unwrap_or_else(|| "unknown".into())
}

fn iso_date(d: FmDate) -> String {
    format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)
}
