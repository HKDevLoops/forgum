# Mascot Test Workflow (per-mascot manual campaign)

Scope: all 132 mascots in `data/Cows/` + `animations.json` DNA. One kanban
card per mascot on board `forgum` (blocked until its batch runs), epic card
tracks completion. Execution: orchestrator harness (PTY capture + pyte
reconstruction), agents verify sheets per batch.

## Per-mascot procedure
1. Run the DNA base effect (`--cow <name> --effect <base>`, 6s @30fps, PTY
   100×30, FORGUM_CONFIG=scratch-missing). Snapshot frames at 0.5/2.5/4.5s.
2. Record metrics: stream bytes, frame-update style (full redraws vs diffs),
   mascot-vs-background luminance contrast (WCAG ratio from pyte cell attrs).
3. Color harmony: map dominant mascot foreground colors to nearest Pantone
   TCX reference (table below, approximate). Flag: contrast < 3.0 (poor
   legibility), hue clash vs scenery (complementary-on-complementary noise),
   or muddy low-saturation blends. Mascot identity (authentic ASCII) always
   wins over palette strictness — harmony is advisory, never a pass/fail gate
   by itself; legibility (< 3.0) IS a defect.
4. Vision verdict per sheet: gait believable (stance feet planted, swing
   lifts), bubble anchored (never exits/clips mid-word), no scenery
   bleed-through, no tearing/fragmentation, natural feel.
5. Post evidence (sheet path + metrics + verdict) as card comment; complete
   the card. Defects → new fix cards (never fix inside a test card).

## Pantone TCX reference subset (approximate hex — verify at pantone.com before external claims)
Classic Blue 19-4052 #0F4C81 · Living Coral 17-1464 #FA7268 ·
Illuminating 13-0647 #F5DF4D · Greenery 15-0343 #88B04B ·
Ultra Violet 18-3838 #5F4B8B · Radiant Orchid 17-3228 #B565A7 ·
Marsala 18-1438 #955251 · Rose Quartz 13-1520 #F7CAC9 ·
Serenity 15-3919 #93A5CF · Flame Scarlet 17-1564 #D1345B ·
Tangerine Tango 17-1463 #DD4132 · Peach Echo 16-1543 #FFB88A ·
Buttercup 14-0755 #F9D151 · Military Olive 16-0618 #999063 ·
Viva Magenta 18-1750 #BB2649 · Black Onyx 19-3911 #2B2B2B ·
Cloud Dancer 11-0601 #F2EDE4 (near-white)

## Batches
132 mascots in alphabetical order, batches of 12 (11 batches). Each batch:
capture all → vision-check sheets (2-3 spot checks + any metric outliers) →
complete the 12 cards with evidence. Epic completes last.
