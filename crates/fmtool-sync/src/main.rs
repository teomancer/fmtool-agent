use std::thread;
use std::time::Duration;

use anyhow::Result;
use clap::{Parser, Subcommand};

use fmtool_sync::reader::{attach_readonly, extract_snapshot, inspect_status};
use fmtool_sync::{AgentConfig, pair_device, upload_snapshot};

#[derive(Parser)]
#[command(
    name = "fmtool-sync",
    version,
    about = "Read-only FM27 save sync agent (GPL-3.0-or-later, derived from FMLibreEditor)"
)]
struct Cli {
    /// Optional PID if multiple FM27 instances are running
    #[arg(long)]
    pid: Option<u32>,

    #[command(subcommand)]
    cmd: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Pair this computer with your FMTool account using a short pairing code
    Pair {
        #[arg(long, default_value = "http://localhost:8080")]
        server: String,
        #[arg(long)]
        code: String,
        #[arg(long, default_value = "My FM PC")]
        name: String,
    },
    /// Inspect the running FM27 process and health checks (read-only, no upload)
    Status,
    /// Extract one snapshot from the running save and upload it
    SyncOnce {
        /// Skip uploading the slim whole-database slice for crowd insights
        #[arg(long)]
        no_crowd: bool,
    },
    /// Poll the running save and auto-sync whenever the in-game date advances
    Watch {
        #[arg(long, default_value_t = 7)]
        interval_days: i64,
        #[arg(long, default_value_t = 5)]
        poll_secs: u64,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Command::Pair { server, code, name } => {
            let cfg = pair_device(&server, &code, &name)?;
            println!("Paired device {} with {}", cfg.device_id, cfg.server_url);
        }
        Command::Status => {
            let status = inspect_status(cli.pid);
            println!("{}", serde_json::to_string_pretty(&status)?);
        }
        Command::SyncOnce { no_crowd } => {
            let cfg = AgentConfig::load()?;
            let session = attach_readonly(cli.pid)?;
            let include_crowd = cfg.share_crowd_slice && !no_crowd;
            let payload = extract_snapshot(&session, include_crowd)?;
            let resp = upload_snapshot(&cfg, &payload)?;
            println!(
                "Synced {} ({}) -> save {} snapshot #{} [{}]",
                payload.club.name, payload.header.game_date, resp.save_id, resp.snapshot_id, resp.status
            );
        }
        Command::Watch { interval_days, poll_secs } => {
            let cfg = AgentConfig::load()?;
            let mut last_date: Option<i64> = None;
            println!("Watching FM27 (read-only, syncing every {interval_days} in-game days)...");
            loop {
                match attach_readonly(cli.pid) {
                    Ok(session) => {
                        if let Some(d) = session.game_date() {
                            let num = d.to_number();
                            let should_sync = match last_date {
                                None => true,
                                Some(prev) => (num - prev).abs() >= interval_days || session.save_changed(),
                            };
                            if should_sync {
                                match extract_snapshot(&session, cfg.share_crowd_slice)
                                    .and_then(|p| upload_snapshot(&cfg, &p).map(|r| (p, r)))
                                {
                                    Ok((p, r)) => {
                                        println!(
                                            "[{}] synced {} -> snapshot #{}",
                                            p.header.game_date, p.club.name, r.snapshot_id
                                        );
                                        last_date = Some(num);
                                    }
                                    Err(err) => eprintln!("sync skipped: {err:#}"),
                                }
                            }
                        }
                    }
                    Err(err) => {
                        eprintln!("waiting for FM27: {err}");
                        last_date = None;
                    }
                }
                thread::sleep(Duration::from_secs(poll_secs));
            }
        }
    }
    Ok(())
}
