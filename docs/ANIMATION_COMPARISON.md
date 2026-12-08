# Animation Comparison: v0.0.11 → Current (0.0.15), captured 2026-12-08

Method: each tagged release built (debug) and driven over PTY for 6s
(`--cow cat --effect walk --fps 30`, 100×30); pyte screen reconstruction at
t≈0.5/2.5/4.5s; sheets in `docs/assets/animation-comparison/`. No GUI/CUA
windows were opened (operator screens off-limits). Vision verdicts per sheet
below, with capture caveats noted. Commits between versions that rewrote
animation: 108674e (0.0.12 overhaul), d735c86 + f3e64e7 (pixel engine),
56914a6 (contact-locked walk, this session).

Stream metrics (6s walk): bytes emitted v0.0.11 470K · v0.0.12 415K ·
v0.0.13 425K · v0.0.14 409K · current 368K. DEC-2026 pairs: 0 in all
(presenter is opt-in behind `synchronized-update`, OFF by default — R-5).

## Per-version verdicts

**v0.0.11-beta** — Whole-sprite slide: legs are static sprite blocks that
translate with the body; no independent gait. Face swaps oo→.-. mid-walk.
Bubble drifts right and is mostly gone by 4.5s.

**v0.0.12-beta** — Same slide; leg blocks static. Bubble truncates mid-word
frame 2 ("The cow tha") — worse than a clean clip.

**v0.0.13-beta** — Same slide; bubble truncates; orphaned `*`/`.-.` artifacts
(bubble tail + blink eyes) float above the sprite in frames 2–3.

**v0.0.14-beta** — **Only version with visible leg cycling** (vertical →
diagonal stride → vertical across frames). Bubble still drifts off-edge.

**current 0.0.15** — Legs read as a static `(- -)` paw row translating with
the body (no visible stride in snapshots); frame 2 shows head/body
disjoint (consistent with a mid-redraw capture while sync output is off);
frame 3 mostly exited viewport. Contact-locked articulation exists in code
(unit-proven) but glyph swaps are subtle at viewport scale.

## Cross-version defects (all versions)

1. **Bubble exits viewport**: bubble follows the mascot rightward and clips/
   truncates at the edge instead of clamping inside the screen. Present
   since v0.0.11, never fixed. Fix: clamp bubble origin so its box stays
   fully on-screen (flip side near right edge).
2. **Mid-frame tearing visibility**: snapshots catch partial redraws in every
   version (presenter OFF). DEC-2026 probe-and-enable (research card
   t_db25d2b5) is the fix.

## Regression candidate (current only)

**Leg articulation visibility**: v0.0.14's coarse leg swaps read clearly;
current leg glyphs change subtly (contact solver stages + subpixel shading)
and the ground row dominates, so at normal viewing size the gait reads as
static. Needs dense-sample verification (0.1s snapshots over one stride)
and, if confirmed, stronger glyph contrast/amplitude in the default path.

## Verdict

Current animation is *not* a rewrite-level regression — the walk model
improved (contact-locked stance is textbook-correct), but two presentation
defects make it feel worse than v0.0.14: invisible leg work at a glance,
and the always-present bubble-exit + tearing (sync off). Fixes:
probe-enable presenter (t_db25d2b5), bubble clamping, leg-visibility pass.
