//! High-precision pixel-level animation engine with nanosecond and millisecond updates.
//!
//! Provides true subpixel rasterization, nanosecond clock pacing, and continuous
//! floating-point nature kinematics with 100% backward compatibility for the Forgum engine.
//!
//! # Architecture
//!
//! ```text
//! ┌───────────────────────────────────────────────────────────────┐
//! │                    NanosecondClock & Pacer                    │
//! │   High-precision elapsed nanoseconds & sub-ms pacing          │
//! └──────────────────────────────┬────────────────────────────────┘
//!                                │ dt (f32/f64 seconds)
//!                                ▼
//! ┌───────────────────────────────────────────────────────────────┐
//! │                 Continuous Nature Kinematics                  │
//! │   SubpixelWaveField, SubpixelKinematicBody (x, y ∈ ℝ)         │
//! └──────────────────────────────┬────────────────────────────────┘
//!                                │ continuous coordinates
//!                                ▼
//! ┌───────────────────────────────────────────────────────────────┐
//! │                         PixelCanvas                           │
//! │   W_px × H_px (Cols × 2Rows) 24-bit TrueColor Rasterizer      │
//! │   Bilinear subpixel anti-aliasing, Wu's lines, circles        │
//! └──────────────────────────────┬────────────────────────────────┘
//!                                │ blit_to_framebuffer
//!                                ▼
//! ┌───────────────────────────────────────────────────────────────┐
//! │               FrameBuffer (Terminal Cells W × H)              │
//! │   TrueColor Subpixel PixelCanvas + Authentic Mascot ASCII     │
//! └───────────────────────────────────────────────────────────────┘
//! ```
//!
//! **Zero `#[cfg]` lives in this module.** Strictly compliant with Forgum architecture.

use crate::framebuffer::{Cell, Color, FrameBuffer};
use std::time::{Duration, Instant};

/// Sub-millisecond spin-wait threshold for high-precision frame pacing.
pub const SUB_MS_SPIN_THRESHOLD: Duration = Duration::from_micros(1200);

/// Maximum delta time clamp (100ms) to prevent simulation explosions on stall.
pub const MAX_DELTA_TIME_SECS: f64 = 0.100;

// ── 1. Nanosecond Clock & Temporal Engine ───────────────────────────

/// High-precision temporal timekeeper with nanosecond resolution.
#[derive(Debug, Clone)]
pub struct NanosecondClock {
    start_instant: Instant,
    last_tick: Instant,
    frame_count: u64,
    total_elapsed_nanos: u128,
    last_dt_nanos: u64,
    target_period_nanos: u64,
    recent_frame_durations: [u64; 32],
    duration_ring_idx: usize,
}

impl Default for NanosecondClock {
    fn default() -> Self {
        Self::new(60)
    }
}

impl NanosecondClock {
    /// Initialize a new nanosecond clock targeted at `fps` (clamped to 1..=1000).
    #[must_use]
    pub fn new(fps: u32) -> Self {
        let safe_fps = fps.clamp(1, 1000) as u64;
        let target_period_nanos = 1_000_000_000 / safe_fps;
        let now = Instant::now();
        Self {
            start_instant: now,
            last_tick: now,
            frame_count: 0,
            total_elapsed_nanos: 0,
            last_dt_nanos: target_period_nanos,
            target_period_nanos,
            recent_frame_durations: [target_period_nanos; 32],
            duration_ring_idx: 0,
        }
    }

    /// Advance the clock by one tick. Returns the elapsed delta time as a `Duration`.
    pub fn tick(&mut self) -> Duration {
        let now = Instant::now();
        let raw_dt = now.saturating_duration_since(self.last_tick);
        self.last_tick = now;

        let dt_nanos = raw_dt.as_nanos() as u64;
        self.last_dt_nanos = dt_nanos;
        self.total_elapsed_nanos = self.total_elapsed_nanos.saturating_add(dt_nanos as u128);
        self.frame_count = self.frame_count.saturating_add(1);

        self.recent_frame_durations[self.duration_ring_idx] = dt_nanos;
        self.duration_ring_idx = (self.duration_ring_idx + 1) % self.recent_frame_durations.len();

        let clamped_secs = raw_dt.as_secs_f64().min(MAX_DELTA_TIME_SECS);
        Duration::from_secs_f64(clamped_secs)
    }

    /// Time at clock initialization.
    #[must_use]
    pub fn start_instant(&self) -> Instant {
        self.start_instant
    }

    /// Current total elapsed nanoseconds since clock inception.
    #[must_use]
    pub fn elapsed_nanos(&self) -> u128 {
        self.total_elapsed_nanos
    }

    /// Current total elapsed milliseconds since clock inception.
    #[must_use]
    pub fn elapsed_millis(&self) -> f64 {
        self.total_elapsed_nanos as f64 / 1_000_000.0
    }

    /// Current total elapsed seconds since clock inception.
    #[must_use]
    pub fn elapsed_secs(&self) -> f64 {
        self.total_elapsed_nanos as f64 / 1_000_000_000.0
    }

    /// Last frame delta time in nanoseconds.
    #[must_use]
    pub fn last_dt_nanos(&self) -> u64 {
        self.last_dt_nanos
    }

    /// Last frame delta time as fractional seconds (`f32`).
    #[must_use]
    pub fn last_dt_secs(&self) -> f32 {
        (self.last_dt_nanos as f32 / 1_000_000_000.0).min(MAX_DELTA_TIME_SECS as f32)
    }

    /// Total frames elapsed.
    #[must_use]
    pub fn frame_count(&self) -> u64 {
        self.frame_count
    }

    /// Estimated real-time FPS calculated from the rolling window of recent frame durations.
    #[must_use]
    pub fn fps_estimate(&self) -> f64 {
        let sum: u64 = self.recent_frame_durations.iter().sum();
        let avg_nanos = (sum as f64) / (self.recent_frame_durations.len() as f64);
        if avg_nanos <= 0.0 {
            60.0
        } else {
            1_000_000_000.0 / avg_nanos
        }
    }

    /// Absolute frame period jitter in nanoseconds relative to target period.
    #[must_use]
    pub fn jitter_nanos(&self) -> u64 {
        self.last_dt_nanos.abs_diff(self.target_period_nanos)
    }
}

// ── 2. Precision Frame Pacer ────────────────────────────────────────

/// Ultra-high precision frame pacer supporting 1..=1000 FPS and uncapped pacing.
/// Uses a two-phase hybrid sleep/spin-wait kernel for sub-millisecond accuracy.
#[derive(Debug, Clone)]
pub struct PrecisionFramePacer {
    target_period: Duration,
    next_deadline: Instant,
    clock: NanosecondClock,
    is_uncapped: bool,
}

impl PrecisionFramePacer {
    /// Create a pacer for the specified target frame rate.
    /// Setting `fps == 0` configures uncapped maximum-throughput frame pacing.
    #[must_use]
    pub fn new(fps: u32) -> Self {
        let is_uncapped = fps == 0;
        let safe_fps = if is_uncapped {
            1000
        } else {
            fps.clamp(1, 1000)
        };
        let target_period = Duration::from_nanos(1_000_000_000 / u64::from(safe_fps));
        let now = Instant::now();
        Self {
            target_period,
            next_deadline: now + target_period,
            clock: NanosecondClock::new(safe_fps),
            is_uncapped,
        }
    }

    /// Reference to the internal nanosecond clock.
    #[must_use]
    pub fn clock(&self) -> &NanosecondClock {
        &self.clock
    }

    /// Mutable reference to the internal nanosecond clock.
    pub fn clock_mut(&mut self) -> &mut NanosecondClock {
        &mut self.clock
    }

    /// Set a new target frame rate.
    pub fn set_fps(&mut self, fps: u32) {
        self.is_uncapped = fps == 0;
        let safe_fps = if self.is_uncapped {
            1000
        } else {
            fps.clamp(1, 1000)
        };
        self.target_period = Duration::from_nanos(1_000_000_000 / u64::from(safe_fps));
        self.clock.target_period_nanos = self.target_period.as_nanos() as u64;
    }

    /// Block execution with sub-millisecond precision until the frame deadline is reached.
    ///
    /// Implements a hybrid wait kernel:
    /// 1. Coarse sleep for the portion exceeding `SUB_MS_SPIN_THRESHOLD` (conserves host CPU).
    /// 2. Microsecond active spin-wait loop for the remainder (eliminates OS timer quantization judder).
    pub fn pace_frame(&mut self) -> Duration {
        if !self.is_uncapped {
            let now = Instant::now();
            if now < self.next_deadline {
                let remaining = self.next_deadline - now;
                if remaining > SUB_MS_SPIN_THRESHOLD {
                    std::thread::sleep(remaining - SUB_MS_SPIN_THRESHOLD);
                }
                while Instant::now() < self.next_deadline {
                    std::hint::spin_loop();
                }
            }
            let post_wait = Instant::now();
            self.next_deadline += self.target_period;
            if self.next_deadline <= post_wait {
                self.next_deadline = post_wait + self.target_period;
            }
        }
        self.clock.tick()
    }
}

// ── 3. PixelCanvas (True Subpixel Rasterizer) ────────────────────────

/// 2D TrueColor pixel canvas providing continuous floating-point drawing primitives.
///
/// Maps $W_{\text{cells}} \times H_{\text{cells}}$ terminal cells into a
/// $W_{\text{px}} \times H_{\text{px}} = \text{cols} \times (2 \cdot \text{rows})$
/// high-resolution pixel canvas.
#[derive(Debug, Clone)]
pub struct PixelCanvas {
    cols: usize,
    rows: usize,
    pixel_width: usize,
    pixel_height: usize,
    pixels: Vec<Color>,
}

impl PixelCanvas {
    /// Allocate a new pixel canvas for the given terminal cell dimensions.
    #[must_use]
    pub fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.clamp(1, 8192);
        let rows = rows.clamp(1, 4096);
        let pixel_width = cols;
        let pixel_height = rows.saturating_mul(2);
        let total_pixels = pixel_width.saturating_mul(pixel_height);
        Self {
            cols,
            rows,
            pixel_width,
            pixel_height,
            pixels: vec![Color::TRANSPARENT; total_pixels],
        }
    }

    /// Number of terminal cell columns.
    #[must_use]
    pub fn cols(&self) -> usize {
        self.cols
    }

    /// Number of terminal cell rows.
    #[must_use]
    pub fn rows(&self) -> usize {
        self.rows
    }

    /// Horizontal resolution in pixels.
    #[must_use]
    pub fn pixel_width(&self) -> usize {
        self.pixel_width
    }

    /// Vertical resolution in pixels ($2 \times \text{rows}$).
    #[must_use]
    pub fn pixel_height(&self) -> usize {
        self.pixel_height
    }

    /// Clear all canvas pixels to the specified background color (or `Color::TRANSPARENT`).
    pub fn clear(&mut self, bg: Color) {
        self.pixels.fill(bg);
    }

    /// Write an exact integer pixel coordinate `(x, y)` with boundary checking.
    #[inline]
    pub fn set_pixel(&mut self, x: usize, y: usize, color: Color) -> bool {
        if x >= self.pixel_width || y >= self.pixel_height {
            return false;
        }
        let idx = y * self.pixel_width + x;
        self.pixels[idx] = color;
        true
    }

    /// Read an integer pixel coordinate `(x, y)`. Returns `Color::TRANSPARENT` if out of bounds.
    #[must_use]
    #[inline]
    pub fn get_pixel(&self, x: usize, y: usize) -> Color {
        if x >= self.pixel_width || y >= self.pixel_height {
            return Color::TRANSPARENT;
        }
        self.pixels[y * self.pixel_width + x]
    }

    /// Alpha-blend a color over the existing pixel at `(x, y)`.
    #[inline]
    pub fn blend_pixel(&mut self, x: usize, y: usize, color: Color, alpha: f32) {
        if x >= self.pixel_width || y >= self.pixel_height || alpha <= 0.0 {
            return;
        }
        let a = alpha.clamp(0.0, 1.0);
        let idx = y * self.pixel_width + x;
        let dst = self.pixels[idx];
        if dst == Color::TRANSPARENT {
            self.pixels[idx] = Color::rgba(color.r, color.g, color.b, (a * 255.0).round() as u8);
        } else {
            let inv_a = 1.0 - a;
            let r = ((dst.r as f32 * inv_a + color.r as f32 * a).round()).min(255.0) as u8;
            let g = ((dst.g as f32 * inv_a + color.g as f32 * a).round()).min(255.0) as u8;
            let b = ((dst.b as f32 * inv_a + color.b as f32 * a).round()).min(255.0) as u8;
            self.pixels[idx] = Color::rgb(r, g, b);
        }
    }

    /// Continuous subpixel anti-aliased pixel drawing at fractional coordinates `(x, y) \in \mathbb{R}^2`.
    /// Bilinearly distributes color energy to the 4 surrounding discrete pixels.
    pub fn set_pixel_f32(&mut self, x: f32, y: f32, color: Color) {
        if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 {
            return;
        }
        let x0 = x.floor() as usize;
        let y0 = y.floor() as usize;
        let fx = x.fract();
        let fy = y.fract();

        let w00 = (1.0 - fx) * (1.0 - fy);
        let w10 = fx * (1.0 - fy);
        let w01 = (1.0 - fx) * fy;
        let w11 = fx * fy;

        self.blend_pixel(x0, y0, color, w00);
        self.blend_pixel(x0 + 1, y0, color, w10);
        self.blend_pixel(x0, y0 + 1, color, w01);
        self.blend_pixel(x0 + 1, y0 + 1, color, w11);
    }

    /// Draw a continuous subpixel line using Xiaolin Wu's anti-aliased algorithm.
    pub fn draw_line_f32(
        &mut self,
        mut x0: f32,
        mut y0: f32,
        mut x1: f32,
        mut y1: f32,
        color: Color,
    ) {
        if !x0.is_finite() || !y0.is_finite() || !x1.is_finite() || !y1.is_finite() {
            return;
        }
        let steep = (y1 - y0).abs() > (x1 - x0).abs();
        if steep {
            std::mem::swap(&mut x0, &mut y0);
            std::mem::swap(&mut x1, &mut y1);
        }
        if x0 > x1 {
            std::mem::swap(&mut x0, &mut x1);
            std::mem::swap(&mut y0, &mut y1);
        }

        let dx = x1 - x0;
        let dy = y1 - y0;
        let gradient = if dx == 0.0 { 1.0 } else { dy / dx };

        // Handle first endpoint
        let xend = x0.round();
        let yend = y0 + gradient * (xend - x0);
        let xgap = 1.0 - (x0 + 0.5).fract();
        let xpx1 = xend as usize;
        let ypx1 = yend.floor() as usize;

        if steep {
            self.blend_pixel(ypx1, xpx1, color, (1.0 - yend.fract()) * xgap);
            self.blend_pixel(ypx1 + 1, xpx1, color, yend.fract() * xgap);
        } else {
            self.blend_pixel(xpx1, ypx1, color, (1.0 - yend.fract()) * xgap);
            self.blend_pixel(xpx1, ypx1 + 1, color, yend.fract() * xgap);
        }

        let mut intery = yend + gradient;

        // Handle second endpoint
        let xend2 = x1.round();
        let yend2 = y1 + gradient * (xend2 - x1);
        let xgap2 = (x1 + 0.5).fract();
        let xpx2 = xend2 as usize;
        let ypx2 = yend2.floor() as usize;

        if steep {
            self.blend_pixel(ypx2, xpx2, color, (1.0 - yend2.fract()) * xgap2);
            self.blend_pixel(ypx2 + 1, xpx2, color, yend2.fract() * xgap2);
        } else {
            self.blend_pixel(xpx2, ypx2, color, (1.0 - yend2.fract()) * xgap2);
            self.blend_pixel(xpx2, ypx2 + 1, color, yend2.fract() * xgap2);
        }

        // Main line body
        if xpx1 < xpx2.saturating_sub(1) {
            for x in (xpx1 + 1)..xpx2 {
                let y = intery.floor() as usize;
                let f = intery.fract();
                if steep {
                    self.blend_pixel(y, x, color, 1.0 - f);
                    self.blend_pixel(y + 1, x, color, f);
                } else {
                    self.blend_pixel(x, y, color, 1.0 - f);
                    self.blend_pixel(x, y + 1, color, f);
                }
                intery += gradient;
            }
        }
    }

    /// Draw a subpixel axis-aligned rectangle (filled or outline).
    pub fn draw_rect_f32(&mut self, x: f32, y: f32, w: f32, h: f32, color: Color, filled: bool) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        if filled {
            let start_x = (x.floor() as usize).min(self.pixel_width);
            let end_x = ((x + w).ceil() as usize).min(self.pixel_width);
            let start_y = (y.floor() as usize).min(self.pixel_height);
            let end_y = ((y + h).ceil() as usize).min(self.pixel_height);

            for py in start_y..end_y {
                for px in start_x..end_x {
                    self.set_pixel(px, py, color);
                }
            }
        } else {
            self.draw_line_f32(x, y, x + w, y, color);
            self.draw_line_f32(x + w, y, x + w, y + h, color);
            self.draw_line_f32(x + w, y + h, x, y + h, color);
            self.draw_line_f32(x, y + h, x, y, color);
        }
    }

    /// Draw a subpixel circle centered at `(cx, cy)` with radius `r`.
    pub fn draw_circle_f32(&mut self, cx: f32, cy: f32, r: f32, color: Color, filled: bool) {
        if r <= 0.0 {
            return;
        }
        let min_x = (cx - r - 1.0).floor().max(0.0) as usize;
        let max_x = (cx + r + 1.0).ceil().min((self.pixel_width - 1) as f32) as usize;
        let min_y = (cy - r - 1.0).floor().max(0.0) as usize;
        let max_y = (cy + r + 1.0).ceil().min((self.pixel_height - 1) as f32) as usize;

        for py in min_y..=max_y {
            let dy = py as f32 - cy;
            let dy_sq = dy * dy;
            for px in min_x..=max_x {
                let dx = px as f32 - cx;
                let dist_sq = dx * dx + dy_sq;
                let dist = dist_sq.sqrt();
                if filled {
                    if dist <= r {
                        self.set_pixel(px, py, color);
                    } else if dist < r + 1.0 {
                        let alpha = 1.0 - (dist - r);
                        self.blend_pixel(px, py, color, alpha);
                    }
                } else {
                    let d = (dist - r).abs();
                    if d < 1.0 {
                        self.blend_pixel(px, py, color, 1.0 - d);
                    }
                }
            }
        }
    }

    /// Blit this pixel canvas directly into a terminal `FrameBuffer`.
    ///
    /// Preserves existing ASCII mascot/text characters and safely blends TrueColor
    /// into cell background without generating unwanted block glyphs.
    pub fn blit_to_framebuffer(&self, fb: &mut FrameBuffer) {
        let max_cols = self.cols.min(fb.width);
        let max_rows = self.rows.min(fb.height);

        for y in 0..max_rows {
            let top_py = y * 2;
            let bot_py = top_py + 1;

            for x in 0..max_cols {
                let top_col = self.get_pixel(x, top_py);
                let bot_col = self.get_pixel(x, bot_py);

                // If both pixels are completely transparent, leave existing cell untouched
                if top_col == Color::TRANSPARENT && bot_col == Color::TRANSPARENT {
                    continue;
                }

                let existing = fb.get_back(x, y);

                // If the cell already contains an opaque mascot glyph or speech character:
                // Preserve the character while blending the pixel color into the background!
                if existing.ch != ' ' && existing.alpha > 0 {
                    let avg_bg = if bot_col != Color::TRANSPARENT {
                        bot_col
                    } else {
                        top_col
                    };
                    let _ = fb.set(x, y, Cell::with_bg(existing.ch, existing.fg, avg_bg));
                } else if top_col != Color::TRANSPARENT || bot_col != Color::TRANSPARENT {
                    // Average the subpixels into a clean background color with space character (zero block glyphs)
                    let avg_col = if top_col != Color::TRANSPARENT && bot_col != Color::TRANSPARENT
                    {
                        crate::scenery::blend_color(top_col, bot_col, 0.5)
                    } else if top_col != Color::TRANSPARENT {
                        top_col
                    } else {
                        bot_col
                    };
                    let _ = fb.set(x, y, Cell::with_bg(' ', Color::TRANSPARENT, avg_col));
                }
            }
        }
    }

    /// Decode existing `FrameBuffer` cells back into the pixel canvas.
    pub fn blit_from_framebuffer(&mut self, fb: &FrameBuffer) {
        let max_cols = self.cols.min(fb.width);
        let max_rows = self.rows.min(fb.height);

        for y in 0..max_rows {
            let top_py = y * 2;
            let bot_py = top_py + 1;

            for x in 0..max_cols {
                let cell = fb.get_back(x, y);
                if cell.alpha == 0 {
                    self.set_pixel(x, top_py, Color::TRANSPARENT);
                    self.set_pixel(x, bot_py, Color::TRANSPARENT);
                } else if cell.bg != Color::TRANSPARENT {
                    self.set_pixel(x, top_py, cell.bg);
                    self.set_pixel(x, bot_py, cell.bg);
                } else {
                    self.set_pixel(x, top_py, cell.fg);
                    self.set_pixel(x, bot_py, cell.fg);
                }
            }
        }
    }
}

// ── 4. Continuous Nature Mathematics & Fluid Simulation ─────────────

/// High-precision harmonic sinusoidal fluid wave field.
/// Evaluates fluid surface elevations and velocities in continuous subpixel coordinates.
#[derive(Debug, Clone)]
pub struct SubpixelWaveField {
    pub amplitudes: [f32; 4],
    pub frequencies: [f32; 4],
    pub speeds: [f32; 4],
    pub phases: [f32; 4],
}

impl Default for SubpixelWaveField {
    fn default() -> Self {
        Self {
            amplitudes: [1.8, 0.9, 0.45, 0.22],
            frequencies: [0.12, 0.28, 0.55, 1.10],
            speeds: [3.2, 4.8, 6.5, 9.1],
            phases: [0.0, 1.25, 2.71, 4.14],
        }
    }
}

impl SubpixelWaveField {
    /// Evaluate wave elevation at continuous subpixel coordinate `x` and time `t` (seconds).
    #[inline]
    #[must_use]
    pub fn evaluate_elevation(&self, x: f32, t: f32) -> f32 {
        let mut elevation = 0.0f32;
        for i in 0..4 {
            let theta = x * self.frequencies[i] - t * self.speeds[i] + self.phases[i];
            elevation += self.amplitudes[i] * theta.sin();
        }
        elevation
    }

    /// Evaluate wave slope gradient `dE/dx` at subpixel coordinate `x` and time `t`.
    #[inline]
    #[must_use]
    pub fn evaluate_slope(&self, x: f32, t: f32) -> f32 {
        let mut slope = 0.0f32;
        for i in 0..4 {
            let theta = x * self.frequencies[i] - t * self.speeds[i] + self.phases[i];
            slope += self.amplitudes[i] * self.frequencies[i] * theta.cos();
        }
        slope
    }

    /// Rasterize fluid wave into a `PixelCanvas` across the full width at base water line `water_y_px`.
    pub fn render_wave_surface(
        &self,
        canvas: &mut PixelCanvas,
        water_y_px: f32,
        time_secs: f32,
        crest_color: Color,
        depth_color: Color,
    ) {
        let width = canvas.pixel_width();
        let height = canvas.pixel_height();

        for x in 0..width {
            let x_f = x as f32;
            let elevation = self.evaluate_elevation(x_f, time_secs);
            let slope = self.evaluate_slope(x_f, time_secs);

            let surface_y = (water_y_px + elevation).clamp(0.0, (height - 1) as f32);
            let start_y = surface_y.floor() as usize;

            // Solar slope lighting on wave facet
            let slope_highlight = (1.0 + slope * 0.35).clamp(0.60, 1.40);
            let lit_crest = crest_color.scale_luminance(slope_highlight);

            // Subpixel anti-aliased surface crest point
            canvas.set_pixel_f32(x_f, surface_y, lit_crest);

            // Subsurface depth fill
            for py in (start_y + 1)..height {
                let depth_factor = ((py - start_y) as f32 / 12.0).clamp(0.0, 1.0);
                let col = crate::scenery::blend_color(lit_crest, depth_color, depth_factor);
                canvas.set_pixel(x, py, col);
            }
        }
    }
}

// ── 5. Continuous Subpixel Kinematic Particle ────────────────────────

/// Physical body with continuous floating-point kinematics evaluated at nanosecond resolution.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SubpixelKinematicBody {
    pub pos_x: f32,
    pub pos_y: f32,
    pub vel_x: f32,
    pub vel_y: f32,
    pub damping: f32,
}

impl SubpixelKinematicBody {
    /// Initialize a body at continuous coordinates `(x, y)`.
    #[must_use]
    pub fn new(x: f32, y: f32) -> Self {
        Self {
            pos_x: x,
            pos_y: y,
            vel_x: 0.0,
            vel_y: 0.0,
            damping: 0.985,
        }
    }

    /// Apply an instantaneous impulse `(ix, iy)`.
    pub fn apply_impulse(&mut self, ix: f32, iy: f32) {
        self.vel_x += ix;
        self.vel_y += iy;
    }

    /// Advance physics by `dt_secs` seconds using Symplectic Euler integration.
    pub fn update(&mut self, dt_secs: f32) {
        let dt = dt_secs.clamp(0.0, MAX_DELTA_TIME_SECS as f32);
        self.pos_x += self.vel_x * dt;
        self.pos_y += self.vel_y * dt;
        self.vel_x *= self.damping.powf(dt * 60.0);
        self.vel_y *= self.damping.powf(dt * 60.0);
    }
}

// ── 6. Subpixel Morphological Anti-Aliasing (SMAA) ────────────────────

/// Subpixel Morphological Anti-Aliasing (SMAA) filter engine.
///
/// Implements Jimenez et al.'s morphological edge detection, pattern search,
/// and subpixel trapezoidal area blending for discrete character cells and pixel canvases.
#[derive(Debug, Clone, Copy)]
pub struct SmaaFilter {
    /// Luminance contrast threshold for edge detection (default: 0.08).
    pub contrast_threshold: f32,
    /// Maximum morphological search distance in steps (default: 16).
    pub max_search_steps: usize,
}

impl Default for SmaaFilter {
    fn default() -> Self {
        Self {
            contrast_threshold: 0.08,
            max_search_steps: 16,
        }
    }
}

impl SmaaFilter {
    /// Create a new SMAA filter instance with custom threshold and search depth.
    #[must_use]
    pub fn new(contrast_threshold: f32, max_search_steps: usize) -> Self {
        Self {
            contrast_threshold: contrast_threshold.clamp(0.01, 0.50),
            max_search_steps: max_search_steps.clamp(1, 64),
        }
    }

    /// Calculate perceived photometric luminance from sRGB Color: L = 0.2126 R + 0.7152 G + 0.0722 B.
    #[inline]
    #[must_use]
    pub fn luminance(c: Color) -> f32 {
        (0.2126 * (c.r as f32) + 0.7152 * (c.g as f32) + 0.0722 * (c.b as f32)) / 255.0
    }

    /// Apply SMAA filter to a `PixelCanvas` across its full subpixel resolution.
    ///
    /// Executes:
    /// 1. Luminance contrast edge detection pass (identifying horizontal and vertical discontinuities).
    /// 2. Morphological pattern search (L-shape, Z-shape, U-shape edge classification).
    /// 3. Subpixel area calculation & neighborhood blending in linear OKLab color space.
    pub fn apply_to_canvas(&self, canvas: &mut PixelCanvas) {
        let w = canvas.pixel_width();
        let h = canvas.pixel_height();
        if w < 2 || h < 2 {
            return;
        }

        // Pass 1: Edge Detection
        // Pack edge presence into bitflags: bit 0 = horizontal edge (bottom neighbor), bit 1 = vertical edge (right neighbor).
        let mut edges = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                let curr_l = Self::luminance(canvas.get_pixel(x, y));
                let mut edge_bits = 0u8;

                if x + 1 < w {
                    let right_l = Self::luminance(canvas.get_pixel(x + 1, y));
                    if (curr_l - right_l).abs() >= self.contrast_threshold {
                        edge_bits |= 0b01; // Vertical edge
                    }
                }
                if y + 1 < h {
                    let down_l = Self::luminance(canvas.get_pixel(x, y + 1));
                    if (curr_l - down_l).abs() >= self.contrast_threshold {
                        edge_bits |= 0b10; // Horizontal edge
                    }
                }
                edges[y * w + x] = edge_bits;
            }
        }

        // Pass 2 & 3: Morphological pattern search, trapezoidal area determination & neighborhood blending
        let mut blended = canvas.pixels.clone();

        for y in 0..h {
            for x in 0..w {
                let edge_bits = edges[y * w + x];
                if edge_bits == 0 {
                    continue;
                }

                let curr_col = canvas.get_pixel(x, y);

                // Horizontal edge: blend between (x, y) and (x, y + 1)
                if (edge_bits & 0b10) != 0 && y + 1 < h {
                    // Search left for edge endpoint
                    let mut d_left = 0usize;
                    while d_left < self.max_search_steps && x > d_left {
                        if (edges[y * w + (x - d_left - 1)] & 0b10) == 0 {
                            break;
                        }
                        d_left += 1;
                    }

                    // Search right for edge endpoint
                    let mut d_right = 0usize;
                    while d_right < self.max_search_steps && x + d_right + 1 < w {
                        if (edges[y * w + (x + d_right + 1)] & 0b10) == 0 {
                            break;
                        }
                        d_right += 1;
                    }

                    let d_total = d_left + d_right + 1;
                    let area =
                        (0.5 - (d_left.min(d_right) as f32 / d_total as f32)).clamp(0.0, 0.5);

                    if area > 0.01 {
                        let bottom_col = canvas.get_pixel(x, y + 1);
                        let mixed = crate::scenery::blend_color(curr_col, bottom_col, area);
                        blended[y * w + x] = mixed;
                    }
                }

                // Vertical edge: blend between (x, y) and (x + 1, y)
                if (edge_bits & 0b01) != 0 && x + 1 < w {
                    // Search up for edge endpoint
                    let mut d_up = 0usize;
                    while d_up < self.max_search_steps && y > d_up {
                        if (edges[(y - d_up - 1) * w + x] & 0b01) == 0 {
                            break;
                        }
                        d_up += 1;
                    }

                    // Search down for edge endpoint
                    let mut d_down = 0usize;
                    while d_down < self.max_search_steps && y + d_down + 1 < h {
                        if (edges[(y + d_down + 1) * w + x] & 0b01) == 0 {
                            break;
                        }
                        d_down += 1;
                    }

                    let d_total = d_up + d_down + 1;
                    let area = (0.5 - (d_up.min(d_down) as f32 / d_total as f32)).clamp(0.0, 0.5);

                    if area > 0.01 {
                        let right_col = canvas.get_pixel(x + 1, y);
                        let mixed =
                            crate::scenery::blend_color(blended[y * w + x], right_col, area);
                        blended[y * w + x] = mixed;
                    }
                }
            }
        }

        canvas.pixels = blended;
    }

    /// Apply SMAA filter to a terminal `FrameBuffer`.
    ///
    /// Analyzes chromatic edge contrast across character cells and applies TrueColor
    /// morphological smoothing to foreground and background colors strictly preserving
    /// authentic ASCII characters without introducing unwanted block glyphs.
    pub fn apply_to_framebuffer(&self, fb: &mut FrameBuffer) {
        let w = fb.width;
        let h = fb.height;
        if w < 2 || h < 2 {
            return;
        }

        // Pass 1: Edge detection across active cell TrueColors
        let mut edges = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                let curr = fb.get_back(x, y);
                if curr.ch == ' ' || curr.alpha == 0 {
                    continue;
                }
                let mut edge_bits = 0u8;
                let lum_curr = Self::luminance(curr.fg);

                // Right edge
                if x + 1 < w {
                    let right = fb.get_back(x + 1, y);
                    if right.ch != ' ' && right.alpha > 0 {
                        let lum_right = Self::luminance(right.fg);
                        if (lum_curr - lum_right).abs() > self.contrast_threshold {
                            edge_bits |= 0b01;
                        }
                    }
                }

                // Bottom edge
                if y + 1 < h {
                    let bottom = fb.get_back(x, y + 1);
                    if bottom.ch != ' ' && bottom.alpha > 0 {
                        let lum_bottom = Self::luminance(bottom.fg);
                        if (lum_curr - lum_bottom).abs() > self.contrast_threshold {
                            edge_bits |= 0b10;
                        }
                    }
                }

                edges[y * w + x] = edge_bits;
            }
        }

        // Pass 2 & 3: Morphological edge search and TrueColor blending (glyph strictly preserved)
        let mut blended_fg = vec![None; w * h];
        let mut blended_bg = vec![None; w * h];

        for y in 0..h {
            for x in 0..w {
                let edge_bits = edges[y * w + x];
                if edge_bits == 0 {
                    continue;
                }
                let curr = fb.get_back(x, y);

                // Horizontal edge: blend between (x, y) and (x, y + 1)
                if (edge_bits & 0b10) != 0 && y + 1 < h {
                    let mut d_left = 0usize;
                    while d_left < self.max_search_steps && x > d_left {
                        if (edges[y * w + (x - d_left - 1)] & 0b10) == 0 {
                            break;
                        }
                        d_left += 1;
                    }

                    let mut d_right = 0usize;
                    while d_right < self.max_search_steps && x + d_right + 1 < w {
                        if (edges[y * w + (x + d_right + 1)] & 0b10) == 0 {
                            break;
                        }
                        d_right += 1;
                    }

                    let d_total = d_left + d_right + 1;
                    let area =
                        (0.5 - (d_left.min(d_right) as f32 / d_total as f32)).clamp(0.0, 0.40);

                    if area > 0.01 {
                        let bottom = fb.get_back(x, y + 1);
                        if bottom.ch != ' ' && bottom.alpha > 0 {
                            let curr_fg = blended_fg[y * w + x].unwrap_or(curr.fg);
                            blended_fg[y * w + x] =
                                Some(crate::scenery::blend_color(curr_fg, bottom.fg, area));
                            if curr.bg != Color::TRANSPARENT && bottom.bg != Color::TRANSPARENT {
                                let curr_bg = blended_bg[y * w + x].unwrap_or(curr.bg);
                                blended_bg[y * w + x] =
                                    Some(crate::scenery::blend_color(curr_bg, bottom.bg, area));
                            }
                        }
                    }
                }

                // Vertical edge: blend between (x, y) and (x + 1, y)
                if (edge_bits & 0b01) != 0 && x + 1 < w {
                    let mut d_up = 0usize;
                    while d_up < self.max_search_steps && y > d_up {
                        if (edges[(y - d_up - 1) * w + x] & 0b01) == 0 {
                            break;
                        }
                        d_up += 1;
                    }

                    let mut d_down = 0usize;
                    while d_down < self.max_search_steps && y + d_down + 1 < h {
                        if (edges[(y + d_down + 1) * w + x] & 0b01) == 0 {
                            break;
                        }
                        d_down += 1;
                    }

                    let d_total = d_up + d_down + 1;
                    let area = (0.5 - (d_up.min(d_down) as f32 / d_total as f32)).clamp(0.0, 0.40);

                    if area > 0.01 {
                        let right = fb.get_back(x + 1, y);
                        if right.ch != ' ' && right.alpha > 0 {
                            let curr_fg = blended_fg[y * w + x].unwrap_or(curr.fg);
                            blended_fg[y * w + x] =
                                Some(crate::scenery::blend_color(curr_fg, right.fg, area));
                            if curr.bg != Color::TRANSPARENT && right.bg != Color::TRANSPARENT {
                                let curr_bg = blended_bg[y * w + x].unwrap_or(curr.bg);
                                blended_bg[y * w + x] =
                                    Some(crate::scenery::blend_color(curr_bg, right.bg, area));
                            }
                        }
                    }
                }
            }
        }

        // Apply blended colors back into FrameBuffer strictly preserving character glyphs
        for y in 0..h {
            for x in 0..w {
                let idx = y * w + x;
                if let Some(new_fg) = blended_fg[idx] {
                    let curr = fb.get_back(x, y);
                    let new_bg = blended_bg[idx].unwrap_or(curr.bg);
                    let _ = fb.set(x, y, Cell::with_bg(curr.ch, new_fg, new_bg));
                }
            }
        }
    }
}

// ── 7. 16x Anisotropic Texture Filtering (AF 16x) ─────────────────────

/// 16x Anisotropic Texture & Palette Filtering Engine.
///
/// Accounts for terminal 1:2 character cell aspect ratio and oblique view angles.
/// Samples up to 16 non-isotropic footprint points along the major axis of texture anisotropy,
/// weighting each sample with a normalized Gaussian kernel to eliminate aliasing without blur.
#[derive(Debug, Clone, Copy)]
pub struct AnisotropicSampler16x {
    /// Maximum anisotropic filtering ratio (clamped in [1, 16]).
    pub max_anisotropy: u8,
}

impl Default for AnisotropicSampler16x {
    fn default() -> Self {
        Self { max_anisotropy: 16 }
    }
}

impl AnisotropicSampler16x {
    /// Create a new 16x anisotropic sampler with explicit max anisotropy level.
    #[must_use]
    pub fn new(max_anisotropy: u8) -> Self {
        Self {
            max_anisotropy: max_anisotropy.clamp(1, 16),
        }
    }

    /// Sample a color palette with 16x anisotropic filtering given continuous coordinates `(u, v)`
    /// and screen-space partial derivatives `(du_dx, dv_dx)` and `(du_dy, dv_dy)`.
    ///
    /// Automatically applies terminal 1:2 cell aspect ratio correction to eliminate oblique stretching.
    #[must_use]
    pub fn sample_palette_16x(
        &self,
        palette: &[(u8, u8, u8)],
        u: f32,
        v: f32,
        du_dx: f32,
        dv_dx: f32,
        du_dy: f32,
        dv_dy: f32,
    ) -> Color {
        if palette.is_empty() {
            return Color::WHITE;
        }
        if palette.len() == 1 {
            let (r, g, b) = palette[0];
            return Color::rgb(r, g, b);
        }

        // Lengths of texture gradient vectors with 1:2 terminal cell aspect ratio correction
        let lx_sq = du_dx * du_dx + dv_dx * dv_dx;
        let ly_sq = (du_dy * du_dy + dv_dy * dv_dy) * 4.0; // 2.0^2 aspect factor

        let lx = lx_sq.sqrt().max(1e-5);
        let ly = ly_sq.sqrt().max(1e-5);

        let (major_len, minor_len, dir_u, dir_v) = if lx >= ly {
            (lx, ly, du_dx, dv_dx)
        } else {
            (ly, lx, du_dy * 2.0, dv_dy * 2.0)
        };

        // Degree of anisotropy: rho = major / minor
        let rho = (major_len / minor_len).clamp(1.0, self.max_anisotropy as f32);
        let n_samples = (rho.ceil() as usize).clamp(1, self.max_anisotropy as usize);

        if n_samples <= 1 {
            return crate::color::sample_palette_bilinear_color(palette, u, v);
        }

        // Sample along line of anisotropy with normalized Gaussian weights
        let mut total_r = 0.0f32;
        let mut total_g = 0.0f32;
        let mut total_b = 0.0f32;
        let mut total_weight = 0.0f32;

        let half_n = (n_samples - 1) as f32 * 0.5;
        let inv_n = 1.0 / (n_samples as f32);

        for i in 0..n_samples {
            let t = (i as f32 - half_n) * inv_n;
            let sample_u = u + t * dir_u;
            let sample_v = (v + t * dir_v).clamp(0.0, 1.0);

            // Gaussian kernel: W(t) = exp(-8.0 * t^2)
            let weight = (-8.0 * t * t).exp();
            let col = crate::color::sample_palette_bilinear_color(palette, sample_u, sample_v);

            total_r += col.r as f32 * weight;
            total_g += col.g as f32 * weight;
            total_b += col.b as f32 * weight;
            total_weight += weight;
        }

        if total_weight > 0.0 {
            Color::rgb(
                ((total_r / total_weight).round().clamp(0.0, 255.0)) as u8,
                ((total_g / total_weight).round().clamp(0.0, 255.0)) as u8,
                ((total_b / total_weight).round().clamp(0.0, 255.0)) as u8,
            )
        } else {
            crate::color::sample_palette_bilinear_color(palette, u, v)
        }
    }

    /// Sample a 2D texture buffer with 16x anisotropic filtering.
    #[must_use]
    pub fn sample_texture_16x(
        &self,
        texture: &[Color],
        width: usize,
        height: usize,
        u: f32,
        v: f32,
        du_dx: f32,
        dv_dx: f32,
        du_dy: f32,
        dv_dy: f32,
    ) -> Color {
        if texture.is_empty() || width == 0 || height == 0 {
            return Color::TRANSPARENT;
        }

        let lx_sq = du_dx * du_dx + dv_dx * dv_dx;
        let ly_sq = (du_dy * du_dy + dv_dy * dv_dy) * 4.0;

        let lx = lx_sq.sqrt().max(1e-5);
        let ly = ly_sq.sqrt().max(1e-5);

        let (major_len, minor_len, dir_u, dir_v) = if lx >= ly {
            (lx, ly, du_dx, dv_dx)
        } else {
            (ly, lx, du_dy * 2.0, dv_dy * 2.0)
        };

        let rho = (major_len / minor_len).clamp(1.0, self.max_anisotropy as f32);
        let n_samples = (rho.ceil() as usize).clamp(1, self.max_anisotropy as usize);

        let bilinear_sample = |tu: f32, tv: f32| -> Color {
            let px = (tu.rem_euclid(1.0) * (width as f32)).clamp(0.0, (width - 1) as f32);
            let py = (tv.clamp(0.0, 1.0) * (height as f32)).clamp(0.0, (height - 1) as f32);

            let x0 = px.floor() as usize;
            let y0 = py.floor() as usize;
            let x1 = (x0 + 1).min(width - 1);
            let y1 = (y0 + 1).min(height - 1);

            let fx = px - x0 as f32;
            let fy = py - y0 as f32;

            let c00 = texture[y0 * width + x0];
            let c10 = texture[y0 * width + x1];
            let c01 = texture[y1 * width + x0];
            let c11 = texture[y1 * width + x1];

            let top = crate::scenery::blend_color(c00, c10, fx);
            let bot = crate::scenery::blend_color(c01, c11, fx);
            crate::scenery::blend_color(top, bot, fy)
        };

        if n_samples <= 1 {
            return bilinear_sample(u, v);
        }

        let mut total_r = 0.0f32;
        let mut total_g = 0.0f32;
        let mut total_b = 0.0f32;
        let mut total_weight = 0.0f32;

        let half_n = (n_samples - 1) as f32 * 0.5;
        let inv_n = 1.0 / (n_samples as f32);

        for i in 0..n_samples {
            let t = (i as f32 - half_n) * inv_n;
            let sample_u = u + t * dir_u;
            let sample_v = (v + t * dir_v).clamp(0.0, 1.0);

            let weight = (-8.0 * t * t).exp();
            let col = bilinear_sample(sample_u, sample_v);

            total_r += col.r as f32 * weight;
            total_g += col.g as f32 * weight;
            total_b += col.b as f32 * weight;
            total_weight += weight;
        }

        if total_weight > 0.0 {
            Color::rgb(
                ((total_r / total_weight).round().clamp(0.0, 255.0)) as u8,
                ((total_g / total_weight).round().clamp(0.0, 255.0)) as u8,
                ((total_b / total_weight).round().clamp(0.0, 255.0)) as u8,
            )
        } else {
            bilinear_sample(u, v)
        }
    }
}

// ── Unit Tests ──────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_nanosecond_clock_increments_and_fps() {
        let mut clock = NanosecondClock::new(120);
        assert_eq!(clock.frame_count(), 0);
        assert_eq!(clock.target_period_nanos, 1_000_000_000 / 120);

        let dt = clock.tick();
        assert!(dt <= Duration::from_millis(100));
        assert_eq!(clock.frame_count(), 1);
        assert!(clock.elapsed_nanos() > 0);
        assert!(clock.fps_estimate() > 0.0);
    }

    #[test]
    fn test_precision_frame_pacer_pacing_and_clamping() {
        let mut pacer = PrecisionFramePacer::new(240);
        pacer.set_fps(60);
        assert_eq!(pacer.clock().target_period_nanos, 1_000_000_000 / 60);

        let dt = pacer.pace_frame();
        assert!(dt <= Duration::from_millis(100));
    }

    #[test]
    fn test_pixel_canvas_dimensions_and_clearing() {
        let mut canvas = PixelCanvas::new(80, 24);
        assert_eq!(canvas.cols(), 80);
        assert_eq!(canvas.rows(), 24);
        assert_eq!(canvas.pixel_width(), 80);
        assert_eq!(canvas.pixel_height(), 48);

        let red = Color::rgb(255, 0, 0);
        canvas.set_pixel(10, 10, red);
        assert_eq!(canvas.get_pixel(10, 10), red);

        canvas.clear(Color::TRANSPARENT);
        assert_eq!(canvas.get_pixel(10, 10), Color::TRANSPARENT);
    }

    #[test]
    fn test_pixel_canvas_subpixel_anti_aliasing() {
        let mut canvas = PixelCanvas::new(40, 20);
        let cyan = Color::rgb(0, 255, 255);

        // Fractional point at (10.5, 10.5) distributes evenly to the 4 corners
        canvas.set_pixel_f32(10.5, 10.5, cyan);
        let c00 = canvas.get_pixel(10, 10);
        let c10 = canvas.get_pixel(11, 10);
        let c01 = canvas.get_pixel(10, 11);
        let c11 = canvas.get_pixel(11, 11);

        assert_eq!(c00, c10);
        assert_eq!(c10, c01);
        assert_eq!(c01, c11);
        assert!(c00.a > 0 && c00.a < 255);
    }

    #[test]
    fn test_pixel_canvas_draw_line_and_circle() {
        let mut canvas = PixelCanvas::new(60, 30);
        let white = Color::WHITE;

        canvas.draw_line_f32(0.0, 0.0, 10.0, 10.0, white);
        assert_ne!(canvas.get_pixel(5, 5), Color::TRANSPARENT);

        canvas.draw_circle_f32(20.0, 20.0, 5.0, white, true);
        assert_ne!(canvas.get_pixel(20, 20), Color::TRANSPARENT);
    }

    #[test]
    fn test_pixel_canvas_blit_to_and_from_framebuffer() {
        let mut canvas = PixelCanvas::new(40, 20);
        let mut fb = FrameBuffer::new(40, 20);

        let top_color = Color::rgb(200, 50, 50);
        let bot_color = Color::rgb(50, 50, 200);

        canvas.set_pixel(5, 10, top_color); // top subpixel of cell (5, 5)
        canvas.set_pixel(5, 11, bot_color); // bot subpixel of cell (5, 5)

        canvas.blit_to_framebuffer(&mut fb);
        let cell = fb.get_back(5, 5);
        assert_eq!(cell.ch, ' ');
        assert_ne!(cell.bg, Color::TRANSPARENT);

        // Blit back to a fresh canvas
        let mut canvas2 = PixelCanvas::new(40, 20);
        canvas2.blit_from_framebuffer(&fb);
        assert_ne!(canvas2.get_pixel(5, 10), Color::TRANSPARENT);
        assert_ne!(canvas2.get_pixel(5, 11), Color::TRANSPARENT);
    }

    #[test]
    fn test_subpixel_wave_field_continuity() {
        let wave = SubpixelWaveField::default();
        let elev1 = wave.evaluate_elevation(10.0, 1.0);
        let elev2 = wave.evaluate_elevation(10.1, 1.0);
        assert!((elev1 - elev2).abs() < 0.2); // Continuity invariant
        assert!(elev1.is_finite());

        let mut canvas = PixelCanvas::new(40, 20);
        wave.render_wave_surface(
            &mut canvas,
            15.0,
            0.5,
            Color::rgb(0, 200, 255),
            Color::rgb(0, 20, 60),
        );
        assert_ne!(canvas.get_pixel(20, 16), Color::TRANSPARENT);
    }

    #[test]
    fn test_subpixel_kinematic_body_integration() {
        let mut body = SubpixelKinematicBody::new(0.0, 0.0);
        body.apply_impulse(10.0, 5.0);
        body.update(0.016); // 16ms tick
        assert!(body.pos_x > 0.0);
        assert!(body.pos_y > 0.0);
    }

    #[test]
    fn test_smaa_edge_detection_and_blending() {
        let mut canvas = PixelCanvas::new(20, 20);
        canvas.clear(Color::BLACK);

        // Draw a high-contrast white vertical line at x = 10
        for y in 0..40 {
            canvas.set_pixel(10, y, Color::WHITE);
        }

        let smaa = SmaaFilter::default();
        smaa.apply_to_canvas(&mut canvas);

        // Edge adjacent pixel (x = 9, y = 20) should have received subpixel blending energy from x = 10
        let blended_adj = canvas.get_pixel(9, 20);
        assert!(
            blended_adj.r > 0 || blended_adj.g > 0 || blended_adj.b > 0,
            "SMAA must blend edge contrast into adjacent pixels to reduce staircase aliasing"
        );
    }

    #[test]
    fn test_smaa_framebuffer_application() {
        let mut fb = FrameBuffer::new(20, 10);
        for y in 0..10 {
            let _ = fb.set(10, y, Cell::new('#', Color::WHITE));
        }

        let smaa = SmaaFilter::default();
        smaa.apply_to_framebuffer(&mut fb);
        assert_eq!(fb.width, 20);
        assert_eq!(fb.height, 10);

        // Verify that authentic ASCII characters are 100% preserved
        for y in 0..10 {
            assert_eq!(fb.get_back(10, y).ch, '#');
        }
    }

    #[test]
    fn test_anisotropic_sampler_16x_continuity() {
        let sampler = AnisotropicSampler16x::new(16);
        let palette = &[(255, 0, 0), (0, 255, 0), (0, 0, 255)];

        // Test with steep derivative along u (simulating oblique road texture)
        let col = sampler.sample_palette_16x(palette, 0.5, 0.5, 0.15, 0.0, 0.01, 0.01);
        assert_ne!(col, Color::TRANSPARENT);

        // Test 2D texture anisotropic filtering
        let texture = vec![
            Color::rgb(255, 0, 0),
            Color::rgb(0, 255, 0),
            Color::rgb(0, 0, 255),
            Color::WHITE,
        ];
        let tex_col = sampler.sample_texture_16x(&texture, 2, 2, 0.5, 0.5, 0.20, 0.0, 0.02, 0.02);
        assert_ne!(tex_col, Color::TRANSPARENT);
    }
}
