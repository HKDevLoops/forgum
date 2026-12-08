//! Peaks envelope scan (task t_6de9a0db): sample
//! `calculate_mountain_height_aspect(Peaks)` for x in [0, 2000] step 0.5 and
//! assert it terminates, stays finite, is slope-bounded, and deterministic.
//!
//! Background: a pre-fix peaks build appeared to hang on long walks at large
//! x_world. This scan is the regression tripwire for that failure mode.
//! Regression tripwire: long walks must never stall in mountain math. Run with:
//!   cargo test -p forgum-engine --test peaks_envelope_scan -- --nocapture

use forgum_engine::scenery::{calculate_mountain_height_aspect, MountainStyle};

#[test]
fn peaks_envelope_scan_0_to_2000() {
    let width = 120usize;
    let mountain_base_y = 20usize;
    let step = 0.5f32;
    let x_max = 2000.0f32;

    let sample = |time: f32| -> Vec<f32> {
        let mut v = Vec::with_capacity((x_max / step) as usize + 1);
        let mut x = 0.0f32;
        while x <= x_max {
            v.push(calculate_mountain_height_aspect(
                x,
                width,
                mountain_base_y,
                MountainStyle::Peaks,
                time,
                None,
            ));
            x += step;
        }
        v
    };

    let t0 = std::time::Instant::now();
    let h = sample(0.0);
    let elapsed = t0.elapsed();

    // 1) Terminates quickly (this whole scan is ~4001 evals).
    assert!(
        elapsed.as_secs() < 10,
        "envelope scan took too long: {elapsed:?}"
    );

    // 2) Finite + within clamp bounds.
    let max_allowed = (mountain_base_y as f32 * 0.38_f32).max(2.5);
    for (i, &v) in h.iter().enumerate() {
        assert!(v.is_finite(), "non-finite height at x={}", i as f32 * step);
        assert!(
            (0.0..=max_allowed).contains(&v),
            "height out of bounds at x={}: {}",
            i as f32 * step,
            v
        );
    }

    // 3) Slope-bounded: max |delta| per 0.5 x-unit. Report and bound generously
    //    (Peaks are steep by design; bound catches discontinuities/folds).
    let mut max_slope = 0.0f32;
    for w in h.windows(2) {
        let s = (w[1] - w[0]).abs() / step;
        if s > max_slope {
            max_slope = s;
        }
    }
    eprintln!("peaks envelope: n={} max_slope={:.4} rows/x-unit max_h={:.4}",
        h.len(), max_slope,
        h.iter().cloned().fold(0.0f32, f32::max));
    assert!(
        max_slope < 20.0,
        "slope bound exceeded: {max_slope} rows per x-unit (discontinuity?)"
    );

    // 4) Deterministic: same inputs -> identical outputs bit-for-bit.
    let h2 = sample(0.0);
    assert_eq!(h, h2, "non-deterministic envelope output");

    // 5) Walk-relevant times: t offsets used by the walk effect over a 60s run.
    for time in [10.0f32, 30.0, 60.0, 72.0] {
        let ht = sample(time);
        assert!(ht.iter().all(|v| v.is_finite()), "non-finite at time={time}");
    }
}
