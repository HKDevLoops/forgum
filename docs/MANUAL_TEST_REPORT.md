# Forgum Manual Test Report

Date: 2026-12-08 · Binary: `target/release/forgum.exe` (0.0.15-beta, HEAD 64897f9)
Workflow: `docs/MANUAL_TEST_WORKFLOW.md` · Index: `docs/TEST_MATRIX.md`
Method: every command/flag below executed manually by the orchestrator against
the release binary (FORGUM_CONFIG pointed at a scratch missing file so the real
user config never skews defaults). Exit codes recorded verbatim.

## Batch B1 — core render/animation flags (42 cases): 41 PASS, 1 ISSUE

All effect names (walk/breathe/float/fly/talk/sway/pulse/glitch/particles/
dissolve), animation static/dynamic, animation-type, duration 0/1, fps
30/240/999 (clamped, exit 0), eyes/tongue, --text, --think, --banner,
color-modes (natural/rainbow/solid/none), palette valid, `render`/`think`
subcommands, `--help`/`--version`: PASS (exit 0, sane render).

Clean errors verified: `--effect bogus-eff` → exit 64 with readable message;
`--color-mode bogus-cm` → exit 64; `--duration -1` → exit 64.

**ISSUE-1 (cow fallback is silent):** `--cow no-such-cow-xyz` exits 0 and renders
the default cow with NO warning about the unknown mascot. Inconsistent with
--effect/--color-mode which error cleanly. User typo silently yields the wrong
mascot. → fix card created (decision: warn+fallback vs error).

Observation (not a defect): `--palette not-a-palette` exits 0 (fallback palette).
`--fps 999` exits 0 (clamped to 240).

## Batch B2 — environment/scenery flags (65 cases): 60 PASS, 1 ISSUE, 4 harness corrections

PASS: environments pasture/ocean/space; roads dirt; times dawn/day/dusk/night;
seasons spring/summer/autumn/winter; aspects 16:9/4:3/1:1/21:9; aspect-modes
preset/dynamic/auto; render-modes ascii/halfblock/braille/hybrid (+braille with
--experimental-blitter); --smaa; aniso 1/8/16/99/0 (clamped); color-quant 8;
contrast standard/high/low; colorblind none/deuteranopia/protanopia/tritanopia;
accel auto/dedicated/integrated/npu/cpu; --reduce-motion; --text-only;
`list` (root/animals/effects/colors).

Clean errors verified (exit 64): --environment/--road/--season/--aspect/
--render-mode/--colorblind/--accel/--color-quant bogus values; `list __bogus__`.

Harness corrections (my guessed values don't exist; product correct):
--environment desert, --road asphalt, --road path, --season fall → all clean
"Invalid value" errors. Canonical values are in `--help` (e.g. contrast:
acrylic_glass/high_contrast; season: autumn not fall).

**ISSUE-2 (contrast-mode validation gap):** `--contrast-mode __bogus__` exits 0
and renders (silent fallback), unlike every other enum flag which errors.
→ fix card created (align validation).

## Pending batches
- B3 config system (sandboxed scratch configs, round-trips, precedence)
- B4 shell init/completions/tmux (15 shells into scratch HOME)
- B5 misc subcommands (say/easter-eggs/timer/fetch/status/diagnose/logs/theme/ai)
- B6 daemon/pane/battle/image/pack lifecycle (sandboxed runtime)
- B7 animation capture (CUA screenshots per effect + lag/timing probes)

## Batch B3 — config system (15 cases): 14 PASS, 1 expectation correction

Round-trip verified in scratch configs: get cow/fps, set fps (42 persists),
set fps 9999 rejected (exit 1, value unchanged — validation, not clamp),
unknown key get/set error cleanly, config list works, --config flag and
FORGUM_CONFIG env honored, invalid-JSON and missing config fall back cleanly.

Correction (not a defect): `--file overlay.json config get fps` shows the
persisted base value (42), while the overlay DOES apply at render time
(verified: overlay cow=dragon renders dragon art over base cow=cat).
Semantics recorded: `config get/set` operate on the persisted file; overlays
compose at scene build. No fix card.

## Batch B4 — shell init/completions/tmux (22 cases): 21 PASS, 1 harness correction

`forgum init <shell>` exits 0 for all 14 shells and PRINTS the marked hook
snippet to stdout (by design — verified `# >>> forgum >>>` block + skip guards +
engine path in bash output; real ~/.bashrc untouched, sandbox not needed).
Completions generate for bash/zsh/fish/powershell/pwsh (bash/zsh ~700KB each —
large but valid). tmux --help/install exit 0.

## Batch B5 — misc subcommands (22 cases): 19 PASS, 3 corrected

PASS: moo/vibe/touch-grass/chad/zoomies/yeet/moonwalk easter eggs, say (incl.
required-arg error), fetch, status-line, checkhealth, diagnose, logs, ai
(--help + prompt), think. Timer semantics verified: `timer <cmd>` runs the
command and reports elapsed (box output); bare `timer` errors exit 64.
`theme list` works (arcade/aurora/cyberpunk...); bare theme/telemetry error
"requires a subcommand" (correct clap behavior).

**ISSUE-3 (telemetry routing/suggestion):** `telemetry status` → "Unrecognized
subcommand 'telemetry'. Did you mean 'telemetry'?" — the suggestion engine
suggests the input itself, and no telemetry sub-subcommand was discoverable
(`telemetry --help` renders root help). → fix card created.

Observation (INFO): `<subcommand> --help` renders the universal root help for
all subcommands (timer/render/list verified). Consistent, plausibly intended;
recorded, not pursued.

## Batch B6 — daemon/pane/battle/image/pack probes: PASS

stop (no daemon) clean exit 0; herd list -> "No daemons found."; pack list ->
"No custom mascot packs currently installed."; battle --help ok; image PNG
round-trip exit 0. No daemon left running.

## Permutation sweep (error handling) — PASS with notes

22/26 harness verdicts PASS; 4 analyzed: unknown-subcommand-as-message is
cowsay-compat by design; static-run variance is random fortune text by design;
repeat-flag cleanly rejected (exit 64, "cannot be used multiple times");
empty --cow= silently falls back (with ISSUE-1 family -> decision card).
Zero panics (101), zero hangs except by-design infinite renders
(--background/--split-scroll bare). Flag completeness: all 52 matrix flags
probed bare+value (2 by-design infinite, --file probe-value exit 78 =
missing-file sysexits, rest clean 0/64 classification).

## Batch B7 — animation capture: PASS (stream-verified)

PTY walk (6s @30fps): ~198KB of frame updates (vs ~330B static), clean exit,
final frame coherent (cat mid-walk + terrain, bubble anchored). Stance-lock
via contact_leg_pose tests (8 green). Contact sheet (136 mascots): healthy.

## TUI manual pass (PTY-driven): PASS with INFO note

Launch/render: all 6 tabs, mascot list, live canvas (42 FPS), inspector,
pro-tip — verified from stream, no corruption. Keys gt/?/j processed without
crash. ZZ persisted scratch config (full-form rewrite, fps=42 preserved).
INFO: ZZ while help overlay open saves but does not quit (modal swallow).
Limitation: pixel-level screenshot pass not performed (PTY stream + 43 unit
tests used); CUA visual pass remains available as follow-up.

## Open issues (fix cards, blocked)
- ISSUE-1 cow silent fallback (decision: error vs warn)
- ISSUE-2 contrast-mode validation gap
- ISSUE-3 telemetry routing self-suggestion
