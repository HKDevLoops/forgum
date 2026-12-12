//! Cross-product audit: every mascot × every animation type.
//!
//! Cell-level invariants (no terminal required):
//! - the frame is not empty and does not catastrophically lose the mascot;
//! - dynamic effects actually change over time (no stagnant placeholders);
//! - no control characters reach the framebuffer;
//! - wide (2-column) glyphs are counted so they can be fixed at the API.

use std::collections::BTreeSet;

use forgum_engine::cow;
use forgum_engine::dna;
use forgum_engine::effects::{self, ALL_EFFECTS};
use forgum_engine::framebuffer::FrameBuffer;

const W: usize = 120;
const H: usize = 40;
const TIMES: [f32; 4] = [0.0, 0.2, 0.5, 1.0];

fn data_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("data")
}

fn mascot_names(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir.join("Cows"))
        .expect("read Cows dir")
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) == Some("cow") {
                p.file_stem().and_then(|s| s.to_str()).map(str::to_string)
            } else {
                None
            }
        })
        .collect();
    names.sort();
    names
}

fn render(effect: &mut dyn effects::Effect, time: f32) -> (Vec<String>, usize, u64) {
    use std::hash::{Hash, Hasher};

    let mut fb = FrameBuffer::new(W, H);
    effect.render(&mut fb, time);
    fb.swap();
    let mut wide = 0usize;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let rows = (0..H)
        .map(|y| {
            (0..W)
                .map(|x| {
                    let cell = fb.get(x, y);
                    if cow::char_display_width(cell.ch) > 1 {
                        wide += 1;
                    }
                    // A frame also changes when only its color changes
                    // (e.g. Breathe modulates luminance without moving).
                    cell.ch.hash(&mut hasher);
                    for c in [cell.fg, cell.bg] {
                        c.r.hash(&mut hasher);
                        c.g.hash(&mut hasher);
                        c.b.hash(&mut hasher);
                    }
                    cell.ch
                })
                .collect::<String>()
        })
        .collect();
    (rows, wide, hasher.finish())
}

fn non_space(rows: &[String]) -> usize {
    rows.iter()
        .flat_map(|r| r.chars())
        .filter(|c| *c != ' ')
        .count()
}

#[test]
fn every_mascot_and_animation_is_structurally_sound() {
    let data = data_dir();
    let names = mascot_names(&data);
    assert!(names.len() >= 100, "expected the full mascot catalog");

    let mut failures: Vec<String> = Vec::new();
    let mut wide_mascots: BTreeSet<String> = BTreeSet::new();
    let mut checked = 0usize;

    for name in &names {
        let art = cow::load_cow(name, &data, "oo", "  ", "\\");
        let composed = cow::compose_scene_with_mode(&art, "audit", false);
        let dna = dna::resolve_cow_dna(&data, name);

        // Baseline: the mascot at rest in this viewport.
        let mut static_effect =
            effects::create_scene_effect("static", composed.clone(), dna.clone(), 0, "natural");
        let (base_rows, _, _) = render(static_effect.as_mut(), 0.0);
        let baseline = non_space(&base_rows);
        if baseline < 10 {
            failures.push(format!("{name}: static baseline nearly empty ({baseline})"));
            continue;
        }

        for effect_name in ALL_EFFECTS.iter().chain(std::iter::once(&"default")) {
            checked += 1;
            let mut effect = effects::create_scene_effect(
                effect_name,
                composed.clone(),
                dna.clone(),
                0,
                "natural",
            );
            let mut counts = Vec::new();
            let mut frames = BTreeSet::new();
            let mut wide = 0usize;
            let mut prev_t = 0.0f32;

            for &t in &TIMES {
                // Drive the simulation between snapshots: particle spawning and
                // physics live in update(), not render().
                effect.update((t - prev_t).max(0.0), W, H);
                prev_t = t;
                let (rows, w, hash) = render(effect.as_mut(), t);
                wide += w;
                counts.push(non_space(&rows));
                frames.insert(hash);
                if let Some((y, x, ch)) = rows.iter().enumerate().find_map(|(y, row)| {
                    row.chars()
                        .enumerate()
                        .find(|(_, c)| c.is_control() && *c != '\n' && *c != '\t')
                        .map(|(x, c)| (y, x, c))
                }) {
                    failures.push(format!(
                        "{name}/{effect_name}: control char {ch:?} at ({x},{y})"
                    ));
                }
            }
            if wide > 0 {
                wide_mascots.insert(format!("{name}/{effect_name}"));
            }

            let min = counts.iter().copied().min().unwrap_or(0);
            let max = counts.iter().copied().max().unwrap_or(0);
            // Catastrophic loss: less than a quarter of the mascot survives.
            if min * 4 < baseline && !matches!(*effect_name, "dissolve" | "glitch") {
                failures.push(format!(
                    "{name}/{effect_name}: content collapsed to {min} (baseline {baseline})"
                ));
            }
            // Stagnation: a dynamic effect must change at least once.
            if !matches!(*effect_name, "static") && frames.len() == 1 {
                failures.push(format!("{name}/{effect_name}: stagnant (no frame change)"));
            }
            let _ = max;
        }
    }

    println!(
        "AUDIT: mascots={} effect-cases={checked} wide-cases={} failures={}",
        names.len(),
        wide_mascots.len(),
        failures.len()
    );
    for f in failures.iter().take(120) {
        println!("FAIL {f}");
    }
    assert!(failures.is_empty(), "{} audit failures", failures.len());
}
