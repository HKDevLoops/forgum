# Forgum Manual Test Workflow (durable)

Purpose: automated tests (cargo suites) guard regressions, but only manual
execution finds wrong output, misalignment, lag, and UX defects. This workflow
is the standing procedure — rerun it after any CLI/render/config change, and
after every fix batch (scripts alone are throwaway; this workflow is the asset).

## 0. Ground truth sources (in order)
1. `.planning/graphs/graph.json` (gsd-graphify) — navigation only.
2. `forgum <cmd> --help` output — the contract. Docs that disagree with
   --help are defects (record them).
3. `crates/engine/src/cli.rs` + `options_table.rs` — flag inventory.
4. `docs/TEST_MATRIX.md` — the indexed checklist (53 global flags, 44
   subcommand rows). Every row gets executed or explicitly waived with reason.

## 1. Environment
- Binary: `target/release/forgum.exe` (rebuild: `cargo build --release`).
- No sandbox needed for read-only commands. ONE guard: point `FORGUM_CONFIG`
  at a scratch missing file for default-behavior probes so the operator's real
  `~/.config/forgum/config.json` never skews results (the host-config-leak
  pitfall). Config-mutating probes run against scratch config files only.
- Capture: exit code, stdout first lines, stderr verbatim on failure.
- Timeout 25s per invocation; a hang is a FAIL (lag defect), not a skip.

## 2. Per-item checks (every flag/command)
1. Run it. Record exit code.
2. Output sanity: renders something plausible, no panic/backtrace/garbage,
   no raw escape-sequence leakage into plain output, text aligned (bubble
   borders intact), no interleaving corruption.
3. Help agreement: `--help` text matches actual behavior (wrong defaults,
   phantom flags, missing flags = findings).
4. Error paths: bogus values produce clean errors (non-zero exit, readable
   message, no panic).

## 3. Animation / lag checks (visual)
- Effects: walk, float, fly, breathe, sway, glitch, particles, dissolve.
- Capture method: CUA screenshots in Windows Terminal at t≈0s/2s/5s per
  effect (headless fallback: visual_render contact sheet + contact_leg_pose
  unit tests).
- Judge: stance feet planted (no skating), swing lift present, bubble glued
  to head, no scenery bleed-through interiors, no tearing/flicker, movement
  smooth (no visible stalls/jitter), terminal stays responsive (lag).
- Timing probe: `--duration 2 --fps 60` wall-clock must end near 2s (+-20%).

## 4. Config/shell checks
- `config get/set/list` round-trips in a scratch config; invalid keys error
  cleanly; precedence env > CLI > file > default verified by effect.
- `init` for all 15 shells into scratch HOME: marker isolation, guards
  (interactive/TTY/CI/NO_COLOR), no stdin reads, soft uninstall preserves rc.
- completions: generated scripts parse (bash -n / pwsh Parser) where tooling exists.

## 5. Report format (docs/MANUAL_TEST_REPORT.md)
Per batch: PASS/FAIL/ISSUE per item with command + evidence excerpt.
ISSUE = any wrong output, misalignment, lag, help mismatch, panic, hang.
Confirmed bugs become kanban fix-cards; the report is the record, cards are
the fixes. Never edit the report to hide a failure — record, card, fix, retest.

## 6. Kanban tracking
Batches B1–B7 on board `forgum` (docs/TEST_MATRIX.md §C rules). Orchestrator
executes manually; cards complete only with evidence recorded here.
