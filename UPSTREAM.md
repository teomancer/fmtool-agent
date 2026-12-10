# Upstream Tracking (`tozmoz/FMLibreEditor`)

This repository is a thin, **strictly read-only** fork of [FMLibreEditor](https://github.com/tozmoz/FMLibreEditor) (GPL-3.0-or-later), which itself credits [fm-editor](https://github.com/barak14/fm-editor) by barak14 (GPL-3.0).

## Licence & Attribution
- Licence: **GPL-3.0-or-later** (see `LICENSE`).
- Not affiliated with Sports Interactive or SEGA.
- Strictly read-only: offline single-player saves only; never writes game memory, patches game code, or bypasses anti-tamper.

## Fork Boundary (Rule 3: Thin Fork)
- **Upstream base commit:** `a54aa0d` (`v0.5.7`, 10 Dec 2026 — adds FM 27.2.0 profiles including Game Pass `0.9.2667.0` and Steam `27154886` Win/Mac)
- **Upstream crates modified:** **None.** `crates/fmlibre-mem`, `crates/fmlibre-core`, `crates/fmlibre-bridge`, `crates/fmlibre-probe`, `profiles/`, and `app/` are kept unmodified so `git fetch upstream && git merge upstream/main` stays conflict-free on FM27 patch days.
- **Our additions (all GPL-3.0-or-later):**
  - `crates/fmtool-sync/` — strictly read-only snapshot extractor (`Process::open_read` only), health-check gate, `zstd` compressor, pairing & HTTPS upload client, and CLI.
  - `fmtool-app/` — stripped-down Tauri 2 sync tray/window shell calling only `fmtool-sync`.
  - `scripts/check-readonly.sh` & `.github/workflows/fmtool-ci.yml` — CI guard proving zero write APIs are referenced in our code.
