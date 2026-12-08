# Deep Research: Improving Forgum's Animation, Split-Scroll View, and Settings

Date: 2026-12-08 · Depth: Thorough (8 search angles, primary specs scraped)
Scope: terminal animation rendering, DEC-2026 synchronized output, graphics
protocols, DECSTBM split-scroll, frame pacing, procedural locomotion, TUI
rendering models — mapped to Forgum (contact-locked walk, Dec2026Presenter,
FramePacer, split modes, kitty planes, 15-shell hooks).

## Executive Summary

Modern terminal rendering has converged on three ideas Forgum already
partly implements: (1) **atomic frames** — bracket output with DEC Mode 2026
so the terminal presents one complete frame (no tearing), with runtime
feature detection via DECRQM; (2) **time-driven rendering** — compute state
from elapsed time at a target frame rate instead of step-and-sleep, with
diffed buffer updates (ratatui/Textual practice); (3) **capability-gated
graphics** — kitty graphics protocol where supported, half-block TrueColor
everywhere else, never assumed. Forgum's contact-locked locomotion matches
the textbook procedural-walk model (planted foot cancels body translation in
world space). The main gaps found are not missing features but **reachability**:
the DEC-2026 presenter ships OFF-by-default behind a compile-time feature
(R-5 residual), the split overlay writes outside the synchronized frame
(R-4), and there is no runtime capability probe (doctor/DECRQM), so users
can't tell why sync isn't engaging. DECSTBM split-scroll is near-universally
supported (incl. tmux/zellij) and Forgum's margin approach is sound; the
highest-value next steps are probe-and-enable for sync, frame-internal
overlay writes, and a capability line in `forgum doctor`.

## Key Findings

1. **DEC Mode 2026 is the standardized tear-free mechanism**: `CSI ?2026h/l`
   brackets a frame; the terminal buffers and presents atomically, with a
   ~1s safety timeout that flushes partial output. Detection is standardized
   via DECRQM (`CSI ?2026 $p` → 0 unsupported, 1 set=supported, 2 reset=
   supported). Support: kitty, WezTerm, Ghostty, iTerm2, Windows Terminal,
   foot, Konsole, mintty, contour, xterm.js; Alacritty acknowledges as no-op;
   tmux added after 3.6a; Zellij v0.40+. Nesting exists in some impls —
   applications should still emit exactly one pair per frame. [1][2]
2. **Fast terminals tear without sync**: Ghostty docs state tearing on fast
   terminals is usually the *program's* fault (redrawing too fast without
   synchronized output); the fix is implementing Mode 2026, not terminal
   throttling. [3]
3. **DECSTBM (CSI r) is universal and sufficient for split views**: defines
   top/bottom scrolling margins; scrolling (IND/RI/SU/SD/LF at margin, IL/DL)
   is confined, CUP unaffected unless DECOM origin mode is set. Documented
   common uses are exactly Forgum's split mode: status bars outside the
   region and multiple independent scrolling areas by switching margins.
   Support includes Alacritty, Ghostty, kitty, WezTerm, Windows Terminal,
   xterm ≥406, tmux ≥1.6, Zellij. [4]
4. **Kitty graphics is the modern pixel path; sixel is legacy**: the kitty
   protocol was designed so terminals never parse image formats, graphics
   blend above/below text with alpha, scroll with text (margin-clipped),
   and optimize local transport. It even has terminal-side animation keys
   (frame delay `z`, loop count `v`, play/stop `s`). Ghostty's maintainer
   rejected sixel: unspecified edge cases, poor libsixel fit, and the
   re-encode-on-clip cost over SSH. [5][6]
5. **Multiplexers are the weak link for graphics protocols**: tmux does not
   natively support kitty graphics (icat/passthrough workarounds; tmux 3.3+
   `allow-passthrough` exists but nested sessions need nested passthrough
   sequences); Zellij lacks passthrough today. Sixel support in tmux needs
   `--enable-sixel` builds and still misplaces images after scroll because
   tmux's cell buffer isn't pixel-aware. [6][7]
6. **Time-as-input beats step-and-sleep**: ratatui's maintainer recommends
   treating time as the input ("given it's 16ms later, what should I render
   now") at a fixed target rate, letting buffer-diffing write only changed
   cells — equivalent in cost to manual cursor moves, smoother, and more
   responsive. Per-cell RGB at 10k cells/frame caps around ~3fps in their
   test — a complexity ceiling to respect. Textual's lessons converge:
   single-write output + synchronized protocol. [8]
7. **Planted-foot locomotion is the textbook model Forgum uses**: in
   procedural walk, the stance foot's world position is held fixed while the
   body translates over it (contact keyframe), then the passing/swing phase
   carries it forward; foot-slide defects come precisely from breaking the
   planted phase. Forgum's `contact_leg_pose` implements exactly this
   (stance: relative_x cancels body vx; swing: cosine return + lift). [9][10]
8. **Forgum-specific residuals from the Dec-2026 review** (verified in
   `01-REVIEW.md` addendum): R-4 overlay guard writes outside the DEC frame;
   R-5 presenter unreachable in shipped builds (feature OFF by default, no
   runtime probe); R-6 `--aniso` is process-global (documented limit);
   R-8 aspect preset is mountain-only. [11]

## Detailed Analysis

### Atomic frames (DEC 2026) — Forgum status: implemented, unreachable by default
The presenter exists (`Dec2026Presenter`, one pre-allocated buffer, one
`?2026h/l` pair, one write) — textbook-correct per finding 1. Two gaps:
(a) enablement is compile-time (`synchronized-update` feature, OFF default),
so most shipped builds never sync (R-5); (b) the split overlay guard writes
outside the bracketed frame (R-4), reintroducing partial updates in split
mode. The standardized fix path is detection-driven enablement: query
DECRQM at startup (values 1/2 = supported), enable the presenter when the
terminal (and any multiplexer passthrough) supports it, keep legacy path
otherwise. This is less code than maintaining feature flags per build and
matches how kitty/ghostty/iterm2 expect apps to behave (finding 2).

### Split-scroll (DECSTBM) — Forgum status: sound, sharpen edges
DECSTBM support is effectively universal (finding 3), including Windows
Terminal and every relevant multiplexer — Forgum's margin-reservation split
mode rests on solid ground. Improvements worth doing: (i) respect DECOM
when querying home position inside margins; (ii) clip margin-crossing
content the way kitty graphics clips at margins (finding 4) — audit the
split renderer for writes outside Pt..Pb; (iii) document the tmux/Zellij
passthrough caveat in split mode where graphics are involved.

### Frame pacing — Forgum status: aligned with best practice
FramePacer (coarse sleep + spin tail, clamped dt, resync-on-stall) matches
finding 6's time-as-input model. Remaining polish: at very low effective
fps the step-drop clamp (already fixed in review) should also surface a
one-time diagnostic in `forgum doctor` (measured frame time vs target), so
"lag" complaints become measurable instead of anecdotal.

### Graphics protocols — Forgum status: half-block primary is right
Evidence favors: keep half-block TrueColor as the universal path (works
everywhere, zero protocol risk, preserves ASCII identity — a Forgum
mandate). Kitty graphics (already present as planes in `kitty.rs`) should
stay capability-gated behind runtime probing + multiplexer passthrough
detection (finding 5), never assumed; sixel should not be added (finding 4:
re-encode costs, multiplexer gaps, Ghostty-class terminals rejecting it).
Terminal-side kitty animation (frame-delay keys) is attractive for image
playback but irrelevant to ASCII mascots — skip.

### Locomotion — Forgum status: textbook-correct, one refinement available
Contact-locked stance (finding 7) is implemented and unit-proven. The
classic refinement not yet present: per-limb phase offsets already exist
(0/2/4/6 offsets); adding a subtle vertical body-bob phase-locked to the
passing pose (body rises as the planted leg passes under it) would deepen
the illusion cheaply — measurable via the existing kinematics tests.

### Settings surface — gaps worth closing
- No runtime capability report: `forgum doctor` should print terminal
  sync support (DECRQM), graphics protocol support, DECSTBM presence.
- `--aniso` process-global (R-6): document in `--help` that it is
  process-wide; per-scene isolation is a larger refactor — defer.
- Presenter opt-in: replace/augment the compile-time feature with the
  runtime probe (above), keeping `--experimental-blitter`-style quarantine
  for graphics paths.

## Contrarian Views And Risks

- **Sync is not free**: DEC-2026 buffering can add up to the terminal's
  safety timeout (~1s) of latency if an app dies mid-frame; always emit the
  end marker (Forgum's presenter does, incl. error paths — verify on panic
  paths). On SSH, frame bytes scale with fps×area — high fps over slow links
  hurts more than tearing does.
- **Graphics protocols dilute identity**: pixel imagery inside an ASCII
  mascot engine fights the project's authentic-ASCII mandate; capability
  probes must default OFF, ASCII always available.
- **Multiplexer reality**: tmux/Zellij passthrough gaps (finding 5) mean
  graphics features silently vanish in common setups — detect and degrade,
  never fail noisily.
- **Over-animation risk**: more fps/motion ≠ better; restrained, planted,
  readable motion (current direction) beats spectacle for a prompt-adjacent
  tool. Accessibility (reduce-motion) must keep winning over effects.

## Open Questions

- Does Windows Terminal's DECSTBM + Mode 2026 interaction (margins × sync
  buffering) need split-mode-specific testing on WT specifically?
- Should the presenter probe use DECRQM (round-trip, can block on dead
  terminals) or env-based heuristics (TERM_PROGRAM) with a short timeout?
- Kitty unicode-placeholder images vs half-blocks for the `image` subcommand:
  worth a capability-gated quality upgrade, or scope-creep?

## Sources

1. vtdn.dev — Synchronized output (Mode 2026): spec, timeout, support matrix. https://vtdn.dev/docs/decset/mode2026-sync-output
2. contour-terminal/vt-extensions — Synchronized Output spec (DECRQM detection values). https://github.com/christianparpart/d8a62cc1ab659194337d73e399004036 (via gist mirror)
3. Ghostty docs — Synchronized Output help (tearing is the program's bug). https://ghostty.org/docs/help/synchronized-output
4. vtdn.dev — DECSTBM: syntax, semantics, split-view uses, support table. https://vtdn.dev/docs/csi/decstbm
5. kitty — Terminal graphics protocol spec (design goals, animation keys, margin clipping). https://sw.kovidgoyal.net/kitty/graphics-protocol/
6. ghostty-org/ghostty discussion #2496 — sixel rejection rationale, kitty advocacy, multiplexer passthrough debate. https://github.com/ghostty-org/ghostty/discussions/2496
7. kovidgoyal/kitty discussion #8400 — tmux graphics limitations, passthrough workarounds. https://github.com/kovidgoyal/kitty/discussions/8400
8. ratatui discussion #579 — time-as-input rendering, buffer diffing, perf ceilings (maintainer). https://github.com/ratatui/ratatui/discussions/579
9. Little Polygon — Procedural Animation: Locomotion (contact keyframe, world-space foot planting). https://blog.littlepolygon.com/posts/loco1/
10. RebusFarm — Walk Cycle Fundamentals (planted-phase stillness prevents sliding). https://rebusfarm.net/blog/walking-animation-fundamentals-how-to-create-natural-character-movement
11. Forgum — .planning/phases/01-pixel-level-animation/01-REVIEW.md (R-4/R-5/R-6/R-8 residuals, verification addendum 2026-12-08).

## Rerun Inputs
workflow: firecrawl-deep-research
topic: Improve Forgum animation, split-scroll view, and settings (terminal rendering research)
depth: thorough (assumed; user specified fast+complete)
output: markdown (this file: docs/RESEARCH_ANIMATION.md)
