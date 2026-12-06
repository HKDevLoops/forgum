# Forgum × Hermes Agent Setup (profiles, kanban board, model routing)

Project-specific Hermes Agent setup. The global `default` profile and other
projects are untouched; everything Forgum lives in a dedicated profile family
and a dedicated kanban board.

## Profiles (all NVIDIA NIM provider — no OpenRouter / no other providers)

| Profile | Model (artificialanalysis.ai) | Role |
|---|---|---|
| `forgum` | `thinkingmachines/inkling-2-small` | Base/template profile; skills + MCP curation lives here. Not dispatched. |
| `forgum-engine` | `moonshotai/kimi-k3.1-pro` (AA II 47, best open-weights coding) | Rust engine: rendering, animation, DNA/scenery, `crates/engine`, `crates/tui` |
| `forgum-qa` | `thinkingmachines/inkling-2-small` (AA II 31, fast, TB-2.1 81) | Tests, audits, golden render gates, release gates, CWE-150 verification |
| `forgum-platform` | `stepfun-ai/step-5-preview` (AA II 40, TB4.1 44%) | `crates/platform`, shells, installers, package managers, release engineering |
| `forgum-design` | `nvidia/nemotron-3.5-super-vl-120b-a12b` (fast vision, cheap) | Visual review: TUI/capture frames, walk-cycle sign-off |
| `forgum-mech` | `minimaxai/minimax-m3.1-flash` (fast, cheap; glm-5.3-flash timed out in probes) | Mechanical chores: docs sync, dep bumps, lint fixes |

Model choice reference: https://artificialanalysis.ai (Intelligence Index v5.0.2,
Terminal-Bench, FrontierCode). The orchestrator (interactive chat) stays on the
operator-chosen default model; workers are pinned per task via `--model/--provider`.

## Skills kept (all profiles)

`rust-best-practices`, `rust-debugging`, `rust-profiling`, full `gsd-*` suite
(incl. `gsd-graphify`), `hermes-agent`, `opencode`, `codebase-inspection`,
`github`, `requesting-code-review`, `simplify-code`, `spike`,
`systematic-debugging`, `test-driven-development`, `devops/sdlc-review`.
Everything else (creative/CAD/media/office/social/web scrapers, etc.) was removed
from these profiles only.

## MCP servers (all profiles)

`memory`, `codebase-memory`, `playwright`, `cua`, `cua-driver`,
`open-computer-use` (installed via `npm i -g open-computer-use`, invoked as
`node <pkg>/bin/open-computer-use mcp`).

Not enabled (intentionally): artcraft/filmcraft/anicraft (video), cadcraft/
solidcraft/solidworks (CAD), kicad (electronics), rea, security-mcp, qdrant,
caveman — none are needed for this repo. EGM MCP: not found in the Hermes MCP
catalog or public registries — skipped; revisit if the vendor name is provided.

## Kanban board `forgum`

Tasks are created on board `forgum` (`hermes kanban boards switch forgum` to
activate) with a single shared workspace `Z:/Projects/Forgum` and explicit
per-task `--model/--provider` overrides. Seed tasks are created **blocked**;
unblock with `hermes kanban unblock <id>` (or `kanban_unblock`) when ready to
dispatch. Dispatch spawns the assigned profile; dependencies auto-promote.

Dependency chain:
T1 render-mode wiring → T2 broken/dead params → T3 DEC2026 presenter (goal)
→ T6 release-gate dry run → T8 docs sync
T3 → T7 visual review; T2 → T4 CWE-150; T5 shell audit is independent.

Rules for workers: no version bumps, no tags, no push; verify with cargo; stay
inside card scope; report blockers on the card.
