# Forgum Workflow: Hermes Profiles, Kanban, Model Routing

**Scope:** Forgum only (`Z:/Projects/Forgum`). **Status:** current as of
2026-12-07 — this is the workflow *for now*; update it in the same change that
alters any of it. The global `default` profile and other projects are untouched.

## Control flow (who decides, who executes)

- **Human decides in the orchestrator chat.** Anything that needs human input
  (one-way-door choices, path migrations, releases) is asked in the main
  session — never buried in a worker run.
- **Orchestrator (main chat session)** creates kanban cards, links
  dependencies, releases them one chain-link at a time, verifies results
  hands-on, records routing-ledger entries, and is the only committer.
- **Workers (forgum-* profiles)** execute exactly their card scope in the
  shared repo tree. They never commit, tag, bump versions, or push.

## The standing check-and-balance (mandatory, AGENTS.md §5)

Before implementing anything, answer three questions out loud: **necessary? /
best way? / only way?** Feature-rich and future-proof only via deliberate
design. Decisions are recorded in `docs/ENGINEERING_DECISIONS.md` (ADR-001 =
Windows single-root paths). One-way doors (paths, config formats, public CLI):
ask the human with concrete options *before* coding.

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

**Naming (project-centric, mandatory):** every card title is
`FORGUM/<area>: <imperative title>` with area ∈ {anim, render, engine,
paths, platform, shell, config, cli, tui, nature, security, docs, qa,
release, workflow}. Applied board-wide 2026-12-08 (34 cards).

Dependency chain:
T1 render-mode wiring → T2 broken/dead params → T3 DEC2026 presenter (goal)
→ T6 release-gate dry run → T8 docs sync
T3 → T7 visual review; T2 → T4 CWE-150; T5 shell audit is independent.

**Parent/child links are mandatory** — every card links its dependencies so no
reference is forgotten; independent roots may legitimately have no parent.
Release one chain-link at a time (`hermes kanban unblock <id>`); children
auto-promote when parents complete. Workers share one tree — never release two
cards that touch the same files concurrently. Auto-decompose is on; the
orchestrator archives any shadow duplicates it spawns and keeps the board
truthful. GUI: http://127.0.0.1:9119/kanban (dashboard must be running).

Paths chain (ADR-001): PS1 helpers → paths.rs unification +
`migrate_legacy_dirs()` → QA gate (sandboxed dry-run; **never against the real
profile without human go-ahead**) and docs alignment → master docs sync.

Rules for workers: no version bumps, no tags, no push; verify with cargo; stay
inside card scope; report blockers on the card.

## Advanced-delegation model routing (every agent)

Plugin `advanced-delegation` enabled in `forgum` + all workers + `default`.
Ladder (cheapest → strongest, `delegation.backends.model_map`):

1. `fast` — minimax-m3.1-flash: fully-specified verifiable work (docs, string fixes)
2. `standard` — inkling-2-small: specified fixes, verification with tests
3. `mid` — step-5-preview: platform/packaging implementation slices
4. `deep` — kimi-k3.1-pro: cross-module work, hard debugging, final review

Skill `advanced-delegation:model-routing` procedure applies: sync ladder,
table with owned files + acceptance checks, dispatch by route, **parent
verifies with real tests** (child "done" is never a pass), one ledger row per
attempt, failures escalated by cause (`model`→stronger route; `spec`/`context`
→ fix brief; `env`/`flaky` → fix/retry). Parallel tasks never edit the same
file; parent commits, children never do.

## Skills & MCPs (Forgum profiles only)

Skills: rust trio, full `gsd-*` (incl. `gsd-graphify`), `hermes-agent`,
`opencode`, codebase-inspection, github, requesting-code-review, simplify-code,
spike, systematic-debugging, test-driven-development, sdlc-review.
MCPs: memory, codebase-memory, playwright, cua, cua-driver, open-computer-use.
Deliberately not enabled: video/CAD/electronics suites, rea, security-mcp,
qdrant, caveman. EGM MCP: not found in catalog/registries — skipped pending name.

## Verification gates (before "done" is claimable)

- `cargo fmt --all -- --check`; `FORGUM_DATA=Z:/Projects/Forgum/data cargo test -p forgum-engine`
  full suite green (rerun a flaky binary singly before failing it);
  `cargo clippy` clean on touched crates.
- Host-config leak: unit tests must inject an explicit nonexistent `--config`,
  never read `~/.config/forgum/config.json`.
- Report: what changed, real command output, what remains. Never claim success unrun.

## Change policy

This doc + `AGENTS.md` §5 + profile descriptions are the living record. Any
change to profiles, routes, board rules, or gates updates this file in the same
commit. It will evolve — that's expected; keep the delta small and reviewed.

## The Loop (mandatory after every implementation)

1. **Implement** — one slice, owning profile/model (capability-probed).
2. **Manual workflow pass** — `docs/MANUAL_TEST_WORKFLOW.md` always runs after
   implementation (unit tests alone never close a card).
3. **Review agent** — card moves to the Review column; a fresh-context
   Goldfish reviewer (EGM `egm-review-loop`) audits the change; the
   orchestrator (Elephant) verifies each finding against source and fixes
   or contests it with evidence. Rounds repeat until two consecutive clean
   rounds (cap 5); settled findings are not re-opened.
   Local CodeRabbit reviews run via `scripts/review.ps1`
   (`coderabbit review --agent`, scope `uncommitted` by default). The Kilo
   Code fallback (`kilocode run`) is only for **bounded** scopes - a
   full-tree agentic review can run for hours, so never launch it unbounded
   in the background.
4. **Board truth**: workers in flight are always visible in IN PROGRESS;
   Blocked is reserved for needs_input / dependency / capability / transient
   with the kind recorded. Parent/child links on every card.
5. **Status cron** — every 10 min (catch-up at session start) the reporter
   posts board state (agent, model, attempts, code churn) to the session.
   **Completion-triggered too**: after every task completes, the orchestrator
   fires the cron immediately (`cronjob_manage run`) so status is never more
   than one task stale; the cron also maintains the board (promotes
   dependency-ready cards when idle, flags stalls) — see its prompt.

### Question relay (human input loop)

- Any task that needs the operator/user posts its exact question as a card
  comment (prefix `QUESTION:`) and moves to Blocked(kind=needs_input).
  **Every such question is asked in the orchestrator chat via the question
  form — always, never left to sit in cards/inbox.** At each session turn the
  orchestrator checks blocked/needs_input cards and asks here immediately.
- **Inbox is status-only.** The 10-min cron surfaces every needs_input card
  in its inbox report; the operator answers **in chat via the question form**
  (clarify), never by editing cards directly. At each session turn the
  orchestrator checks for needs_input cards and asks here immediately.
- The orchestrator then relays: `hermes kanban comment <id> "OPERATOR
  ANSWER: ..."` and moves the card (unblock/promote). External harness
  sessions (opencode/kilocode) follow the same rule: their questions go to
  the card first; the cron surfaces them here. No silent stalls.
  (Operator-confirmed 2026-12-08: cards-as-mailbox only — no live watching
  of external sessions.)

### Skill routing (invoke when necessary — not all, every time; record invoked
skills in the card description/body when used)

| Stage | Skill(s) |
|---|---|
| Research spike before planning | `/research` (firecrawl-deep-research) |
| Codebase/binary understanding | `/gsd-graphify` (map first), `/rea:reverse-engineer-anything` (binaries/protocols) |
| Design spec for a feature | `/egm-draft`, `/gsd-ai-integration-phase` (AI features) |
| Planning a phase | `/gsd-plan-phase`; routing `/gsd-next`; driver `/gsd-autonomous` |
| Capture/analysis of running software | `/analyse`, `/cua-spaces` (isolated desktop), `/computer-use` (local GUI when user absent-screen is OK) |
| Implementation slices | opencode free models by capability (AA-indexed; hy4-flash/mimo-v2.6-flash quick, tinsel/deepseek proven) or NIM crossterm workers |
| Review | `/egm-review-loop` (Goldfish/Elephant loop) → fixes via `/gsd-audit-fix` |
| Docs contracts | `/egm-bootstrap`, `/egm-drift-report` |
| Deeply technical implementation/debugging | technical skills first: systematic-debugging, test-driven-development, requesting-code-review, hermes-security:* (audit/threat-model/verify-fix), rea:crash-triage + rea:reverse-engineer-anything (binaries/crashes), domain MCPs (kicad-mcp, solidworks-cad) only when the task is genuinely in that domain |
