# Engineering Decisions & The Standing Check-and-Balance

## The rule (applies to every change, no exceptions)

Before implementing anything — feature, fix, or refactor — answer three
questions in the commit/PR/to the user, and only then choose the approach:

1. **Is this necessary?** What breaks if we don't do it? If the answer is
   "nothing", the change is decoration — drop it or defer it.
2. **Is this the best way?** Of the plausible approaches, is this the one with
   the best long-term cost/benefit (maintenance, readability, performance,
   migration risk), not merely the easiest today?
3. **Is this the only way?** If alternatives exist, name them, weigh them,
   and record why the chosen one wins. If there truly is only one way, say
   why that is safe.

These three questions are the check-and-balance for all Forgum work. They
exist to prevent two failure modes: implementing things that should not exist,
and locking the project into implementations that force painful restructuring
later. Templates and fast fixes are permitted only after the three questions
have been answered explicitly. Making the project *feature-rich and
future-proof* is a virtue — but only through deliberate, justified design,
never through accumulation.

Corollary for paths: every path forgum reads or writes must be resolvable from
one catalog (`crates/platform/src/paths.rs` + env overrides). No second source
of truth in PowerShell helpers, installers, docs, or comments.

---

## ADR-001: Single-root config home on Windows (2026-12-06)

**Status:** Implemented (ADR-001 unified root in `paths.rs`, PS helpers, and docs). **Decided by:** human owner.

### Context

Windows path resolution was split three ways: config at
`%USERPROFILE%\.config\forgum` (already Unix-style), data (packs, completions,
`thought_state.json`) at `%APPDATA%\Forgum`, logs at
`%LOCALAPPDATA%\Forgum\Logs`, runtime at `%TEMP%\Forgum`. The PowerShell
helpers (`Private/GetConfigPath.ps1`, `Public/forgum.ps1`) still defaulted to
`%APPDATA%\Forgum\config.json`, the pwsh init templates probed a bogus
`$env:APPDATA\.config\forgum` candidate, `candidate_runtime_dirs()` probed
legacy `%LOCALAPPDATA%\Forgum`, docs contradicted each other, and
`docs/FAQ.md` already *promised* a unified `~/.config/forgum` home that the
data path didn't deliver.

### The three questions

1. **Necessary?** Yes. Three different roots for one tool's state is a
   standing bug: users, docs, uninstallers and tests cannot reason about
   "where is my forgum state". The helpers lying about the config location
   actively breaks the PS module.
2. **Best way?** Options were (A) unified single root `~/.config/forgum`
   (config, data, logs, runtime as subdirs), (B) full XDG mirror
   (`.config/.local/share/.cache/.local/state`), (C) native `%APPDATA%`
   everywhere. (A) wins for this project: it matches the already-documented
   promise, the already-correct config location doesn't move, and migration
   surface is smallest (data+logs move, config stays). (B) is cleaner theory
   but forces config moves too and contradicts FAQ. (C) abandons the
   Unix-style method the whole project already uses on Linux/macOS.
3. **Only way?** No — B is viable and more standards-pure; A is chosen for
   continuity with docs and lower risk. If (A)'s single root ever becomes a
   problem, subdividing it is a local change inside `paths.rs` (one resolver),
   which is exactly the future-proofing the rule asks for.

### Decision

- Windows `default_data_dir()` → `<home>\.config\forgum` (same root as config).
- Windows logs → `<root>\logs`; runtime → `<root>\runtime`.
- Legacy probes (`$env:APPDATA\.config\forgum`, `%LOCALAPPDATA%\Forgum`
  runtime candidate) removed.
- **Auto-migration, backup-preserving:** on resolve, merge legacy
  `%APPDATA%\Forgum` (packs/, completions/, thought_state.json) and
  `%LOCALAPPDATA%\Forgum\Logs` into the new root; nothing overwritten when
  target exists, nothing deleted; full pre-migration snapshot kept under
  `<root>\legacy-backup\<timestamp>`; one-shot marker prevents re-runs;
  one summary line printed.
- PS1 helpers (`GetConfigPath.ps1`, `Public/forgum.ps1`,
  `GetDaemonStatePath.ps1`, `uninstall.ps1`) updated to the same root.
- Out of scope: binary location (`%LOCALAPPDATA%\Programs\forgum` / scoop
  shims — PATH concern, not config), other shells' own dirs
  (`%APPDATA%\elvish`, nushell, ion, oil — already correct), terminal-theme
  probes. Linux/macOS paths unchanged.

## ADR-002: Phase 1 DEC 2026 presenter + spin_sleep-style FramePacer (2026-12-07)

**Status:** Implemented behind the `synchronized-update` feature gate
(OFF by default); legacy path remains the default until verified.

### Context

Sync-capable terminals could receive DEC 2026 markers twice (render-state
wrap around the already-synchronizing renderer), resize/full-redraw
prefixes were written and flushed separately from damage, sync support was
re-probed per frame, and the frame governor could replay up to ~30 fixed
120 Hz steps after a stall/idle gap (catch-up burst / spiral of death).

### The three questions

1. **Necessary?** Yes for the stated goal (single-writer DEC 2026 +
   paced 60/120/144/240 Hz presentation): without it frames tear on sync
   terminals and resume bursts after pauses. No-golden impact: the
   presenter payload is byte-identical to plain ANSI plus the two DEC
   markers (test-pinned).
2. **Best way?** Generalize the existing governor into `FramePacer`
   (coarse `sleep_interruptible` + bounded spin tail, clamped dt,
   backlog-drop resync; `LiquidFrameGovernor` kept as a type alias so
   battle/rps/TUI/tests are untouched) and the existing sync-renderer
   pattern into `Dec2026Presenter` (one pre-allocated buffer:
   prefix + `?2026h` + damage + `?2026l`, one `write_all`). Alternatives
   rejected: new `spin_sleep` crate dependency (supply-chain + platform
   surface for behaviour std already provides here); new `SceneConfig`
   field for runtime selection (36-field schema/TUI/config parity churn
   disproportionate for Phase 1 — the pre-existing
   `synchronized-update` feature is the documented gate for exactly
   this); presenter inside `OutputHandle` (platform crate, shared by all
   writers, not engine-frame-scoped).
3. **Only way?** No. A wholesale renderer rewrite or a runtime config
   field are viable Phase 2 options once the presenter is verified
   live; the gated, alias-preserving slice above is the smallest change
   that satisfies the Phase 1 properties while keeping default output
   byte-identical.

### Decision

- `FramePacer` (`engine_core.rs`, alias `LiquidFrameGovernor`): exact
  integer-ns periods for 60/120/144/240 Hz, pure `plan(now)` policy,
  `pace_frame`/`wait` execution, `clamped_dt` (≤ `MAX_FRAME_TIME`),
  `drain_fixed` capped at 8 fixed steps with backlog-drop resync,
  `set_fps` deadline re-anchor. Wired in the SIM runner loop including
  resync on resume and after pause/idle waits; battle/rps inherit it via
  the alias.
- `Dec2026Presenter` (`renderer.rs`): ANSI-only, one contiguous
  pre-allocated frame buffer (64 KiB initial, grows once per larger
  frame size incl. resizes, never per frame in steady state), exactly
  one DEC pair, one write + flush. Selected by `RenderState` only when
  the `synchronized-update` feature is on AND the terminal supports DEC
  2026 AND not tmux AND no graphics backend; otherwise the legacy path
  is used unchanged (known legacy double-wrap retained there until the
  presenter is promoted).
- No new glyph families, no config-schema changes, <100 MB RSS preserved
  (bounded buffers only), no version/commit/tag actions.

### Update (2026-12-08): runtime DECRQM probe supersedes the feature gate

- **Necessary?** Yes (R-5/R-4): the shipped default build could never sync,
  and split-overlay guard writes landed outside the DEC frame, tearing
  split mode. **Best way:** a 100 ms bounded DECRQM probe
  (`CSI ?2026 $p`, Pv 1/2 = supported) in `forgum-platform` — the only
  crate allowed `#[cfg]`/termios — cached once per process, combined with
  multiplexer env evidence (tmux/zellij without passthrough evidence
  blocks) in a pure decision function; guard writes are buffered into the
  presenter prefix. Alternatives rejected: env heuristics alone (stale,
  no multiplexer-version truth) and adding the feature to `default`
  (`--no-default-features` builds would darken; heuristic false positives
  would sync blindly). **Only way?** No — but it is the smallest
  authoritative gate: timeout/garbage/non-tty all fall back silently to
  the byte-identical legacy path, exactly one DEC pair per frame in all
  modes, and the `synchronized-update` feature is retained only as a
  compatibility marker (no longer a gate).
- `forgum doctor` gains a capabilities line: DECRQM probe result,
  presenter auto-enable decision, and graphics-protocol detection.
