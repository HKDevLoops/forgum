//! Particle system — 6 themed particle types with pool allocation.
//!
//! Particles are spawned by effects, updated each frame, and rendered
//! into the framebuffer. Phase 1.7: uses `slotmap::SlotMap` for O(1)
//! spawn/kill with ABA-safe generational keys (replaces O(n) linear scan).

use std::cell::Cell;

use crate::color::{hsv_to_rgb, lerp_palette};
use crate::dna::ParticleType;
use crate::framebuffer::{Cell as FbCell, Color, FrameBuffer};

/// Maximum particles in the pool.
const MAX_PARTICLES: usize = 512;

slotmap::new_key_type! {
    /// Generational key for a particle in the pool.
    pub struct ParticleKey;
}

/// A single particle.
#[derive(Debug, Clone)]
pub struct Particle {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub life: f32,
    pub max_life: f32,
    pub ch: char,
    pub color: Color,
}

impl Default for Particle {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            vx: 0.0,
            vy: 0.0,
            life: 0.0,
            max_life: 1.0,
            ch: ' ',
            color: Color::WHITE,
        }
    }
}

/// Slotmap-backed particle pool. O(1) spawn/kill, ABA-safe.
#[derive(Debug)]
pub struct ParticlePool {
    particles: slotmap::SlotMap<ParticleKey, Particle>,
    /// Reusable buffer for dead particle keys — avoids per-frame Vec allocation.
    dead_keys: Vec<ParticleKey>,
    scratch_keys: Vec<ParticleKey>,
    scratch_px: Vec<f32>,
    scratch_py: Vec<f32>,
    scratch_vx: Vec<f32>,
    scratch_vy: Vec<f32>,
    scratch_life: Vec<f32>,
}

/// Donut-style 12-tier luminance gradient for ultra-smooth phosphor decay and luminance ramp.
const DONUT_LUMINANCE_RAMP: [char; 12] =
    ['.', ',', '-', '~', ':', ';', '=', '!', '*', '#', '$', '@'];

/// Maps a particle glyph based on its base character and normalized life ratio (0.0 to 1.0).
/// Preserves base character during active life, with Donut/CMatrix-style phosphor decay in late life.
#[must_use]
pub fn smooth_particle_glyph(base_ch: char, life_ratio: f32) -> char {
    let r = life_ratio.clamp(0.0, 1.0);
    // While particle is active and healthy (life_ratio > 0.25), preserve its identity glyph
    if r > 0.25 {
        return base_ch;
    }
    // During late-life phosphor decay (life_ratio <= 0.25), smoothly decay luminance to sub-cell dot:
    match base_ch {
        '.' | ',' | '-' | '~' | ':' | ';' | '=' | '!' | '*' | '#' | '$' | '@' => {
            let decay_idx = ((r / 0.25) * 2.0).round() as usize;
            DONUT_LUMINANCE_RAMP[decay_idx.min(2)]
        }
        'o' | 'O' | '0' => 'o',
        _ => '.',
    }
}

impl ParticlePool {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self {
            particles: slotmap::SlotMap::with_capacity_and_key(MAX_PARTICLES),
            dead_keys: Vec::with_capacity(MAX_PARTICLES),
            scratch_keys: Vec::with_capacity(MAX_PARTICLES),
            scratch_px: Vec::with_capacity(MAX_PARTICLES),
            scratch_py: Vec::with_capacity(MAX_PARTICLES),
            scratch_vx: Vec::with_capacity(MAX_PARTICLES),
            scratch_vy: Vec::with_capacity(MAX_PARTICLES),
            scratch_life: Vec::with_capacity(MAX_PARTICLES),
        }
    }

    /// Spawn a particle. Returns the key if pool has capacity, None if full.
    /// O(1) — slotmap reuses dead slots instantly.
    pub fn spawn(&mut self, p: Particle) -> Option<ParticleKey> {
        if self.particles.len() >= MAX_PARTICLES {
            return None;
        }
        Some(self.particles.insert(p))
    }

    /// Kill a particle by key. O(1).
    pub fn kill(&mut self, key: ParticleKey) {
        self.particles.remove(key);
    }

    /// Update all active particles by `dt` seconds. Dead particles are
    /// removed from the slotmap automatically.
    pub fn update(&mut self, dt: f32) {
        self.update_accelerated(dt, 80, 24);
    }

    /// Update all active particles using GPU/CPU compute acceleration pipeline.
    /// Operates with zero dynamic allocations in the animation loop.
    pub fn update_accelerated(&mut self, dt: f32, cols: usize, rows: usize) {
        let count = self.particles.len();
        if count == 0 {
            return;
        }

        if count <= 8 {
            self.dead_keys.clear();
            for (key, p) in self.particles.iter_mut() {
                p.x += p.vx * dt;
                p.y += p.vy * dt;
                p.life -= dt;
                if !p.life.is_finite() || p.life <= 0.0 {
                    self.dead_keys.push(key);
                }
            }
            for key in &self.dead_keys {
                self.particles.remove(*key);
            }
            return;
        }

        self.scratch_keys.clear();
        self.scratch_px.clear();
        self.scratch_py.clear();
        self.scratch_vx.clear();
        self.scratch_vy.clear();
        self.scratch_life.clear();

        for (k, p) in self.particles.iter() {
            self.scratch_keys.push(k);
            self.scratch_px.push(p.x);
            self.scratch_py.push(p.y);
            self.scratch_vx.push(p.vx);
            self.scratch_vy.push(p.vy);
            self.scratch_life.push(p.life);
        }

        crate::gpu_compute::get_compute_engine(None).compute_particle_physics_step(
            &mut self.scratch_px,
            &mut self.scratch_py,
            &mut self.scratch_vx,
            &mut self.scratch_vy,
            &mut self.scratch_life,
            dt,
            0.0,
            0.02,
            cols,
            rows,
        );

        self.dead_keys.clear();
        for i in 0..self.scratch_keys.len() {
            let key = self.scratch_keys[i];
            let life = self.scratch_life[i];
            if !life.is_finite() || life <= 0.0 {
                self.dead_keys.push(key);
            } else if let Some(p) = self.particles.get_mut(key) {
                p.x = self.scratch_px[i];
                p.y = self.scratch_py[i];
                p.vx = self.scratch_vx[i];
                p.vy = self.scratch_vy[i];
                p.life = life;
            }
        }

        for key in &self.dead_keys {
            self.particles.remove(*key);
        }
    }

    /// Render active particles into the framebuffer.
    pub fn render(&self, fb: &mut FrameBuffer, time: f32, alpha_fn: fn(f32) -> f32) {
        self.render_with_cutoff(fb, time, alpha_fn, 0);
    }

    /// Render active particles into the framebuffer with a vertical exclusion cutoff.
    /// Incorporates Donut-style continuous luminance glyph ramps and CMatrix-style phosphor motion blur.
    pub fn render_with_cutoff(
        &self,
        fb: &mut FrameBuffer,
        _time: f32,
        alpha_fn: fn(f32) -> f32,
        min_y: usize,
    ) {
        for (_key, p) in self.particles.iter() {
            let xi = p.x as i32;
            let yi = p.y as i32;
            if xi < 0 || yi < 0 {
                continue;
            }
            let xi = xi as usize;
            let yi = yi as usize;
            if xi >= fb.width || yi >= fb.height || yi < min_y {
                continue;
            }
            let life_ratio = if p.max_life > 0.0 && p.life.is_finite() && p.max_life.is_finite() {
                (p.life / p.max_life).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let alpha = (alpha_fn(1.0 - life_ratio) * 255.0) as u8;
            let display_ch = smooth_particle_glyph(p.ch, life_ratio);
            let mut c = p.color;
            c.a = alpha;

            // 1. Primary particle cell
            let _ = fb.set(
                xi,
                yi,
                FbCell {
                    ch: display_ch,
                    fg: c,
                    bg: Color::TRANSPARENT,
                    alpha,
                },
            );

            // 2. CMatrix-style phosphor decay motion blur trail
            let speed_sq = p.vx * p.vx + p.vy * p.vy;
            if speed_sq > 0.25 && alpha > 40 {
                let trail_x = (p.x - p.vx * 0.08).round() as i32;
                let trail_y = (p.y - p.vy * 0.08).round() as i32;
                if trail_x >= 0 && trail_y >= 0 {
                    let txi = trail_x as usize;
                    let tyi = trail_y as usize;
                    if (txi != xi || tyi != yi) && txi < fb.width && tyi < fb.height && tyi >= min_y
                    {
                        let existing = fb.get(txi, tyi);
                        if existing.ch == ' ' || existing.ch == '.' || existing.ch == 'o' {
                            let trail_alpha = (alpha / 2).max(1);
                            let mut trail_c = p.color;
                            trail_c.a = trail_alpha;
                            let _ = fb.set(
                                txi,
                                tyi,
                                FbCell {
                                    ch: '.',
                                    fg: trail_c,
                                    bg: Color::TRANSPARENT,
                                    alpha: trail_alpha,
                                },
                            );
                        }
                    }
                }
            }
        }
    }

    /// Number of active particles.
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.particles.len()
    }

    /// Clear all particles.
    pub fn clear(&mut self) {
        self.particles.clear();
    }

    /// Handle terminal / viewport resize: cull out-of-bounds particles
    /// and clamp surviving particles to the new viewport boundaries.
    pub fn on_resize(&mut self, cols: usize, rows: usize) {
        if cols == 0 || rows == 0 {
            self.clear();
            return;
        }
        self.dead_keys.clear();
        for (key, p) in self.particles.iter() {
            if p.x < 0.0 || p.x >= cols as f32 || p.y < 0.0 || p.y >= rows as f32 {
                self.dead_keys.push(key);
            }
        }
        for key in &self.dead_keys {
            self.particles.remove(*key);
        }
        let max_x = cols.saturating_sub(1) as f32;
        let max_y = rows.saturating_sub(1) as f32;
        for (_key, p) in self.particles.iter_mut() {
            p.x = p.x.clamp(0.0, max_x);
            p.y = p.y.clamp(0.0, max_y);
        }
    }
}

// ── Particle spawners per type ─────────────────────────────────────

/// Spawn fire particles (dragons, daemons).
/// Uses Box-Muller Gaussian thermal plume distribution and incommensurate harmonic turbulence.
pub fn spawn_fire(pool: &mut ParticlePool, x: f32, y: f32, palette: &[(u8, u8, u8)], time: f32) {
    let glyphs = ['*', '^', '.', '~'];
    let phi = 1.6180339887f32;
    for _ in 0..3 {
        let glyph_idx = (next_u64() as usize) % glyphs.len();
        let glyph = glyphs[glyph_idx];
        let (r, g, b) = if palette.len() >= 2 {
            lerp_palette(palette, rand_01())
        } else {
            (255, 128, 0)
        };
        // Quasi-periodic thermal draft turbulence:
        let swirl = (time * 3.7 + phi * rand_01()).sin() * 0.75;
        let vx = rand_normal(0.0, 1.2) + swirl;
        let vy = rand_normal(-10.0, 2.5).min(-4.0);
        let _ = pool.spawn(Particle {
            x: x + rand_normal(0.0, 0.7),
            y,
            vx,
            vy,
            life: rand_range(0.6, 1.4),
            max_life: 1.4,
            ch: glyph,
            color: Color::rgb(r, g, b),
        });
    }
}

/// Spawn bubble particles (dolphins, whales).
/// Uses incommensurate dual-harmonic buoyancy wobbling to prevent mechanical repetition.
pub fn spawn_bubbles(pool: &mut ParticlePool, x: f32, y: f32, palette: &[(u8, u8, u8)], time: f32) {
    let glyphs = ['o', 'O', '*', '.'];
    let glyph_idx = (next_u64() as usize) % glyphs.len();
    let glyph = glyphs[glyph_idx];
    let (r, g, b) = if palette.len() >= 2 {
        lerp_palette(palette, rand_01())
    } else {
        (100, 200, 255)
    };
    let phi = 1.6180339887f32;
    // Incommensurate sinusoidal superposition: never locks into a repeating cycle
    let buoyancy_drift =
        (time * 2.3).sin() * 1.1 + (time * 2.3 * phi).cos() * 0.65 + rand_normal(0.0, 0.35);
    let _ = pool.spawn(Particle {
        x: x + rand_range(-0.6, 0.6),
        y,
        vx: buoyancy_drift,
        vy: rand_normal(-2.2, 0.55).min(-0.8),
        life: rand_range(1.5, 3.0),
        max_life: 3.0,
        ch: glyph,
        color: Color::rgb(r, g, b),
    });
}

/// Spawn star particles (nyan, wizard).
/// Uses radiant showering distribution with Gaussian angular dispersal.
pub fn spawn_stars(pool: &mut ParticlePool, x: f32, y: f32, time: f32) {
    let glyphs = ['*', '+', '.', 'o'];
    let glyph_idx = (next_u64() as usize) % glyphs.len();
    let glyph = glyphs[glyph_idx];
    let hue = ((x * 0.01 + time * 2.0 + rand_01() * 0.15) % 1.0 + 1.0) % 1.0;
    let (r, g, b) = hsv_to_rgb(hue * 360.0, 0.9, 1.0);
    let angle = rand_range(0.0, std::f32::consts::TAU);
    let speed = rand_range(2.0, 6.5);
    let vx = angle.cos() * speed;
    let vy = -angle.sin().abs() * speed - 1.8;
    let _ = pool.spawn(Particle {
        x: x + rand_normal(0.0, 0.8),
        y: y + rand_normal(0.0, 0.4),
        vx,
        vy,
        life: rand_range(0.4, 0.9),
        max_life: 0.9,
        ch: glyph,
        color: Color::rgb(r, g, b),
    });
}

/// Spawn zzz particles (sleeping animals).
/// Employs gentle incommensurate floating buoyancy.
pub fn spawn_zzz(pool: &mut ParticlePool, x: f32, y: f32, time: f32) {
    let glyphs = ['Z', 'z', 'z'];
    let glyph_idx = (next_u64() as usize) % glyphs.len();
    let glyph = glyphs[glyph_idx];
    let phi = 1.6180339887f32;
    let sway = (time * 1.3).sin() * 1.3 + (time * 1.3 * phi).sin() * 0.55;
    let _ = pool.spawn(Particle {
        x: x + rand_range(-0.5, 0.5),
        y,
        vx: sway,
        vy: rand_range(-2.0, -1.0),
        life: rand_range(2.0, 4.0),
        max_life: 4.0,
        ch: glyph,
        color: Color::rgb(180, 160, 220),
    });
}

/// Spawn pulse particles (radiant ring around the mascot).
/// Previously `Pulse` emitted nothing, so `--effect particles` was stagnant
/// for every mascot whose DNA uses the Pulse particle type.
pub fn spawn_pulse(pool: &mut ParticlePool, x: f32, y: f32, time: f32) {
    let glyphs = ['*', 'o', '.', '+'];
    let glyph = glyphs[(next_u64() as usize) % glyphs.len()];
    let angle = rand_range(0.0, std::f32::consts::TAU);
    let radius = rand_range(1.0, 3.5);
    let shimmer = 0.5 + 0.5 * (time * 4.0).sin();
    let _ = pool.spawn(Particle {
        x: x + angle.cos() * radius,
        y: y + angle.sin() * radius,
        vx: angle.cos() * 0.7,
        vy: angle.sin() * 0.7,
        life: 0.35 + shimmer * 0.35,
        max_life: 0.7,
        ch: glyph,
        color: Color::rgb(120, 220, 255),
    });
}

/// Spawn glitch particles (skeletons, doge).
pub fn spawn_glitch(pool: &mut ParticlePool, _x: f32, _y: f32, width: usize, height: usize) {
    let glyphs = ['0', '1', '#', '@', '%', '=', '$'];
    let glyph = glyphs[(next_u64() as usize) % glyphs.len()];
    let rx = rand_01() * width as f32;
    let ry = rand_01() * height as f32;
    let _ = pool.spawn(Particle {
        x: rx,
        y: ry,
        vx: 0.0,
        vy: 0.0,
        life: 0.3,
        max_life: 0.3,
        ch: glyph,
        color: Color::rgb(0, 255, 0),
    });
}

/// Spawn particles based on type.
#[allow(clippy::too_many_arguments)]
pub fn spawn_for_type(
    pool: &mut ParticlePool,
    ptype: ParticleType,
    x: f32,
    y: f32,
    palette: &[(u8, u8, u8)],
    time: f32,
    width: usize,
    height: usize,
) {
    match ptype {
        ParticleType::Fire => spawn_fire(pool, x, y, palette, time),
        ParticleType::Bubbles => spawn_bubbles(pool, x, y, palette, time),
        ParticleType::Stars => spawn_stars(pool, x, y, time),
        ParticleType::Zzz => spawn_zzz(pool, x, y, time),
        ParticleType::Glitch => spawn_glitch(pool, x, y, width, height),
        ParticleType::Pulse => spawn_pulse(pool, x, y, time),
    }
}

// ── High-Entropy Pseudo-Random Generator (SplitMix64 + Golden Ratio Weyl) ───────────

thread_local! {
    static RND_STATE: Cell<u64> = const { Cell::new(0x9E3779B97F4A7C15) };
}

/// Advance the 64-bit SplitMix64 generator and return a high-entropy 64-bit word.
pub fn next_u64() -> u64 {
    RND_STATE.with(|cell| {
        let mut z = cell.get().wrapping_add(0x9E3779B97F4A7C15);
        cell.set(z);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    })
}

/// Get a pseudo-random f32 in [0.0, 1.0).
pub fn rand_01() -> f32 {
    let val = (next_u64() >> 40) as f32 / (1u32 << 24) as f32;
    val.clamp(0.0, 0.9999999)
}

/// Get a pseudo-random f32 in [lo, hi).
pub fn rand_range(lo: f32, hi: f32) -> f32 {
    let lo = if lo.is_finite() { lo } else { 0.0 };
    let hi = if hi.is_finite() { hi } else { lo };
    let (lo, hi) = if lo <= hi { (lo, hi) } else { (hi, lo) };
    lo + rand_01() * (hi - lo)
}

/// Box-Muller Gaussian normal distribution sampling: N(mean, std_dev^2).
/// Provides authentic natural diffusion for particle plumes, thermal convection, and kinematic bursts.
pub fn rand_normal(mean: f32, std_dev: f32) -> f32 {
    let mean = if mean.is_finite() { mean } else { 0.0 };
    let std_dev = if std_dev.is_finite() {
        std_dev.abs()
    } else {
        0.0
    };
    if std_dev == 0.0 {
        return mean;
    }
    let u1 = rand_01().clamp(1e-7, 0.9999999); // guard against ln(0) and ln(1)
    let u2 = rand_01();
    let z0 = (-2.0 * u1.ln()).sqrt() * (2.0 * std::f32::consts::PI * u2).cos();
    let res = mean + z0 * std_dev;
    if res.is_finite() {
        res
    } else {
        mean
    }
}

/// Seed the frame PRNG. Call once per frame.
/// Resilient against 0 seeds via golden-ratio initialization hashing.
pub fn seed_frame_rng(seed: u32) {
    let s64 = if seed == 0 {
        0x9E3779B97F4A7C15
    } else {
        (seed as u64).wrapping_mul(0x9E3779B97F4A7C15) ^ 0xBF58476D1CE4E5B9
    };
    RND_STATE.with(|cell| cell.set(s64));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_spawn_and_update() {
        let mut pool = ParticlePool::new();
        let key = pool.spawn(Particle {
            x: 5.0,
            y: 3.0,
            vx: 1.0,
            vy: -2.0,
            life: 1.0,
            max_life: 1.0,
            ch: '*',
            color: Color::WHITE,
        });
        assert!(key.is_some());
        assert_eq!(pool.active_count(), 1);
        pool.update(0.5);
        assert_eq!(pool.active_count(), 1);
        pool.update(0.6);
        assert_eq!(pool.active_count(), 0);
    }

    #[test]
    fn pool_full_returns_none() {
        let mut pool = ParticlePool::new();
        for _ in 0..MAX_PARTICLES {
            let _ = pool.spawn(Particle::default());
        }
        assert!(pool.spawn(Particle::default()).is_none());
    }

    #[test]
    fn pool_clear() {
        let mut pool = ParticlePool::new();
        for _ in 0..10 {
            let _ = pool.spawn(Particle::default());
        }
        pool.clear();
        assert_eq!(pool.active_count(), 0);
    }

    #[test]
    fn spawn_fire_adds_particles() {
        let mut pool = ParticlePool::new();
        let empty: &[(u8, u8, u8)] = &[];
        spawn_fire(&mut pool, 10.0, 5.0, empty, 0.0);
        assert_eq!(pool.active_count(), 3);

        for (_key, p) in pool.particles.iter() {
            assert!(
                ['*', '^', '.', '~'].contains(&p.ch),
                "unexpected char: {:?}",
                p.ch
            );
            assert!(p.life > 0.0);
            assert!(p.color.r > 0);
        }
    }

    #[test]
    fn spawn_bubbles_adds_particles() {
        let mut pool = ParticlePool::new();
        let empty: &[(u8, u8, u8)] = &[];
        spawn_bubbles(&mut pool, 10.0, 5.0, empty, 0.0);
        assert_eq!(pool.active_count(), 1);

        let (_key, p) = pool.particles.iter().next().unwrap();
        assert!(['o', 'O', '*', '.'].contains(&p.ch));
        assert!(p.life > 0.0);
    }

    #[test]
    fn spawn_stars_adds_particles() {
        let mut pool = ParticlePool::new();
        spawn_stars(&mut pool, 10.0, 5.0, 0.0);
        assert_eq!(pool.active_count(), 1);

        let (_key, p) = pool.particles.iter().next().unwrap();
        assert!(['*', '+', '.', 'o'].contains(&p.ch));
        assert!(p.life > 0.0);
    }

    #[test]
    fn spawn_zzz_adds_particles() {
        let mut pool = ParticlePool::new();
        spawn_zzz(&mut pool, 10.0, 5.0, 0.0);
        assert_eq!(pool.active_count(), 1);

        let (_key, p) = pool.particles.iter().next().unwrap();
        assert!(['Z', 'z'].contains(&p.ch));
        assert!(p.vy < 0.0);
    }

    #[test]
    fn spawn_glitch_adds_particles() {
        let mut pool = ParticlePool::new();
        spawn_glitch(&mut pool, 10.0, 5.0, 80, 24);
        assert_eq!(pool.active_count(), 1);

        let (_key, p) = pool.particles.iter().next().unwrap();
        assert!(['0', '1', '#', '@', '%', '=', '$'].contains(&p.ch));
    }

    #[test]
    fn seed_frame_rng_is_deterministic() {
        seed_frame_rng(42);
        let a = rand_01();
        seed_frame_rng(42);
        let b = rand_01();
        assert_eq!(a, b);
    }

    #[test]
    fn seed_frame_rng_zero_never_collapses() {
        seed_frame_rng(0);
        let a = rand_01();
        let b = rand_01();
        assert!(a >= 0.0 && a < 1.0);
        assert!(b >= 0.0 && b < 1.0);
        assert_ne!(a, b, "Zero seed must not degenerate into a fixed point");
    }

    #[test]
    fn test_rand_normal_distribution_properties() {
        seed_frame_rng(12345);
        let mut sum = 0.0;
        let n = 1000;
        for _ in 0..n {
            sum += rand_normal(0.0, 1.0);
        }
        let mean = sum / n as f32;
        assert!(
            mean.abs() < 0.2,
            "Sample mean of N(0, 1) should be close to 0: {mean}"
        );
    }

    #[test]
    fn test_particle_showering_non_repetitive_across_bursts() {
        let mut pool = ParticlePool::new();
        let empty: &[(u8, u8, u8)] = &[];
        seed_frame_rng(777);
        spawn_fire(&mut pool, 20.0, 10.0, empty, 0.0);
        spawn_fire(&mut pool, 20.0, 10.0, empty, 0.1);
        assert_eq!(pool.active_count(), 6);
        let velocities: Vec<f32> = pool.particles.iter().map(|(_, p)| p.vx).collect();
        // Ensure not all spawned velocities are identical
        let mut unique = true;
        for i in 1..velocities.len() {
            if (velocities[i] - velocities[0]).abs() > 0.001 {
                unique = false;
                break;
            }
        }
        assert!(
            !unique,
            "Showering particles must have diversified velocity distributions"
        );
    }

    #[test]
    fn update_moves_particles_by_velocity() {
        let mut pool = ParticlePool::new();
        let _ = pool.spawn(Particle {
            x: 0.0,
            y: 0.0,
            vx: 10.0,
            vy: 0.0,
            life: 2.0,
            max_life: 2.0,
            ch: '*',
            color: Color::WHITE,
        });
        pool.update(0.5);
        let (_key, p) = pool.particles.iter().next().unwrap();
        assert!((p.x - 5.0).abs() < 0.01);
    }

    #[test]
    fn update_kills_expired_particles() {
        let mut pool = ParticlePool::new();
        let _ = pool.spawn(Particle {
            x: 0.0,
            y: 0.0,
            vx: 0.0,
            vy: 0.0,
            life: 0.1,
            max_life: 0.1,
            ch: 'X',
            color: Color::WHITE,
        });
        assert_eq!(pool.active_count(), 1);
        pool.update(0.2);
        assert_eq!(pool.active_count(), 0);
    }

    #[test]
    fn render_writes_to_framebuffer() {
        let mut pool = ParticlePool::new();
        let _ = pool.spawn(Particle {
            x: 5.0,
            y: 3.0,
            vx: 0.0,
            vy: 0.0,
            life: 1.0,
            max_life: 1.0,
            ch: 'Z',
            color: Color::WHITE,
        });
        let mut fb = FrameBuffer::new(80, 24);
        pool.render(&mut fb, 0.0, |v| v);
        fb.swap();
        let cell = fb.get(5, 3);
        assert_eq!(cell.ch, 'Z');
    }

    #[test]
    fn pool_render_with_cutoff_occludes_speech_bubbles() {
        let mut pool = ParticlePool::new();
        // Particle 1 in bubble zone (y = 2)
        pool.spawn(Particle {
            x: 10.0,
            y: 2.0,
            vx: 0.0,
            vy: 0.0,
            life: 1.0,
            max_life: 1.0,
            ch: '*',
            color: Color::WHITE,
        });
        // Particle 2 in creature zone (y = 6)
        pool.spawn(Particle {
            x: 10.0,
            y: 6.0,
            vx: 0.0,
            vy: 0.0,
            life: 1.0,
            max_life: 1.0,
            ch: '#',
            color: Color::WHITE,
        });

        let mut fb = FrameBuffer::new(80, 24);
        // Bubble cutoff at y = 4 (bubble occupies rows 0..4)
        pool.render_with_cutoff(&mut fb, 0.0, |v| v, 4);
        fb.swap();

        // Bubble zone particle at y=2 must NOT be rendered
        assert_eq!(fb.get(10, 2).ch, ' ');
        // Creature zone particle at y=6 MUST be rendered
        assert_eq!(fb.get(10, 6).ch, '#');
    }

    #[test]
    fn spawn_pulse_type_adds_radiant_particles() {
        let mut pool = ParticlePool::new();
        let empty: &[(u8, u8, u8)] = &[];
        spawn_for_type(
            &mut pool,
            ParticleType::Pulse,
            10.0,
            5.0,
            empty,
            0.0,
            80,
            24,
        );
        assert_eq!(
            pool.active_count(),
            1,
            "Pulse type must emit a visible particle instead of nothing"
        );
    }

    #[test]
    fn clear_deactivates_all_particles() {
        let mut pool = ParticlePool::new();
        for _ in 0..5 {
            let _ = pool.spawn(Particle {
                life: 10.0,
                ..Default::default()
            });
        }
        assert_eq!(pool.active_count(), 5);
        pool.clear();
        assert_eq!(pool.active_count(), 0);
    }

    #[test]
    fn kill_removes_particle_by_key() {
        let mut pool = ParticlePool::new();
        let key = pool.spawn(Particle::default()).unwrap();
        assert_eq!(pool.active_count(), 1);
        pool.kill(key);
        assert_eq!(pool.active_count(), 0);
    }

    #[test]
    fn spawn_returns_distinct_keys() {
        let mut pool = ParticlePool::new();
        let k1 = pool.spawn(Particle::default()).unwrap();
        let k2 = pool.spawn(Particle::default()).unwrap();
        assert_ne!(k1, k2);
    }

    #[test]
    fn seed_frame_rng_deterministic_sequence() {
        seed_frame_rng(42);
        let seq_a: Vec<f32> = (0..5).map(|_| rand_01()).collect();

        seed_frame_rng(42);
        let seq_b: Vec<f32> = (0..5).map(|_| rand_01()).collect();

        assert_eq!(
            seq_a, seq_b,
            "same seed must produce identical PRNG sequence"
        );
    }

    #[test]
    fn particle_velocity_zero_stays_put() {
        let mut pool = ParticlePool::new();
        let _ = pool.spawn(Particle {
            x: 10.0,
            y: 5.0,
            vx: 0.0,
            vy: 0.0,
            life: 10.0,
            max_life: 10.0,
            ch: '*',
            color: Color::WHITE,
        });
        pool.update(1.0);
        let (_key, p) = pool.particles.iter().next().unwrap();
        assert!(
            (p.y - 5.0).abs() < 0.01,
            "particle with zero vy should stay at spawn Y, got y={}",
            p.y
        );
    }

    #[test]
    fn dead_keys_reused_across_ticks() {
        let mut pool = ParticlePool::new();
        let mut keys = Vec::new();

        // Fill the pool.
        for _ in 0..10 {
            if let Some(k) = pool.spawn(Particle {
                x: 0.0,
                y: 0.0,
                vx: 1.0,
                vy: 0.0,
                life: 0.1,
                max_life: 0.1,
                ch: '*',
                color: Color::WHITE,
            }) {
                keys.push(k);
            }
        }

        // Kill some particles manually.
        pool.kill(keys[0]);
        pool.kill(keys[1]);
        pool.kill(keys[2]);

        // Update to process dead keys.
        pool.update(0.01);

        // Re-spawn — should reuse the freed slots.
        for _ in 0..3 {
            let k = pool.spawn(Particle {
                x: 5.0,
                y: 5.0,
                vx: 0.0,
                vy: 0.0,
                life: 100.0,
                max_life: 100.0,
                ch: '+',
                color: Color::WHITE,
            });
            assert!(k.is_some(), "reused dead_keys should allow re-spawning");
        }
    }

    #[test]
    fn pool_stays_within_capacity() {
        let mut pool = ParticlePool::new();
        let mut count = 0;
        for _ in 0..MAX_PARTICLES + 10 {
            if pool
                .spawn(Particle {
                    x: 0.0,
                    y: 0.0,
                    vx: 0.0,
                    vy: 0.0,
                    life: 100.0,
                    max_life: 100.0,
                    ch: 'x',
                    color: Color::WHITE,
                })
                .is_some()
            {
                count += 1;
            }
        }
        assert_eq!(count, MAX_PARTICLES);
    }

    #[test]
    fn on_resize_culls_out_of_bounds_particles() {
        let mut pool = ParticlePool::new();
        // In-bounds particle
        pool.spawn(Particle {
            x: 10.0,
            y: 5.0,
            vx: 0.0,
            vy: 0.0,
            life: 10.0,
            max_life: 10.0,
            ch: '*',
            color: Color::WHITE,
        });
        // Out-of-bounds particle (x >= 50)
        pool.spawn(Particle {
            x: 60.0,
            y: 5.0,
            vx: 0.0,
            vy: 0.0,
            life: 10.0,
            max_life: 10.0,
            ch: '*',
            color: Color::WHITE,
        });
        // Out-of-bounds particle (y >= 20)
        pool.spawn(Particle {
            x: 10.0,
            y: 25.0,
            vx: 0.0,
            vy: 0.0,
            life: 10.0,
            max_life: 10.0,
            ch: '*',
            color: Color::WHITE,
        });

        assert_eq!(pool.active_count(), 3);
        pool.on_resize(50, 20);
        assert_eq!(pool.active_count(), 1);

        // Test resize to 0 clears everything
        pool.on_resize(0, 0);
        assert_eq!(pool.active_count(), 0);
    }

    #[test]
    fn test_prng_and_box_muller_bounds_resilience() {
        // 1. Box-Muller with 0 std_dev returns mean
        assert_eq!(rand_normal(5.0, 0.0), 5.0);

        // 2. Box-Muller with negative std_dev treats as abs
        let val_neg = rand_normal(0.0, -1.0);
        assert!(val_neg.is_finite());

        // 3. Box-Muller with NaN/Inf values returns finite fallback
        let val_nan_mean = rand_normal(f32::NAN, 1.0);
        assert!(val_nan_mean.is_finite());
        assert_eq!(rand_normal(10.0, f32::NAN), 10.0);
        let val_inf = rand_normal(f32::INFINITY, 1.0);
        assert!(val_inf.is_finite());

        // 4. rand_range with NaN/Inf or inverted bounds
        let r_nan = rand_range(f32::NAN, 10.0);
        assert!(r_nan.is_finite());
        let r_inv = rand_range(10.0, 5.0);
        assert!(r_inv >= 5.0 && r_inv <= 10.0);

        // 5. Particle expiration with NaN life
        let mut pool = ParticlePool::new();
        pool.spawn(Particle {
            x: 0.0,
            y: 0.0,
            vx: 0.0,
            vy: 0.0,
            life: f32::NAN,
            max_life: 1.0,
            ch: '*',
            color: Color::WHITE,
        });
        assert_eq!(pool.active_count(), 1);
        pool.update(0.1);
        assert_eq!(
            pool.active_count(),
            0,
            "NaN life particle must immediately expire"
        );
    }
}
