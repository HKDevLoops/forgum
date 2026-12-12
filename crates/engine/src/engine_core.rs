//! 3-thread engine core (SIM / RENDER / CONTROL).
//!
//! This module implements the multi-threaded engine architecture specified in
//! `brain/11-ENGINE-INTERNALS-V2.md` §1. The three threads communicate via
//! `crossbeam-channel` with no shared mutable state outside the channels.
//!
//! **Thread topology:**
//! - **CONTROL thread** (main thread): signal-hook, control socket, NO tty reads.
//!   Pushes `ControlMsg` onto an unbounded channel to the SIM thread.
//! - **SIM thread** (spawned): owns `back` buffer, particles, DNA, effect.
//!   Runs a fixed-timestep accumulator. Ships `Arc<Frame>` to RENDER.
//! - **RENDER thread** (spawned): owns `front` buffer + Renderer trait.
//!   Receives `Arc<Frame>`, computes damage, emits ANSI.
//!
//! Invariants enforced:
//! 1. No input reads in CONTROL thread (CI grep: `event::poll`/`event::read` absent).
//! 2. SIM thread never touches stdout.
//! 3. RENDER thread never mutates simulation state.
//! 4. Backpressure via `bounded(2)` — SIM can't outrun RENDER by > 1 frame.

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crossbeam_channel::{bounded, unbounded, Receiver, Sender};
use forgum_platform::{OutputHandle, ShutdownFlag};

use crate::control_socket::ControlCmd;
use crate::dna::CowDna;
use crate::effects;
use crate::framebuffer::{Cell, FrameBuffer};
use crate::protocol::SceneConfig;
use crate::renderer::{self, Renderer};
use crate::scheduler::Scheduler;

// ── Global singletons (Phase 1.8) ─────────────────────────────────

/// Global frame counter — no lock, Relaxed ordering.
pub static FRAME_COUNT: AtomicU64 = AtomicU64::new(0);

/// Global particle spawn counter — no lock, Relaxed ordering.
pub static SPAWN_COUNT: AtomicU64 = AtomicU64::new(0);

/// Terminal capabilities — probed lazily on first access via OnceLock.
static TERM_CAPS: OnceLock<forgum_platform::TerminalCapabilities> = OnceLock::new();

/// Resettable particle pool — cleared on resize, taken on shutdown.
static PARTICLE_POOL: LazyLock<Mutex<Option<crate::particles::ParticlePool>>> =
    LazyLock::new(|| Mutex::new(None));

/// Get or probe terminal capabilities (DCL via OnceLock).
pub fn term_caps() -> &'static forgum_platform::TerminalCapabilities {
    TERM_CAPS.get_or_init(forgum_platform::TerminalCapabilities::probe)
}

/// Get a reference to the global particle pool.
pub fn particle_pool() -> &'static Mutex<Option<crate::particles::ParticlePool>> {
    &PARTICLE_POOL
}

// ── Channel messages ───────────────────────────────────────────────

/// Messages from the CONTROL thread to the SIM thread.
#[derive(Debug)]
pub enum ControlMsg {
    Stop,
    Pause,
    Resume,
    Effect(String),
    Speed(f32),
    Cow(String),
    Text(String),
    Think(String),
    Eyes(String),
    Tongue(String),
    ColorMode(String),
    Resize { cols: u16, rows: u16 },
}

/// A snapshot of the simulation state shipped from SIM → RENDER.
#[derive(Debug, Clone)]
pub struct Frame {
    pub cells: Vec<Cell>,
    pub damage: Vec<(usize, usize)>,
    pub cols: usize,
    pub rows: usize,
    pub full_redraw: bool,
}

// ── 240Hz Liquid Frame Governor (ANIM-001 / ANIM-002) ──────────────

pub const FIXED_SIM_DT: f64 = 1.0 / 120.0; // Fixed 120Hz physics integration step
pub const MAX_FRAME_TIME: f64 = 0.25; // Spiral-of-death clamp
pub const SPIN_WINDOW: Duration = Duration::from_micros(1500); // 1.5ms spin-wait margin

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SimSnapshot {
    pub x: f64,
    pub y: f64,
    pub stride_phase: f64, // normalized [0.0, 1.0)
    pub rig_phase: f64,    // angle [0.0, 2π)
}

impl SimSnapshot {
    #[must_use]
    pub fn interpolate(prev: Self, curr: Self, alpha: f64) -> Self {
        let alpha = alpha.clamp(0.0, 1.0);

        // Circular shortest-arc interpolation for stride_phase in [0.0, 1.0)
        let mut diff_stride = curr.stride_phase - prev.stride_phase;
        if diff_stride > 0.5 {
            diff_stride -= 1.0;
        } else if diff_stride < -0.5 {
            diff_stride += 1.0;
        }
        let interp_stride = (prev.stride_phase + diff_stride * alpha).rem_euclid(1.0);

        // Circular shortest-arc interpolation for rig_phase in [0.0, 2π)
        use std::f64::consts::TAU;
        let mut diff_rig = curr.rig_phase - prev.rig_phase;
        while diff_rig > std::f64::consts::PI {
            diff_rig -= TAU;
        }
        while diff_rig < -std::f64::consts::PI {
            diff_rig += TAU;
        }
        let interp_rig = (prev.rig_phase + diff_rig * alpha).rem_euclid(TAU);

        Self {
            x: prev.x + (curr.x - prev.x) * alpha,
            y: prev.y + (curr.y - prev.y) * alpha,
            stride_phase: interp_stride,
            rig_phase: interp_rig,
        }
    }
}

pub type KinematicSnapshot = SimSnapshot;

/// Authoritative simulation timeline tracking continuous float time (f64) and frame telemetry.
#[derive(Debug, Clone)]
pub struct AuthoritativeTimeline {
    pub sim_time: f64,
    pub real_time_start: Instant,
    pub last_tick_instant: Instant,
    pub total_sim_frames: u64,
    pub total_render_frames: u64,
}

impl AuthoritativeTimeline {
    #[must_use]
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            sim_time: 0.0,
            real_time_start: now,
            last_tick_instant: now,
            total_sim_frames: 0,
            total_render_frames: 0,
        }
    }

    pub fn advance_sim(&mut self, dt: f64) {
        self.sim_time += dt;
        self.total_sim_frames = self.total_sim_frames.saturating_add(1);
    }
}

impl Default for AuthoritativeTimeline {
    fn default() -> Self {
        Self::new()
    }
}

/// Pre-allocated reusable slot for zero-allocation frame handoff between SIM and RENDER threads.
#[derive(Debug, Clone)]
pub struct FrameBufferSlot {
    pub cells: Vec<Cell>,
    pub damage: Vec<(usize, usize)>,
    pub cols: usize,
    pub rows: usize,
    pub full_redraw: bool,
    pub frame_id: u64,
    pub sim_time: f64,
}

impl FrameBufferSlot {
    #[must_use]
    pub fn new(cols: usize, rows: usize) -> Self {
        let sz = cols * rows;
        Self {
            cells: vec![Cell::empty(); sz],
            damage: Vec::with_capacity(sz),
            cols,
            rows,
            full_redraw: true,
            frame_id: 0,
            sim_time: 0.0,
        }
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        if self.cols != cols || self.rows != rows {
            self.cols = cols;
            self.rows = rows;
            let sz = cols * rows;
            self.cells.clear();
            self.cells.resize(sz, Cell::empty());
            self.damage.clear();
            self.damage.reserve(sz);
            self.full_redraw = true;
        }
    }
}

/// Zero-allocation triple-buffered frame handoff pool with stale frame dropping.
#[derive(Debug)]
pub struct LatestFrameHandoff {
    pub frame_tx: Sender<Box<FrameBufferSlot>>,
    pub frame_rx: Receiver<Box<FrameBufferSlot>>,
    pub recycle_tx: Sender<Box<FrameBufferSlot>>,
    pub recycle_rx: Receiver<Box<FrameBufferSlot>>,
    pub dropped_frames: Arc<AtomicU64>,
}

impl LatestFrameHandoff {
    #[must_use]
    pub fn new(cols: usize, rows: usize) -> Self {
        let (frame_tx, frame_rx) = bounded::<Box<FrameBufferSlot>>(1);
        let (recycle_tx, recycle_rx) = bounded::<Box<FrameBufferSlot>>(3);

        // Pre-allocate 2 recycling slots (3rd slot is held by SIM during initial frame build)
        let _ = recycle_tx.send(Box::new(FrameBufferSlot::new(cols, rows)));
        let _ = recycle_tx.send(Box::new(FrameBufferSlot::new(cols, rows)));

        Self {
            frame_tx,
            frame_rx,
            recycle_tx,
            recycle_rx,
            dropped_frames: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Acquire a pre-allocated recycled slot with zero heap allocation.
    pub fn acquire_slot(&self, cols: usize, rows: usize) -> Box<FrameBufferSlot> {
        if let Ok(mut slot) = self.recycle_rx.try_recv() {
            slot.resize(cols, rows);
            slot
        } else {
            Box::new(FrameBufferSlot::new(cols, rows))
        }
    }

    pub fn publish(&self, slot: Box<FrameBufferSlot>) {
        if let Err(crossbeam_channel::TrySendError::Full(slot)) = self.frame_tx.try_send(slot) {
            if let Ok(stale) = self.frame_rx.try_recv() {
                self.dropped_frames.fetch_add(1, Ordering::Relaxed);
                let _ = self.recycle_tx.try_send(stale);
            }
            let _ = self.frame_tx.try_send(slot);
        }
    }
}

/// Maximum fixed-timestep integration steps one `step_simulation` call may
/// run. At the 120 Hz fixed step this bounds catch-up work per rendered
/// frame. R-1: the cap must cover a full [`MAX_FRAME_TIME`] clamp
/// (0.25 s × 120 Hz = 30 steps) — the old cap of 8 (~66 ms) dropped steps
/// below 15 FPS while `elapsed_secs` (scenery) advanced by the full
/// frame dt, so physics/walk ran at ~60% speed against the scenery.
/// 32 steps covers the clamp; any excess beyond that (only reachable
/// when the accumulator is inflated outside `clamped_dt`) is *clamped*
/// out of `elapsed_secs` in `drain_fixed` so the two clocks never
/// desynchronise.
pub const MAX_FIXED_STEPS_PER_FRAME: usize = 32;

/// What a [`FramePacer`] should do to reach its next deadline. Pure/output
/// of `plan(now)` so the pacing policy is testable without real sleeping
/// (spin_sleep-style: coarse OS sleep, then a short spin tail for
/// sub-millisecond jitter).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PacePlan {
    /// Sleep coarsely for [`PacePlan::Sleep`] `coarse`, then spin for `spin`.
    Sleep { coarse: Duration, spin: Duration },
    /// Already inside the spin window: spin for `spin` only.
    Spin { spin: Duration },
    /// Deadline already passed by `late_by`. Missed beats are discarded
    /// (resync), never replayed as a catch-up burst.
    Overrun { late_by: Duration },
}

/// spin_sleep-style frame pacer: coarse `sleep_interruptible` for most of
/// the frame period, a bounded spin tail for the last fraction, clamped
/// simulation dt, and resync-on-stall (no catch-up bursts).
///
/// This is the former `LiquidFrameGovernor` under its task name; the alias
/// below keeps battle/rps/TUI callers and existing tests source-compatible
/// (no API break, Mandate: no TUI breakage).
#[derive(Debug)]
pub struct FramePacer {
    pub target_period: Duration,
    pub next_deadline: Instant,
    pub last_instant: Instant,
    pub accumulator: f64,
    pub elapsed_secs: f64,
    /// Spin-tail window actually used (capped at half the period so very
    /// high target rates still sleep coarsely first).
    pub spin_window: Duration,
    /// Times the deadline/accumulator were resynced after a stall.
    pub resync_count: u64,
    /// Times a frame finished at/past its deadline (overrun discarded).
    pub overrun_count: u64,
    /// Fixed steps clamped out of `elapsed_secs` because the per-frame
    /// cap was exceeded (R-1: clamped, never silently desynchronised).
    pub dropped_steps: u64,
}

/// Backward-compatible alias: the pre-Phase-1 name of [`FramePacer`].
pub type LiquidFrameGovernor = FramePacer;

impl FramePacer {
    /// Frame period for `fps` (clamped to 1..=1000), in integer
    /// nanoseconds. Truncated, not exact: 60 FPS is 1e9/60 = 16,666,666 ns
    /// (the true period is 16,666,666.67 ns).
    #[must_use]
    pub const fn period_for_fps(fps: u32) -> Duration {
        let safe_fps = if fps == 0 {
            1
        } else if fps > 1000 {
            1000
        } else {
            fps
        };
        Duration::from_nanos(1_000_000_000 / safe_fps as u64)
    }

    fn spin_for_period(period: Duration) -> Duration {
        let half = period / 2;
        if SPIN_WINDOW < half {
            SPIN_WINDOW
        } else {
            half
        }
    }

    #[must_use]
    pub fn new(fps: u32) -> Self {
        let target_period = Self::period_for_fps(fps);
        let now = Instant::now();
        Self {
            target_period,
            next_deadline: now + target_period,
            last_instant: now,
            accumulator: 0.0,
            elapsed_secs: 0.0,
            spin_window: Self::spin_for_period(target_period),
            resync_count: 0,
            overrun_count: 0,
            dropped_steps: 0,
        }
    }

    /// Pacer with an explicit spin-tail window (tests/diagnostics).
    /// The window is capped at half the period: a spin window equal to
    /// the whole period would busy-loop 100% of a core (I-R6).
    #[must_use]
    pub fn with_spin_window(fps: u32, spin_window: Duration) -> Self {
        let mut pacer = Self::new(fps);
        pacer.spin_window = spin_window.min(pacer.target_period / 2);
        pacer
    }

    #[must_use]
    pub fn target_period(&self) -> Duration {
        self.target_period
    }

    /// Target frame period in nanoseconds.
    #[must_use]
    pub fn target_period_nanos(&self) -> u64 {
        self.target_period.as_nanos() as u64
    }

    /// Total simulation elapsed time in nanoseconds.
    #[must_use]
    pub fn elapsed_nanos(&self) -> u128 {
        (self.elapsed_secs * 1_000_000_000.0).round() as u128
    }

    /// Total simulation elapsed time in milliseconds.
    #[must_use]
    pub fn elapsed_millis(&self) -> f64 {
        self.elapsed_secs * 1000.0
    }

    pub fn set_fps(&mut self, fps: u32) {
        self.target_period = Self::period_for_fps(fps);
        self.spin_window = Self::spin_for_period(self.target_period);
        // Resync against the new period: keeping a stale deadline would
        // either burst (new period shorter) or stall (longer).
        self.next_deadline = Instant::now() + self.target_period;
    }

    /// Drop all pending catch-up work and re-anchor the deadline at
    /// `now + period`. Used after stalls, pause/resume, and idle sleeps.
    pub fn resync(&mut self, now: Instant) {
        self.next_deadline = now + self.target_period;
        self.last_instant = now;
        // Keep the two clocks in sync (same invariant as drain_fixed's
        // excess clamp): the un-stepped accumulator remainder was
        // already added to elapsed_secs, so dropping it here would
        // leave elapsed-scenery ahead of stepped physics by up to one
        // fixed step per resync, accumulating across pause/resume.
        self.elapsed_secs = (self.elapsed_secs - self.accumulator).max(0.0);
        self.accumulator = 0.0;
        self.resync_count = self.resync_count.saturating_add(1);
    }

    /// Pure pacing decision for `now` (coarse sleep + spin tail, or
    /// overrun). No sleeping, no state change — unit-testable policy.
    #[must_use]
    pub fn plan(&self, now: Instant) -> PacePlan {
        if now >= self.next_deadline {
            return PacePlan::Overrun {
                late_by: now.saturating_duration_since(self.next_deadline),
            };
        }
        let rem = self.next_deadline.saturating_duration_since(now);
        let spin = self.spin_window.min(rem);
        let coarse = rem - spin;
        if coarse.is_zero() {
            PacePlan::Spin { spin }
        } else {
            PacePlan::Sleep { coarse, spin }
        }
    }

    /// Clamped frame dt since `last_instant`: advances the sim clock by at
    /// most [`MAX_FRAME_TIME`], adds it to the accumulator/elapsed totals,
    /// and returns the clamped value. A long stall therefore contributes
    /// one bounded step, never seconds of catch-up simulation.
    pub fn clamped_dt(&mut self, now: Instant) -> f64 {
        let frame_time = now
            .saturating_duration_since(self.last_instant)
            .as_secs_f64()
            .min(MAX_FRAME_TIME);
        self.last_instant = now;
        self.elapsed_secs += frame_time;
        self.accumulator += frame_time;
        frame_time
    }

    /// Drain the fixed-step accumulator, running at most
    /// [`MAX_FIXED_STEPS_PER_FRAME`] integrations. The cap covers a full
    /// [`MAX_FRAME_TIME`] clamp, so in the normal `clamped_dt` flow no
    /// steps are ever dropped. If the accumulator somehow exceeds the
    /// cap, the excess whole steps are *clamped* out of `elapsed_secs`
    /// too (counted in `dropped_steps`) — elapsed-scenery time and
    /// stepped physics time stay in sync instead of desynchronising —
    /// and the sub-step remainder is kept for interpolation.
    /// Returns the number of fixed steps run.
    pub fn drain_fixed<F>(&mut self, mut integrate_fixed: F) -> usize
    where
        F: FnMut(f64),
    {
        let mut steps = 0usize;
        while self.accumulator >= FIXED_SIM_DT && steps < MAX_FIXED_STEPS_PER_FRAME {
            integrate_fixed(FIXED_SIM_DT);
            self.accumulator -= FIXED_SIM_DT;
            steps += 1;
        }
        if self.accumulator >= FIXED_SIM_DT {
            let excess_steps = (self.accumulator / FIXED_SIM_DT).floor() as u64;
            let excess_secs = excess_steps as f64 * FIXED_SIM_DT;
            self.accumulator -= excess_secs;
            self.elapsed_secs = (self.elapsed_secs - excess_secs).max(0.0);
            self.dropped_steps = self.dropped_steps.saturating_add(excess_steps);
        }
        steps
    }

    pub fn step_simulation<F>(&mut self, integrate_fixed: F) -> (f64, f64)
    where
        F: FnMut(f64),
    {
        let now = Instant::now();
        self.clamped_dt(now);
        self.drain_fixed(integrate_fixed);
        let alpha = (self.accumulator / FIXED_SIM_DT).clamp(0.0, 1.0);
        (alpha, self.elapsed_secs)
    }

    fn spin_until(&self, shutdown: &ShutdownFlag) {
        while Instant::now() < self.next_deadline {
            if shutdown.is_shutdown() {
                return;
            }
            std::hint::spin_loop();
        }
    }

    /// Advance the deadline by exactly one period after a completed wait.
    /// If that landed in the past (shutdown-latency overshoot), resync to
    /// `now + period` and discard missed beats instead of bursting.
    fn advance_deadline(&mut self) {
        self.next_deadline += self.target_period;
        let post_wait = Instant::now();
        if self.next_deadline <= post_wait {
            self.overrun_count = self.overrun_count.saturating_add(1);
            self.resync(post_wait);
        }
    }

    /// Wait until the next frame deadline: coarse interruptible sleep,
    /// spin tail, then advance by one period — or resync discarding the
    /// missed beat(s) if already past the deadline.
    pub fn pace_frame(&mut self, shutdown: &ShutdownFlag) {
        match self.plan(Instant::now()) {
            PacePlan::Sleep { coarse, .. } => {
                shutdown.sleep_interruptible(coarse);
                if shutdown.is_shutdown() {
                    return;
                }
                self.spin_until(shutdown);
                if shutdown.is_shutdown() {
                    return;
                }
                self.advance_deadline();
            }
            PacePlan::Spin { .. } => {
                self.spin_until(shutdown);
                if shutdown.is_shutdown() {
                    return;
                }
                self.advance_deadline();
            }
            PacePlan::Overrun { .. } => {
                self.overrun_count = self.overrun_count.saturating_add(1);
                self.resync(Instant::now());
            }
        }
    }

    /// spin_sleep-style alias for [`FramePacer::pace_frame`].
    pub fn wait(&mut self, shutdown: &ShutdownFlag) {
        self.pace_frame(shutdown);
    }
}

// ── SIM thread ─────────────────────────────────────────────────────

/// State owned exclusively by the SIM thread.
struct SimState {
    fb: FrameBuffer,
    effect: Box<dyn effects::Effect>,
    scheduler: Scheduler,
    frame_count: u64,
    elapsed: f32,
    /// Per-frame arena: O(1) mass-dealloc via `reset()` at frame top.
    /// All per-frame scratch (damage lists, temp buffers) go here.
    arena: bumpalo::Bump,
    data_dir: PathBuf,
    config: SceneConfig,
    cow_dna: CowDna,
    instance_id: u32,
    scenery: (
        crate::scenery::MountainStyle,
        crate::scenery::RoadStyle,
        crate::scenery::EnvironmentStyle,
    ),
    last_thought_rotate: Instant,
    cow_foot_y: usize,
    need_full_redraw: bool,
    active_composed: Arc<std::sync::RwLock<String>>,
    damage_scratch: Vec<(usize, usize)>,
    scenery_cache: crate::scenery::SceneryCache,
}

impl SimState {
    #[allow(clippy::too_many_arguments)]
    fn new(
        config: &SceneConfig,
        cols: usize,
        rows: usize,
        cow_dna: CowDna,
        instance_id: u32,
        composed_text: Option<&str>,
        data_dir: PathBuf,
        active_composed: Arc<std::sync::RwLock<String>>,
    ) -> Self {
        // Wire SceneConfig::anisotropic_filtering (--aniso) into palette/texture
        // sampling. Default 16 reproduces the historical hardcoded sampler.
        crate::color::set_active_anisotropy(config.anisotropic_filtering);
        // Resolve animation/animation_type into the single `effect` the
        // engine consumes, so config-file animation fields take effect
        // even on paths that bypass build_scene_config (IPC/--file scenes).
        // C-1/Mandate A: only resolve when `effect` is unset/default —
        // never let a stale `animation_type` mirror override an explicit
        // effect chosen by the caller.
        let resolved_config = {
            let mut c = config.clone();
            let eff = c.effect.trim().to_ascii_lowercase();
            if eff.is_empty() || eff == "default" {
                c.effect = effects::effective_effect_name(&c);
            }
            c
        };
        let config = &resolved_config;
        let cow_display = composed_text.unwrap_or(&config.text);
        let cow_text = if cow_display.is_empty() {
            effects::default_cow_text().to_string()
        } else {
            crate::sanitize::terminal_text(cow_display)
        };
        if let Ok(mut lock) = active_composed.write() {
            *lock = cow_text.clone();
        }
        let cow_foot_y = effects::find_cow_foot_y(&cow_text);

        let mut cow_dna = cow_dna;
        if let Some(ref pal_str) = config.palette {
            let hexes: Vec<String> = pal_str
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !hexes.is_empty() {
                cow_dna.palette = hexes;
            }
        } else if config.color_mode == "natural"
            || config.color_mode == "default"
            || config.color_mode == "animal"
            || config.color_mode == "animal_natural"
            || cow_dna.palette.is_empty()
        {
            let natural_hexes = crate::color::get_natural_hex_palette(&config.cow);
            if !natural_hexes.is_empty() {
                cow_dna.palette = natural_hexes.iter().map(|&s| s.to_string()).collect();
            }
        }

        let effect = effects::create_scene_effect(
            &config.effect,
            cow_text,
            cow_dna.clone(),
            instance_id,
            &config.color_mode,
        );

        let env_override = config.environment.as_deref().and_then(|s| s.parse().ok());
        let road_override = config.road.as_deref().and_then(|s| s.parse().ok());
        let mtn_override = config.mountain.as_deref().and_then(|s| s.parse().ok());
        let scenery = crate::scenery::resolve_archetype_with_overrides(
            &config.cow,
            mtn_override,
            road_override,
            env_override,
        );

        // Clamp default FPS to 30 over remote sessions (SSH, RDP) to eliminate network lag and bufferbloat
        let effective_fps =
            if forgum_platform::is_remote_session() && (config.fps == 0 || config.fps == 60) {
                30
            } else {
                config.fps
            };
        let mut scheduler = Scheduler::new(effective_fps);
        let has_scenery_motion = scenery.0 != crate::scenery::MountainStyle::None
            || scenery.1 != crate::scenery::RoadStyle::None
            || scenery.2 != crate::scenery::EnvironmentStyle::None;
        scheduler.is_dynamic =
            (config.effect != "static" && config.effect != "none") || has_scenery_motion;

        Self {
            fb: FrameBuffer::new(cols, rows),
            effect,
            scheduler,
            frame_count: 0,
            elapsed: 0.0,
            arena: bumpalo::Bump::with_capacity(64 * 1024),
            data_dir,
            config: config.clone(),
            cow_dna,
            instance_id,
            scenery,
            last_thought_rotate: Instant::now(),
            cow_foot_y,
            need_full_redraw: true,
            active_composed,
            damage_scratch: Vec::with_capacity((cols * rows) / 4),
            scenery_cache: crate::scenery::SceneryCache::new(),
        }
    }

    /// Update physics simulation step at a fixed timestep.
    pub fn tick_physics(&mut self, dt_f32: f32) {
        self.effect.update(dt_f32, self.fb.width, self.fb.height);
    }

    /// Render simulation snapshot at current elapsed clock into a pre-allocated FrameBufferSlot.
    pub fn tick_render_slot(&mut self, alpha: f32, elapsed_secs: f32, slot: &mut FrameBufferSlot) {
        // Phase 1.6: O(1) mass-dealloc of last frame's scratch.
        self.arena.reset();

        self.elapsed = elapsed_secs;

        // Periodic thought rotation if thought_interval > 0
        let thought_interval = self.config.thought_interval;
        if thought_interval > 0
            && self.last_thought_rotate.elapsed() >= Duration::from_secs(thought_interval as u64)
        {
            self.last_thought_rotate = Instant::now();
            if let Some(new_thought) = crate::fortune::random_fortune(&self.data_dir) {
                self.config.text = new_thought;
                let thoughts_glyph = if self.config.think { " " } else { "\\" };
                let cow_raw = crate::cow::load_cow(
                    &self.config.cow,
                    &self.data_dir,
                    &self.config.eyes,
                    &self.config.tongue,
                    thoughts_glyph,
                );
                let cow_text = crate::cow::compose_scene_with_mode(
                    &cow_raw,
                    &self.config.text,
                    self.config.think,
                );
                if let Ok(mut lock) = self.active_composed.write() {
                    *lock = cow_text.clone();
                }
                self.cow_foot_y = effects::find_cow_foot_y(&cow_text);
                self.effect = effects::create_scene_effect(
                    &self.config.effect,
                    cow_text,
                    self.cow_dna.clone(),
                    self.instance_id,
                    &self.config.color_mode,
                );
                self.need_full_redraw = true;
            }
        }

        // Clear back buffer.
        self.fb.clear();

        // Render scenery layers before effect
        let (mtn_style, road_style, env_style) = self.scenery;
        let is_aquatic_animal = self.cow_dna.habitat == crate::dna::Habitat::Aquatic
            || self.cow_dna.is_aquatic()
            || effects::detect_animal_instinct(&self.config.cow, &self.cow_dna)
                == effects::AnimalInstinct::Marine
            || effects::detect_animal_instinct(&self.config.cow, &self.cow_dna)
                == effects::AnimalInstinct::Cephalopod;

        let max_road = self.fb.height.saturating_sub(1);
        let road_y = if env_style == crate::scenery::EnvironmentStyle::Ocean || is_aquatic_animal {
            // Aquatic immersion: The creature is submerged in the water column.
            // The seabed is situated below the creature's swimming depth,
            // providing natural underwater depth.
            let min_seabed = self.cow_foot_y + 2;
            self.fb
                .height
                .saturating_sub(2)
                .max(min_seabed)
                .min(max_road)
        } else if self.cow_dna.habitat == crate::dna::Habitat::Aerial
            || matches!(
                self.cow_dna.base,
                crate::dna::BaseAnim::Fly
                    | crate::dna::BaseAnim::Float
                    | crate::dna::BaseAnim::Abduction
            )
        {
            // Flying/floating creatures soar in the upper atmosphere above tree canopies
            self.fb
                .height
                .saturating_sub(3)
                .max(self.cow_foot_y + 2)
                .min(max_road)
        } else {
            // Ground creatures and stationary objects rest directly on the road surface
            (self.cow_foot_y + 1).min(max_road)
        };
        let animal_h = self.cow_foot_y.min(self.fb.height.saturating_sub(2)).max(1);
        let tod = self
            .config
            .time_of_day
            .as_deref()
            .map(crate::scenery::TimeOfDay::parse)
            .unwrap_or(crate::scenery::TimeOfDay::Auto)
            .resolve();
        let season = self
            .config
            .season
            .as_deref()
            .map(crate::scenery::Season::parse)
            .unwrap_or(crate::scenery::Season::Auto)
            .resolve();
        let aspect = crate::scenery::resolve_aspect_format(
            self.config.aspect.as_deref(),
            self.config.aspect_mode.as_deref(),
            self.fb.width as u16,
            self.fb.height as u16,
        );
        self.scenery_cache.get_or_render_with_aspect(
            &mut self.fb,
            mtn_style,
            road_style,
            env_style,
            road_y,
            self.elapsed,
            Some(&self.config.cow),
            Some(animal_h),
            Some(self.cow_dna.base),
            Some(tod),
            Some(season),
            Some(aspect),
        );

        // Render into back buffer on top of scenery with continuous subpixel interpolation.
        self.effect
            .render_subpixel(&mut self.fb, self.elapsed, alpha);

        // Apply Subpixel Morphological Anti-Aliasing (SMAA) post-processing filter if enabled
        if self.config.smaa {
            let smaa = crate::pixel_engine::SmaaFilter::default();
            smaa.apply_to_framebuffer(&mut self.fb);
        }

        // Apply Color Vision Deficiency (CVD) translation filter if configured
        if let Some(ref cb_str) = self.config.colorblind_mode {
            let mode = forgum_platform::ColorblindMode::from_str_loose(cb_str);
            self.fb.apply_colorblind_filter(mode);
        } else if let Some(global_mode) = forgum_platform::get_active_colorblind_mode() {
            self.fb.apply_colorblind_filter(global_mode);
        }

        // Apply color quantization to coalesce ANSI escapes if configured
        if let Some(quant_bits) = self.config.color_quant {
            self.fb.quantize_colors(quant_bits);
        }

        // Compute damage against the previous front buffer (BEFORE swap clears it).
        // compute_full_damage_into() includes both newly modified cells and cells vacated/cleared
        // from the previous frame, ensuring AnsiRenderer writes spaces to erase them with zero ghost residue.
        let full_redraw = self.need_full_redraw;
        if full_redraw {
            self.need_full_redraw = false;
            self.damage_scratch.clear();
            let total = self.fb.width * self.fb.height;
            if self.damage_scratch.capacity() < total {
                self.damage_scratch
                    .reserve(total - self.damage_scratch.capacity());
            }
            for y in 0..self.fb.height {
                for x in 0..self.fb.width {
                    self.damage_scratch.push((x, y));
                }
            }
        } else {
            self.fb.compute_full_damage_into(&mut self.damage_scratch);
        }
        self.scheduler.observe(self.damage_scratch.len());

        // Swap buffers: front ← back (just-rendered), back ← front (previous).
        // After swap, front has the rendered cells we need to ship.
        self.fb.swap();

        self.frame_count = self.frame_count.saturating_add(1);
        FRAME_COUNT.fetch_add(1, Ordering::Relaxed);

        // Populate reusable slot with zero heap allocations
        slot.resize(self.fb.width, self.fb.height);
        slot.cells.copy_from_slice(&self.fb.front);
        slot.damage.clear();
        slot.damage.extend_from_slice(&self.damage_scratch);
        slot.cols = self.fb.width;
        slot.rows = self.fb.height;
        slot.full_redraw = full_redraw;
        slot.frame_id = self.frame_count;
        slot.sim_time = self.elapsed as f64;
    }

    /// Render simulation snapshot at current elapsed clock into front buffer to ship to RENDER.
    pub fn tick_render(&mut self, alpha: f32, elapsed_secs: f32) -> Arc<Frame> {
        let mut slot = FrameBufferSlot::new(self.fb.width, self.fb.height);
        self.tick_render_slot(alpha, elapsed_secs, &mut slot);
        Arc::new(Frame {
            cells: slot.cells,
            damage: slot.damage,
            cols: slot.cols,
            rows: slot.rows,
            full_redraw: slot.full_redraw,
        })
    }

    /// Single-step simulation tick (legacy/backward compatibility).
    #[allow(dead_code)]
    pub fn tick(&mut self, dt: Duration, raw_dt: Duration) -> Arc<Frame> {
        self.tick_physics(dt.as_secs_f32());
        let new_elapsed = self.elapsed + raw_dt.as_secs_f32();
        self.tick_render(1.0, new_elapsed)
    }

    /// Handle hot-swap of effect, cow art, or text from control messages.
    fn handle_hot_swap(&mut self, msg: &ControlMsg) {
        self.scenery_cache.clear();
        match msg {
            ControlMsg::Effect(name) => {
                // Reload DNA for the new effect if it exists in animations.json,
                // otherwise keep the current DNA but change the base animation.
                let new_dna = crate::dna::resolve_cow_dna(&self.data_dir, &self.config.cow);
                // R-7: control-socket input crosses the same CWE-150
                // boundary as Text/Think before reaching renderer sinks.
                self.config.effect = crate::sanitize::terminal_text_single_line(name);
                self.cow_dna = new_dna;
                // Recreate effect with the composed cow scene (bubble + cow)
                let thoughts_glyph = if self.config.think { " " } else { "\\" };
                let cow_raw = crate::cow::load_cow(
                    &self.config.cow,
                    &self.data_dir,
                    &self.config.eyes,
                    &self.config.tongue,
                    thoughts_glyph,
                );
                let cow_text = crate::cow::compose_scene_with_mode(
                    &cow_raw,
                    &self.config.text,
                    self.config.think,
                );
                self.cow_foot_y = effects::find_cow_foot_y(&cow_text);
                self.effect = effects::create_scene_effect(
                    &self.config.effect,
                    cow_text,
                    self.cow_dna.clone(),
                    self.instance_id,
                    &self.config.color_mode,
                );
                let (mtn_style, road_style, env_style) = self.scenery;
                let has_scenery_motion = mtn_style != crate::scenery::MountainStyle::None
                    || road_style != crate::scenery::RoadStyle::None
                    || env_style != crate::scenery::EnvironmentStyle::None;
                self.scheduler.is_dynamic = (self.config.effect != "static"
                    && self.config.effect != "none")
                    || has_scenery_motion;
                self.need_full_redraw = true;
            }
            ControlMsg::Cow(name) => {
                // Reload cow art and recreate the effect.
                self.config.cow = crate::cow::resolve_cow_name(name, &self.data_dir);
                let thoughts_glyph = if self.config.think { " " } else { "\\" };
                let cow_text = crate::cow::load_cow(
                    &self.config.cow,
                    &self.data_dir,
                    &self.config.eyes,
                    &self.config.tongue,
                    thoughts_glyph,
                );
                let composed = crate::cow::compose_scene_with_mode(
                    &cow_text,
                    &self.config.text,
                    self.config.think,
                );
                if let Ok(mut lock) = self.active_composed.write() {
                    *lock = composed.clone();
                }
                self.cow_foot_y = effects::find_cow_foot_y(&composed);
                self.cow_dna = crate::dna::resolve_cow_dna(&self.data_dir, &self.config.cow);
                if let Some(ref pal_str) = self.config.palette {
                    let hexes: Vec<String> = pal_str
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    if !hexes.is_empty() {
                        self.cow_dna.palette = hexes;
                    }
                } else if self.config.color_mode == "natural"
                    || self.config.color_mode == "default"
                    || self.config.color_mode == "animal"
                    || self.config.color_mode == "animal_natural"
                    || self.cow_dna.palette.is_empty()
                {
                    let natural_hexes = crate::color::get_natural_hex_palette(&self.config.cow);
                    if !natural_hexes.is_empty() {
                        self.cow_dna.palette =
                            natural_hexes.iter().map(|&s| s.to_string()).collect();
                    }
                }
                let env_override = self
                    .config
                    .environment
                    .as_deref()
                    .and_then(|s| s.parse().ok());
                let road_override = self.config.road.as_deref().and_then(|s| s.parse().ok());
                let mtn_override = self.config.mountain.as_deref().and_then(|s| s.parse().ok());
                self.scenery = crate::scenery::resolve_archetype_with_overrides(
                    &self.config.cow,
                    mtn_override,
                    road_override,
                    env_override,
                );
                self.effect = effects::create_scene_effect(
                    &self.config.effect,
                    composed,
                    self.cow_dna.clone(),
                    self.instance_id,
                    &self.config.color_mode,
                );
                self.need_full_redraw = true;
            }
            ControlMsg::Text(text) => {
                // Recompose the scene with new text and recreate the effect.
                self.config.text = crate::sanitize::terminal_text(text);
                let thoughts_glyph = if self.config.think { " " } else { "\\" };
                let cow_text = crate::cow::load_cow(
                    &self.config.cow,
                    &self.data_dir,
                    &self.config.eyes,
                    &self.config.tongue,
                    thoughts_glyph,
                );
                let composed = crate::cow::compose_scene_with_mode(
                    &cow_text,
                    &self.config.text,
                    self.config.think,
                );
                if let Ok(mut lock) = self.active_composed.write() {
                    *lock = composed.clone();
                }
                self.cow_foot_y = effects::find_cow_foot_y(&composed);
                self.effect = effects::create_scene_effect(
                    &self.config.effect,
                    composed,
                    self.cow_dna.clone(),
                    self.instance_id,
                    &self.config.color_mode,
                );
                self.need_full_redraw = true;
            }
            ControlMsg::Think(text) => {
                // Switch bubble style to thought bubble (o) and recompose scene with new thought text.
                self.config.think = true;
                self.config.text = crate::sanitize::terminal_text(text);
                let thoughts_glyph = " ";
                let cow_text = crate::cow::load_cow(
                    &self.config.cow,
                    &self.data_dir,
                    &self.config.eyes,
                    &self.config.tongue,
                    thoughts_glyph,
                );
                let composed =
                    crate::cow::compose_scene_with_mode(&cow_text, &self.config.text, true);
                if let Ok(mut lock) = self.active_composed.write() {
                    *lock = composed.clone();
                }
                self.cow_foot_y = effects::find_cow_foot_y(&composed);
                self.effect = effects::create_scene_effect(
                    &self.config.effect,
                    composed,
                    self.cow_dna.clone(),
                    self.instance_id,
                    &self.config.color_mode,
                );
                self.need_full_redraw = true;
            }
            ControlMsg::Eyes(eyes) => {
                self.config.eyes = crate::sanitize::terminal_text_single_line(eyes);
                let thoughts_glyph = if self.config.think { " " } else { "\\" };
                let cow_text = crate::cow::load_cow(
                    &self.config.cow,
                    &self.data_dir,
                    &self.config.eyes,
                    &self.config.tongue,
                    thoughts_glyph,
                );
                let composed = crate::cow::compose_scene_with_mode(
                    &cow_text,
                    &self.config.text,
                    self.config.think,
                );
                if let Ok(mut lock) = self.active_composed.write() {
                    *lock = composed.clone();
                }
                self.cow_foot_y = effects::find_cow_foot_y(&composed);
                self.effect = effects::create_scene_effect(
                    &self.config.effect,
                    composed,
                    self.cow_dna.clone(),
                    self.instance_id,
                    &self.config.color_mode,
                );
                self.need_full_redraw = true;
            }
            ControlMsg::Tongue(tongue) => {
                self.config.tongue = crate::sanitize::terminal_text_single_line(tongue);
                let thoughts_glyph = if self.config.think { " " } else { "\\" };
                let cow_text = crate::cow::load_cow(
                    &self.config.cow,
                    &self.data_dir,
                    &self.config.eyes,
                    &self.config.tongue,
                    thoughts_glyph,
                );
                let composed = crate::cow::compose_scene_with_mode(
                    &cow_text,
                    &self.config.text,
                    self.config.think,
                );
                if let Ok(mut lock) = self.active_composed.write() {
                    *lock = composed.clone();
                }
                self.cow_foot_y = effects::find_cow_foot_y(&composed);
                self.effect = effects::create_scene_effect(
                    &self.config.effect,
                    composed,
                    self.cow_dna.clone(),
                    self.instance_id,
                    &self.config.color_mode,
                );
                self.need_full_redraw = true;
            }
            ControlMsg::ColorMode(mode) => {
                // Compare the SANITIZED mode below: comparing the raw
                // socket string would miss the natural-palette refresh
                // for a mode carrying a stripped control payload.
                let mode = crate::sanitize::terminal_text_single_line(mode);
                self.config.color_mode = mode.clone();
                if (mode == "natural"
                    || mode == "animal"
                    || mode == "default"
                    || mode == "animal_natural")
                    && self.config.palette.is_none()
                {
                    let natural_hexes = crate::color::get_natural_hex_palette(&self.config.cow);
                    if !natural_hexes.is_empty() {
                        self.cow_dna.palette =
                            natural_hexes.iter().map(|&s| s.to_string()).collect();
                    }
                }
                let thoughts_glyph = if self.config.think { " " } else { "\\" };
                let cow_text = crate::cow::load_cow(
                    &self.config.cow,
                    &self.data_dir,
                    &self.config.eyes,
                    &self.config.tongue,
                    thoughts_glyph,
                );
                let composed = crate::cow::compose_scene_with_mode(
                    &cow_text,
                    &self.config.text,
                    self.config.think,
                );
                if let Ok(mut lock) = self.active_composed.write() {
                    *lock = composed.clone();
                }
                self.cow_foot_y = effects::find_cow_foot_y(&composed);
                self.effect = effects::create_scene_effect(
                    &self.config.effect,
                    composed,
                    self.cow_dna.clone(),
                    self.instance_id,
                    &self.config.color_mode,
                );
                self.need_full_redraw = true;
            }
            _ => {}
        }
    }
}

/// The SIM thread entry point.
fn sim_thread(
    mut sim: SimState,
    control_rx: Receiver<ControlMsg>,
    handoff: Arc<LatestFrameHandoff>,
    shutdown: ShutdownFlag,
    max_frames: u64,
) {
    let _timer_guard = forgum_platform::TimerResolutionGuard::acquire();
    let sim_start = Instant::now();
    let wall_clock_limit = if sim.config.duration > 0 {
        Some(Duration::from_secs(sim.config.duration as u64))
    } else {
        None
    };
    let target_fps =
        if forgum_platform::is_remote_session() && (sim.config.fps == 0 || sim.config.fps == 60) {
            30
        } else if sim.config.fps == 0 {
            60
        } else {
            sim.config.fps as u32
        };
    let mut governor = FramePacer::new(target_fps);
    // Set while paused/idle-sleeping; the first live frame after such a
    // wait resyncs the pacer so the gap is never replayed as a burst.
    let mut was_waiting = false;
    let mut last_battery_check = Instant::now();
    let mut user_speed: f32 = 1.0;
    let mut battery_throttled = false;
    let mut paused = false;

    loop {
        if shutdown.is_shutdown() {
            break;
        }
        // Strict wall-clock duration limit: ensures --duration N always runs for N wall-clock seconds!
        if let Some(limit) = wall_clock_limit {
            if sim_start.elapsed() >= limit {
                crate::log_info!(
                    "engine",
                    "SIM thread reached wall-clock duration limit ({:?}), shutting down",
                    limit
                );
                shutdown.trigger();
                break;
            }
        }
        // Fallback frame-count termination for duration 0 / explicit max_frames invocations
        if max_frames > 0 && wall_clock_limit.is_none() && sim.frame_count >= max_frames {
            crate::log_info!(
                "engine",
                "SIM thread reached max_frames ({}), shutting down",
                max_frames
            );
            shutdown.trigger();
            break;
        }
        if wall_clock_limit.is_none() && max_frames == 0 && sim.effect.is_done() {
            crate::log_info!(
                "engine",
                "SIM thread effect.is_done() returned true, shutting down"
            );
            shutdown.trigger();
            break;
        }

        // Phase 8.5: Battery-reactive throttle. Check every 30 seconds.
        // Uses platform-specific battery detection with graceful fallback.
        if last_battery_check.elapsed() >= Duration::from_secs(30) {
            last_battery_check = Instant::now();
            if let Some(pct) = forgum_platform::check_battery_percent() {
                if pct < 20.0 && !battery_throttled {
                    sim.scheduler.set_speed(0.15);
                    governor
                        .set_fps(((target_fps as f32) * 0.15).round().clamp(1.0, 1000.0) as u32);
                    battery_throttled = true;
                } else if pct >= 30.0 && battery_throttled {
                    sim.scheduler.set_speed(user_speed);
                    governor.set_fps(target_fps);
                    battery_throttled = false;
                }
            }
        }

        // Drain control messages (non-blocking).
        while let Ok(msg) = control_rx.try_recv() {
            match msg {
                ControlMsg::Stop => {
                    crate::log_info!(
                        "engine",
                        "SIM thread received ControlMsg::Stop, shutting down"
                    );
                    shutdown.trigger();
                    break;
                }
                ControlMsg::Pause => {
                    paused = true;
                }
                ControlMsg::Resume => {
                    paused = false;
                    governor.resync(Instant::now());
                }
                ControlMsg::Speed(s) => {
                    // E-05: defense in depth - clamp even if a future producer
                    // bypasses the parser clamp. NaN falls back to 1.0.
                    let s = if s.is_finite() {
                        s.clamp(0.05, 8.0)
                    } else {
                        1.0
                    };
                    user_speed = s;
                    if !battery_throttled {
                        sim.scheduler.set_speed(s);
                    }
                }
                ControlMsg::Resize { cols, rows } => {
                    sim.fb.resize(cols as usize, rows as usize);
                    sim.effect.on_resize(cols as usize, rows as usize);
                    sim.scenery_cache.clear();
                    sim.need_full_redraw = true;
                }
                ref msg @ (ControlMsg::Effect(_)
                | ControlMsg::Cow(_)
                | ControlMsg::Text(_)
                | ControlMsg::Think(_)
                | ControlMsg::Eyes(_)
                | ControlMsg::Tongue(_)
                | ControlMsg::ColorMode(_)) => {
                    sim.handle_hot_swap(msg);
                }
            }
        }

        if shutdown.is_shutdown() {
            break;
        }

        if paused {
            was_waiting = true;
            shutdown.sleep_interruptible(governor.target_period());
            continue;
        }

        if sim.scheduler.tier() == crate::scheduler::SchedulerTier::Idle {
            // Idle cow: zero CPU utilization
            was_waiting = true;
            shutdown.sleep_interruptible(Duration::from_millis(100));
            continue;
        }

        if was_waiting {
            // First live frame after pause/idle: re-anchor deadline and
            // clocks; step_simulation's clamp/drop is the second guard.
            was_waiting = false;
            governor.resync(Instant::now());
        }

        // Decoupled fixed-timestep simulation step
        let (alpha, elapsed_secs) = governor.step_simulation(|dt| {
            sim.tick_physics(dt as f32 * user_speed);
        });

        // Frame snapshot generation with zero heap allocations using recycled slot
        let mut slot = handoff.acquire_slot(sim.fb.width, sim.fb.height);
        sim.tick_render_slot(alpha as f32, elapsed_secs as f32, &mut slot);

        // Publish to render thread with stale frame dropping and zero heap allocations
        handoff.publish(slot);

        // Precision frame pacing: hybrid sleep + microsecond spin window
        governor.pace_frame(&shutdown);
    }
}

// ── RENDER thread ──────────────────────────────────────────────────

/// Resolve the sub-cell rasterization mode from the scene config for the
/// RENDER thread.
///
/// C-2: the scene framebuffer is built at terminal *cell* resolution
/// (`FrameBuffer::new(cols, rows)` in `SimState::new`), while the
/// sub-cell compositor's contract requires a pixel-resolution buffer
/// (`SubCellCanvas`: `cell_height * 2` / `* 4` rows). Nothing on the
/// scene path scales the framebuffer, so honoring halfblock/braille/
/// hybrid here squashed the scene into the top-left (rows 0–11 of 24,
/// braille 40×6) instead of filling the viewport. Until the scene is
/// rendered at sub-cell pixel resolution, every non-ASCII mode falls
/// back to the 1×1 ASCII baseline, which fills the viewport exactly —
/// the pre-`render_mode` behavior. The fallback is announced on stderr
/// (sanitized, single-line) so programmatic scenes that bypass
/// `build_scene_config`'s quarantine (I-R5) are also covered.
/// `None`/unknown resolves to the 1x1 ASCII baseline, byte-identical to
/// the historical render path (golden renders unaffected).
fn resolve_subcell_mode(config: &SceneConfig) -> crate::framebuffer::SubCellMode {
    let requested =
        crate::framebuffer::SubCellMode::parse(config.render_mode.as_deref().unwrap_or("ascii"));
    if requested != crate::framebuffer::SubCellMode::Ascii1x1 {
        // Warn once per process: this resolver runs from several
        // RenderState constructors, and repeating the warning (often
        // after alt-screen entry, where it is at best wasted) is noise.
        static WARNED: std::sync::Once = std::sync::Once::new();
        WARNED.call_once(|| {
            eprintln!(
                "\x1b[33m[WARN]\x1b[0m Sub-cell render mode '{}' requires a pixel-resolution framebuffer (not yet wired to the scene); falling back to 1x1 ASCII full-viewport rendering.",
                crate::sanitize::terminal_text_single_line(
                    config.render_mode.as_deref().unwrap_or("")
                )
            );
        });
    }
    crate::framebuffer::SubCellMode::Ascii1x1
}

/// Whether the single-writer DEC 2026 presenter should handle frames.
///
/// Runtime gate (evaluated once at `RenderState` construction — never per
/// frame), replacing the Phase 1 compile-time feature gate (R-5):
/// - the platform DECRQM probe (`CSI ?2026 $p`, 100 ms bounded,
///   process-cached) answered supported (Pv=1/2) — timeout, garbage, or a
///   non-tty means unsupported and the legacy path below is used silently;
/// - the multiplexer environment evidence does not block sync (inside
///   tmux/zellij without passthrough evidence the presenter stays off);
/// - no graphics (sixel/kitty) backend is in play, which keeps the
///   `PlatformRendererAdapter` legacy selection intact. This uses
///   `graphics_renderer_available()` — the same protocol probe behind
///   `create_graphics_renderer()` — not the `TERM_PROGRAM` heuristic
///   (`detect_graphics_cap`), which disagreed with renderer selection
///   in both directions (silently replacing a probed graphics renderer
///   with plain ANSI, and excluding DEC-2026 terminals it misread).
///
/// The `synchronized-update` cargo feature is retained as a compatibility
/// marker only; it no longer gates the presenter, so the shipped default
/// build can sync on any terminal whose probe says supported.
fn presenter_requested() -> bool {
    // Cheapest gates first: skip the DECRQM probe entirely when a graphics
    // protocol is in play (presenter is predetermined off), so the probe
    // never consumes stdin in that configuration either.
    presenter_requested_with(
        forgum_platform::graphics_renderer_available(),
        forgum_platform::dec2026_presenter_should_enable_current,
    )
}

/// Review round 1 (MED-1): graphics veto must short-circuit BEFORE the
/// DECRQM probe runs — the probe consumes stdin and must not fire when
/// the presenter is predetermined off. Pure decision, unit-tested.
fn presenter_requested_with(graphics_available: bool, probe: impl FnOnce() -> bool) -> bool {
    !graphics_available && probe()
}

/// State owned exclusively by the RENDER thread.
struct RenderState {
    front: Vec<Cell>,
    renderer: Box<dyn Renderer>,
    out: OutputHandle,
    cols: usize,
    rows: usize,
    is_banner: bool,
    banner_rows: usize,
    is_overlay: bool,
    overlay_rows: usize,
    _total_rows: usize,
    split_scroll: bool,
    guard: Option<crate::split_scroll::SplitOverlayGuard>,
    /// Single-writer DEC 2026 presenter; `Some` only when
    /// `presenter_requested()` held at construction (runtime DECRQM
    /// probe and multiplexer evidence). `None` keeps the legacy
    /// multi-write path byte-identical.
    presenter: Option<renderer::Dec2026Presenter>,
    /// Reused prefix buffer for presenter frames (resize/full-redraw
    /// clears, generated allocation-free into this Vec).
    prefix_buf: Vec<u8>,
}

impl RenderState {
    fn new(
        cols: usize,
        rows: usize,
        out: OutputHandle,
        subcell: crate::framebuffer::SubCellMode,
    ) -> Self {
        let presenter = if presenter_requested() {
            Some(renderer::Dec2026Presenter::with_subcell(subcell))
        } else {
            None
        };
        // In presenter mode the presenter owns frame emission, so the
        // fallback renderer must be the plain ANSI encoder (the sync
        // wrapper renderer would double the DEC markers).
        let renderer: Box<dyn Renderer> = if presenter.is_some() {
            Box::new(renderer::AnsiRenderer::with_subcell(subcell))
        } else {
            renderer::create_renderer_with_subcell(subcell)
        };
        Self {
            front: vec![Cell::default(); cols * rows],
            renderer,
            out,
            cols,
            rows,
            is_banner: false,
            banner_rows: rows,
            is_overlay: false,
            overlay_rows: rows,
            _total_rows: rows,
            split_scroll: false,
            guard: None,
            presenter,
            prefix_buf: Vec::with_capacity(4096),
        }
    }

    fn new_banner(
        cols: usize,
        rows: usize,
        out: OutputHandle,
        subcell: crate::framebuffer::SubCellMode,
    ) -> Self {
        let presenter = if presenter_requested() {
            Some(renderer::Dec2026Presenter::new_banner_with_subcell(subcell))
        } else {
            None
        };
        let renderer: Box<dyn Renderer> = if presenter.is_some() {
            Box::new(renderer::AnsiRenderer::new_banner_with_subcell(subcell))
        } else {
            renderer::create_banner_renderer_with_subcell(subcell)
        };
        Self {
            front: vec![Cell::default(); cols * rows],
            renderer,
            out,
            cols,
            rows,
            is_banner: true,
            banner_rows: rows,
            is_overlay: false,
            overlay_rows: rows,
            _total_rows: rows,
            split_scroll: false,
            guard: None,
            presenter,
            prefix_buf: Vec::with_capacity(4096),
        }
    }

    fn new_overlay(
        cols: usize,
        overlay_rows: usize,
        total_rows: usize,
        split_scroll: bool,
        parent_pid: Option<u32>,
        out: OutputHandle,
        subcell: crate::framebuffer::SubCellMode,
    ) -> Self {
        let scroll_top = (overlay_rows + 2).min(total_rows);
        let guard = if split_scroll {
            Some(crate::split_scroll::SplitOverlayGuard::new(
                parent_pid,
                scroll_top,
                total_rows,
                overlay_rows,
            ))
        } else {
            None
        };
        let presenter = if presenter_requested() {
            Some(renderer::Dec2026Presenter::new_overlay_with_subcell(
                subcell,
            ))
        } else {
            None
        };
        let renderer: Box<dyn Renderer> = if presenter.is_some() {
            Box::new(renderer::AnsiRenderer::new_overlay_with_subcell(subcell))
        } else {
            renderer::create_overlay_renderer_with_subcell(subcell)
        };
        Self {
            front: vec![Cell::default(); cols * overlay_rows],
            renderer,
            out,
            cols,
            rows: overlay_rows,
            is_banner: false,
            banner_rows: overlay_rows,
            is_overlay: true,
            overlay_rows,
            _total_rows: total_rows,
            split_scroll,
            guard,
            presenter,
            prefix_buf: Vec::with_capacity(4096),
        }
    }

    /// Append the presenter frame prefix (split-scroll resize clears,
    /// banner resize clears, full-redraw clear) to the reused
    /// `prefix_buf`, byte-equivalent to the legacy direct writes in
    /// `render_parts` but with no `format!` heap churn and no flushing:
    /// the presenter emits prefix+damage in one write. The caller clears
    /// `prefix_buf` first and buffers the split-overlay guard's writes
    /// into it ahead of this prefix, preserving the legacy byte order
    /// (guard writes, then resize/full-redraw prefix) inside the frame.
    fn build_presenter_prefix(
        &mut self,
        dims_changed: bool,
        cols: usize,
        rows: usize,
        full_redraw: bool,
    ) {
        let _ = cols;

        if dims_changed && self.is_overlay && self.split_scroll {
            let total_rows = forgum_platform::terminal_size().1 as usize;
            self._total_rows = total_rows;
            if total_rows > rows + 2 {
                let scroll_top = (rows + 2).min(total_rows);
                self.prefix_buf.extend_from_slice(b"\x1b7\x1b[?6l\x1b[");
                renderer::push_u32_decimal(&mut self.prefix_buf, scroll_top as u32);
                self.prefix_buf.push(b';');
                renderer::push_u32_decimal(&mut self.prefix_buf, total_rows as u32);
                self.prefix_buf.extend_from_slice(b"r\x1b8");
                if let Some(ref mut guard) = self.guard {
                    guard.update_dimensions(scroll_top, total_rows, rows);
                }
            }
            if self.overlay_rows > rows {
                for y in (rows + 1)..=self.overlay_rows {
                    self.prefix_buf.extend_from_slice(b"\x1b7\x1b[");
                    renderer::push_u32_decimal(&mut self.prefix_buf, y as u32);
                    self.prefix_buf.extend_from_slice(b";1H\x1b[2K\x1b8");
                }
            }
            self.overlay_rows = rows;
        }

        if dims_changed && self.is_banner {
            let max_r = self.banner_rows.max(rows);
            for y in 0..max_r {
                self.prefix_buf.extend_from_slice(b"\x1b8");
                if y > 0 {
                    self.prefix_buf.extend_from_slice(b"\x1b[");
                    renderer::push_u32_decimal(&mut self.prefix_buf, y as u32);
                    self.prefix_buf.push(b'B');
                }
                self.prefix_buf.extend_from_slice(b"\x1b[2K");
            }
            self.prefix_buf.extend_from_slice(b"\x1b8");
            self.banner_rows = rows;
        }

        if (full_redraw || dims_changed) && !self.is_banner && !self.is_overlay {
            self.prefix_buf.extend_from_slice(b"\x1b[2J\x1b[H");
        }
    }

    /// Render frame parts (cells and damage) to the terminal output.
    fn render_parts(
        &mut self,
        cells: &[Cell],
        damage: &[(usize, usize)],
        cols: usize,
        rows: usize,
        full_redraw: bool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        // Legacy path only: the split-overlay guard writes straight to
        // the tty here (unchanged behavior). In presenter mode the guard
        // is consulted inside the presenter branch below and its writes
        // are buffered into the frame prefix instead (R-4).
        if self.presenter.is_none() {
            if let Some(ref mut guard) = self.guard {
                if !guard.should_render(&mut self.out) {
                    return Ok(());
                }
            }
        }

        // Presenter mode: consult the guard BEFORE the front-buffer resize
        // (legacy order) and buffer its margin writes into this frame's
        // prefix (R-4), so they travel inside the DEC pair, never before
        // it. Returning early here — before `cols`/`rows` are consumed —
        // preserves the legacy semantics that a resize which happened
        // while suspended still triggers the resize prefix on resume.
        if self.presenter.is_some() {
            self.prefix_buf.clear();
            if let Some(ref mut guard) = self.guard {
                if !guard.should_render_buffered(&mut self.prefix_buf) {
                    // Suspended (or just suspended): render no damage, but
                    // still emit any buffered margin-reset bytes as a
                    // prefix-only frame inside the single DEC pair. An
                    // empty prefix is a silent no-op in the presenter.
                    if let Some(presenter) = self.presenter.as_mut() {
                        presenter.present_frame(
                            &mut self.out,
                            &self.prefix_buf,
                            cells,
                            cols,
                            &[],
                        )?;
                    }
                    return Ok(());
                }
            }
        }

        let dims_changed = self.cols != cols || self.rows != rows;
        let expected = cols * rows;
        if self.front.len() != expected || dims_changed {
            self.front.resize(expected, Cell::default());
            self.cols = cols;
            self.rows = rows;
        }

        // Presenter path (runtime-probe-gated): the whole frame —
        // split-guard writes, resize/full-redraw prefix, DEC 2026 markers,
        // ANSI damage — is emitted as one contiguous write with exactly
        // one DEC pair. The legacy blocks below are intentionally
        // untouched for terminals where the probe did not enable sync.
        if self.presenter.is_some() {
            self.build_presenter_prefix(dims_changed, cols, rows, full_redraw);
            let just_resumed = self.guard.as_mut().is_some_and(|g| g.take_just_resumed());
            let full_damage: Vec<(usize, usize)>;
            let active_damage = if just_resumed {
                full_damage = (0..cols)
                    .flat_map(|x| (0..rows).map(move |y| (x, y)))
                    .collect();
                &full_damage[..]
            } else {
                damage
            };
            // Invariant: presenter is Some on this branch (checked above);
            // avoid an expect in favor of a silent no-op consistent with
            // the suspended-overlay branch above.
            let Some(presenter) = self.presenter.as_mut() else {
                return Ok(());
            };
            presenter.present_frame(&mut self.out, &self.prefix_buf, cells, cols, active_damage)?;
            if self.front.len() == cells.len() {
                self.front.clone_from_slice(cells);
            }
            return Ok(());
        }

        if dims_changed && self.is_overlay && self.split_scroll {
            let total_rows = forgum_platform::terminal_size().1 as usize;
            self._total_rows = total_rows;
            if total_rows > rows + 2 {
                let scroll_top = (rows + 2).min(total_rows);
                let _ = self.out.write_all(
                    format!("\x1b7\x1b[?6l\x1b[{scroll_top};{total_rows}r\x1b8").as_bytes(),
                );
                if let Some(ref mut guard) = self.guard {
                    guard.update_dimensions(scroll_top, total_rows, rows);
                }
            }
            if self.overlay_rows > rows {
                for y in (rows + 1)..=self.overlay_rows {
                    let _ = self
                        .out
                        .write_all(format!("\x1b7\x1b[{y};1H\x1b[2K\x1b8").as_bytes());
                }
            }
            self.overlay_rows = rows;
            let _ = self.out.flush();
        }

        if dims_changed && self.is_banner {
            let max_r = self.banner_rows.max(rows);
            for y in 0..max_r {
                let _ = self.out.write_all(b"\x1b8");
                if y > 0 {
                    let _ = self.out.write_all(format!("\x1b[{}B", y).as_bytes());
                }
                let _ = self.out.write_all(b"\x1b[2K");
            }
            let _ = self.out.write_all(b"\x1b8");
            self.banner_rows = rows;
            let _ = self.out.flush();
        }

        if (full_redraw || dims_changed) && !self.is_banner && !self.is_overlay {
            let _ = self.out.write_all(b"\x1b[2J\x1b[H");
        }

        let just_resumed = self.guard.as_mut().is_some_and(|g| g.take_just_resumed());
        let full_damage: Vec<(usize, usize)>;
        let active_damage = if just_resumed {
            full_damage = (0..cols)
                .flat_map(|x| (0..rows).map(move |y| (x, y)))
                .collect();
            &full_damage[..]
        } else {
            damage
        };

        if !active_damage.is_empty() {
            // Exactly one DEC pair per frame in all modes: never wrap when
            // the selected renderer already emits its own pair (this
            // removes the legacy SyncAnsiRenderer double-wrap). Renderers
            // that emit no markers keep the historical outer wrap.
            let sync =
                forgum_platform::detect_sync_support() && !self.renderer.emits_sync_markers();
            if sync {
                let _ = self.out.write_all(b"\x1b[?2026h");
            }
            // DEC 2026 END must be emitted even when render_damage
            // fails, or the terminal is left stuck in synchronized-update
            // mode (frame never presented). Capture, close, then propagate.
            let render_result =
                self.renderer
                    .render_damage(&mut self.out, cells, cols, active_damage);
            if sync {
                let _ = self.out.write_all(b"\x1b[?2026l");
            }
            let _ = self.out.flush();
            render_result?;
        }

        // Update front buffer by copying in the frame's cells.
        if self.front.len() == cells.len() {
            self.front.clone_from_slice(cells);
        }

        Ok(())
    }

    /// Render a frame received from the SIM thread (legacy compatibility).
    #[allow(dead_code)]
    fn render_frame(&mut self, frame: &Arc<Frame>) -> Result<(), Box<dyn std::error::Error>> {
        self.render_parts(
            &frame.cells,
            &frame.damage,
            frame.cols,
            frame.rows,
            frame.full_redraw,
        )
    }

    /// Render a recycled slot received from the SIM thread.
    fn render_slot(&mut self, slot: &FrameBufferSlot) -> Result<(), Box<dyn std::error::Error>> {
        self.render_parts(
            &slot.cells,
            &slot.damage,
            slot.cols,
            slot.rows,
            slot.full_redraw,
        )
    }
}

/// The RENDER thread entry point.
fn render_thread(mut state: RenderState, handoff: Arc<LatestFrameHandoff>, shutdown: ShutdownFlag) {
    while !shutdown.is_shutdown() {
        match handoff.frame_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(slot) => {
                let res = state.render_slot(&slot);
                let _ = handoff.recycle_tx.try_send(slot);
                if let Err(e) = res {
                    crate::log_error!("engine", "RENDER thread error in render_slot: {}", e);
                    eprintln!(
                        "forgum: render error: {}",
                        crate::sanitize::terminal_text(&e.to_string())
                    );
                    break;
                }
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                continue;
            }
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                crate::log_info!(
                    "engine",
                    "RENDER thread: SIM thread dropped sender, exiting"
                );
                break;
            }
        }
    }
    // Drain final frame if pending so 1-frame bursts are never dropped
    if let Ok(slot) = handoff.frame_rx.try_recv() {
        let _ = state.render_slot(&slot);
        let _ = handoff.recycle_tx.try_send(slot);
    }
    shutdown.trigger();

    // Clear and restore terminal on exit.
    if state.is_banner {
        let _ = state
            .out
            .write_all(format!("\x1b8\x1b[{}B\r\x1b[0m\x1b[?25h\n", state.banner_rows).as_bytes());
    } else if state.is_overlay {
        let mut clean_buf = Vec::new();
        for y in 1..=state.overlay_rows {
            clean_buf.extend_from_slice(format!("\x1b[{y};1H\x1b[2K").as_bytes());
        }
        // Unconditionally reset DECSTBM scroll margins, origin mode, and DECSLRM
        // so reserved terminal rows are completely restored for subsequent applications.
        clean_buf.extend_from_slice(b"\x1b[r\x1b[?6l\x1b[?69l\x1b[0m\x1b[?25h");
        // Clear space below and position cursor cleanly on the first unreserved row
        let prompt_row = (state.overlay_rows + 1).min(state.rows);
        clean_buf.extend_from_slice(format!("\x1b[{prompt_row};1H\x1b[J").as_bytes());
        let _ = state.out.write_all(&clean_buf);
    } else {
        let _ = state
            .out
            .write_all(b"\x1b[r\x1b[?6l\x1b[?69l\x1b[0m\x1b[?25h\n");
    }
    let _ = state.out.flush();
}

// ── Public API ─────────────────────────────────────────────────────

/// Run the 3-thread engine. Called from `render_loop_background` or
/// `render_loop_foreground` after initial setup.
///
/// This is the Phase 1.3-1.5 implementation: SIM thread owns simulation
/// state, RENDER thread owns terminal output, CONTROL thread handles
/// signals and control socket — no shared mutable state.
#[allow(clippy::too_many_arguments)]
pub fn run_engine(
    mut out: OutputHandle,
    config: SceneConfig,
    shutdown: ShutdownFlag,
    composed_text: Option<&str>,
    cow_dna: CowDna,
    instance_id: u32,
    data_dir: PathBuf,
    cmd_rx: &Option<crossbeam_channel::Receiver<ControlCmd>>,
    max_frames: u64,
    // Whether this loop owns the terminal's input. The foreground loop does;
    // the background loop never reads input (CI-enforced invariant). This is
    // independent of `config.background`: `--background --duration 0` still
    // renders on the main screen and must remain stoppable with q/Ctrl+C.
    allow_input: bool,
) -> Result<String, Box<dyn std::error::Error>> {
    forgum_platform::install_crash_safe_vt_hook(shutdown.clone());

    // Probe terminal size.
    let caps = forgum_platform::detect_capabilities();
    let cols = caps.width.max(1) as usize;
    let rows = caps.height.max(1) as usize;

    let initial_display = composed_text.unwrap_or(&config.text);
    let initial_text = if initial_display.is_empty() {
        effects::default_cow_text().to_string()
    } else {
        initial_display.to_string()
    };

    // Tiny-terminal guard.
    if cols < 20 || rows < 5 {
        let _ = out.write_all(crate::sanitize::terminal_text(&initial_text).as_bytes());
        let _ = out.write_all(b"\n");
        let _ = out.flush();
        return Ok(initial_text);
    }

    let active_composed = Arc::new(std::sync::RwLock::new(initial_text));

    // Create channels and zero-allocation frame recycle pool.
    let (control_tx, control_rx) = unbounded::<ControlMsg>();
    let handoff = Arc::new(LatestFrameHandoff::new(cols, rows));

    // Create SIM state.
    let sim = SimState::new(
        &config,
        cols,
        rows,
        cow_dna,
        instance_id,
        composed_text,
        data_dir.clone(),
        active_composed.clone(),
    );

    // Create RENDER state.
    let render_state = RenderState::new(cols, rows, out, resolve_subcell_mode(&config));

    // Forward external control commands to the internal channel.
    if let Some(external_rx) = cmd_rx {
        let tx = control_tx.clone();
        let external_rx = external_rx.clone();
        std::thread::Builder::new()
            .name("control-forward".into())
            .spawn(move || {
                while let Ok(cmd) = external_rx.recv() {
                    let msg = match cmd {
                        ControlCmd::Stop => ControlMsg::Stop,
                        ControlCmd::Pause => ControlMsg::Pause,
                        ControlCmd::Resume => ControlMsg::Resume,
                        ControlCmd::Effect(name) => ControlMsg::Effect(name),
                        ControlCmd::Speed(s) => ControlMsg::Speed(s),
                        ControlCmd::Cow(name) => ControlMsg::Cow(name),
                        ControlCmd::Text(text) => ControlMsg::Text(text),
                        ControlCmd::Think(text) => ControlMsg::Think(text),
                        ControlCmd::Eyes(eyes) => ControlMsg::Eyes(eyes),
                        ControlCmd::Tongue(tongue) => ControlMsg::Tongue(tongue),
                        ControlCmd::Color(color) => ControlMsg::ColorMode(color),
                        _ => continue,
                    };
                    if tx.send(msg).is_err() {
                        break;
                    }
                }
            })?;
    }

    // Spawn SIM and RENDER threads.
    let sim_shutdown = shutdown.clone();
    let render_shutdown = shutdown.clone();
    let sim_handoff = handoff.clone();
    let render_handoff = handoff.clone();
    let sim_start = Instant::now();
    let start_frames = FRAME_COUNT.load(Ordering::Relaxed);

    let sim_handle = std::thread::Builder::new()
        .name("sim".into())
        .spawn(move || {
            sim_thread(sim, control_rx, sim_handoff, sim_shutdown, max_frames);
        })?;

    let render_handle = std::thread::Builder::new()
        .name("render".into())
        .spawn(move || {
            render_thread(render_state, render_handoff, render_shutdown);
        })?;

    // CONTROL thread (main thread): wait for shutdown signal.
    // In foreground mode, poll keyboard for Ctrl+C (\x03), 'q', 'Q', Esc.
    // Dual resize detection: crossterm Event::Resize + proactive terminal::size() polling every 30-50ms.
    let mut cur_cols = cols;
    let mut cur_rows = rows;
    let deadline = if config.duration > 0 {
        Some(Instant::now() + Duration::from_secs(config.duration as u64))
    } else {
        None
    };

    while !shutdown.is_shutdown() {
        if let Some(dl) = deadline {
            if Instant::now() >= dl {
                shutdown.trigger();
                break;
            }
        }
        if allow_input {
            if let Ok(true) = crossterm::event::poll(Duration::from_millis(30)) {
                match crossterm::event::read() {
                    Ok(crossterm::event::Event::Key(key)) => {
                        use crossterm::event::{KeyCode, KeyModifiers};
                        if (key.code == KeyCode::Char('c')
                            && key.modifiers.contains(KeyModifiers::CONTROL))
                            || key.code == KeyCode::Char('q')
                            || key.code == KeyCode::Char('Q')
                            || key.code == KeyCode::Esc
                        {
                            shutdown.trigger();
                            break;
                        }
                    }
                    Ok(crossterm::event::Event::Resize(w, h)) => {
                        let w = (w.max(1)) as usize;
                        let h = (h.max(1)) as usize;
                        if w != cur_cols || h != cur_rows {
                            cur_cols = w;
                            cur_rows = h;
                            let _ = control_tx.send(ControlMsg::Resize {
                                cols: w as u16,
                                rows: h as u16,
                            });
                        }
                    }
                    _ => {}
                }
            }
            if let Ok((w, h)) = crossterm::terminal::size() {
                let w = (w.max(1)) as usize;
                let h = (h.max(1)) as usize;
                if w != cur_cols || h != cur_rows {
                    cur_cols = w;
                    cur_rows = h;
                    let _ = control_tx.send(ControlMsg::Resize {
                        cols: w as u16,
                        rows: h as u16,
                    });
                }
            }
        } else {
            if let Ok((w, h)) = crossterm::terminal::size() {
                let w = (w.max(1)) as usize;
                let h = (h.max(1)) as usize;
                if w != cur_cols || h != cur_rows {
                    cur_cols = w;
                    cur_rows = h;
                    let _ = control_tx.send(ControlMsg::Resize {
                        cols: w as u16,
                        rows: h as u16,
                    });
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    // Join threads.
    let _ = sim_handle.join();
    let _ = render_handle.join();

    if config.profile {
        let total_time = sim_start.elapsed().as_secs_f64();
        let rendered_frames = FRAME_COUNT
            .load(Ordering::Relaxed)
            .saturating_sub(start_frames);
        let dropped = handoff.dropped_frames.load(Ordering::Relaxed);
        let avg_fps = if total_time > 0.0 {
            rendered_frames as f64 / total_time
        } else {
            0.0
        };
        eprintln!(
            "[forgum::profile] Total time: {:.3}s | Rendered frames: {} | Avg FPS: {:.1} | Dropped frames: {}",
            total_time, rendered_frames, avg_fps, dropped
        );
    }

    let final_text = active_composed
        .read()
        .map(|t| t.clone())
        .unwrap_or_default();
    Ok(final_text)
}

/// Run the 3-thread engine in banner mode (inline above prompt without alternate screen).
#[allow(clippy::too_many_arguments)]
pub fn run_engine_banner(
    mut out: OutputHandle,
    config: SceneConfig,
    shutdown: ShutdownFlag,
    composed_text: Option<&str>,
    cow_dna: CowDna,
    instance_id: u32,
    data_dir: PathBuf,
    cmd_rx: &Option<crossbeam_channel::Receiver<ControlCmd>>,
    max_frames: u64,
    banner_rows: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    forgum_platform::install_crash_safe_vt_hook(shutdown.clone());

    let caps = forgum_platform::detect_capabilities();
    let cols = caps.width.max(20) as usize;
    let rows = banner_rows.max(1);

    if cols < 20 || rows < 1 {
        let cow_display = composed_text.unwrap_or(&config.text);
        let cow_text = if cow_display.is_empty() {
            effects::default_cow_text().to_string()
        } else {
            cow_display.to_string()
        };
        let _ = out.write_all(crate::sanitize::terminal_text(&cow_text).as_bytes());
        let _ = out.write_all(b"\n");
        let _ = out.flush();
        return Ok(());
    }

    let (control_tx, control_rx) = unbounded::<ControlMsg>();
    let handoff = Arc::new(LatestFrameHandoff::new(cols, rows));

    let active_composed = Arc::new(std::sync::RwLock::new(String::new()));
    let sim = SimState::new(
        &config,
        cols,
        rows,
        cow_dna,
        instance_id,
        composed_text,
        data_dir.clone(),
        active_composed,
    );

    let render_state = RenderState::new_banner(cols, rows, out, resolve_subcell_mode(&config));

    if let Some(external_rx) = cmd_rx {
        let tx = control_tx.clone();
        let external_rx = external_rx.clone();
        std::thread::Builder::new()
            .name("control-forward".into())
            .spawn(move || {
                while let Ok(cmd) = external_rx.recv() {
                    let msg = match cmd {
                        ControlCmd::Stop => ControlMsg::Stop,
                        ControlCmd::Pause => ControlMsg::Pause,
                        ControlCmd::Resume => ControlMsg::Resume,
                        ControlCmd::Effect(name) => ControlMsg::Effect(name),
                        ControlCmd::Speed(s) => ControlMsg::Speed(s),
                        ControlCmd::Cow(name) => ControlMsg::Cow(name),
                        ControlCmd::Text(text) => ControlMsg::Text(text),
                        ControlCmd::Think(text) => ControlMsg::Think(text),
                        ControlCmd::Eyes(eyes) => ControlMsg::Eyes(eyes),
                        ControlCmd::Tongue(tongue) => ControlMsg::Tongue(tongue),
                        ControlCmd::Color(color) => ControlMsg::ColorMode(color),
                        _ => continue,
                    };
                    if tx.send(msg).is_err() {
                        break;
                    }
                }
            })?;
    }

    let sim_shutdown = shutdown.clone();
    let render_shutdown = shutdown.clone();
    let sim_handoff = handoff.clone();
    let render_handoff = handoff.clone();
    let sim_start = Instant::now();
    let start_frames = FRAME_COUNT.load(Ordering::Relaxed);

    let sim_handle = std::thread::Builder::new()
        .name("sim".into())
        .spawn(move || {
            sim_thread(sim, control_rx, sim_handoff, sim_shutdown, max_frames);
        })?;

    let render_handle = std::thread::Builder::new()
        .name("render".into())
        .spawn(move || {
            render_thread(render_state, render_handoff, render_shutdown);
        })?;

    // In banner mode, strictly no tty reads — wait for frames or signal
    let mut cur_cols = cols;
    let cur_rows = rows;
    let deadline = if config.duration > 0 {
        Some(Instant::now() + Duration::from_secs(config.duration as u64))
    } else if max_frames == 1 {
        Some(Instant::now() + Duration::from_millis(500))
    } else {
        None
    };

    while !shutdown.is_shutdown() {
        if let Some(dl) = deadline {
            if Instant::now() >= dl {
                shutdown.trigger();
                break;
            }
        }
        let (w_u16, _) = forgum_platform::terminal_size();
        let w = (w_u16.max(20)) as usize;
        if w != cur_cols {
            cur_cols = w;
            let _ = control_tx.send(ControlMsg::Resize {
                cols: w as u16,
                rows: cur_rows as u16,
            });
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    let _ = sim_handle.join();
    let _ = render_handle.join();

    if config.profile {
        let total_time = sim_start.elapsed().as_secs_f64();
        let rendered_frames = FRAME_COUNT
            .load(Ordering::Relaxed)
            .saturating_sub(start_frames);
        let dropped = handoff.dropped_frames.load(Ordering::Relaxed);
        let avg_fps = if total_time > 0.0 {
            rendered_frames as f64 / total_time
        } else {
            0.0
        };
        eprintln!(
            "[forgum::profile] Total time: {:.3}s | Rendered frames: {} | Avg FPS: {:.1} | Dropped frames: {}",
            total_time, rendered_frames, avg_fps, dropped
        );
    }

    Ok(())
}

/// Run the 3-thread engine in overlay mode (continuous background animation above the prompt).
#[allow(clippy::too_many_arguments)]
pub fn run_engine_overlay(
    mut out: OutputHandle,
    config: SceneConfig,
    shutdown: ShutdownFlag,
    composed_text: Option<&str>,
    cow_dna: CowDna,
    instance_id: u32,
    data_dir: PathBuf,
    cmd_rx: &Option<crossbeam_channel::Receiver<ControlCmd>>,
    max_frames: u64,
    overlay_rows: usize,
    overlay_cols: usize,
    parent_pid: Option<u32>,
) -> Result<(), Box<dyn std::error::Error>> {
    let caps = forgum_platform::detect_capabilities();
    let total_cols = caps.width.max(20) as usize;
    let total_rows = caps.height.max(1) as usize;
    let cols = overlay_cols.min(total_cols).max(20);
    let rows = overlay_rows.min(total_rows.saturating_sub(4)).max(1);

    if cols < 20 || rows < 1 {
        let cow_display = composed_text.unwrap_or(&config.text);
        let cow_text = if cow_display.is_empty() {
            effects::default_cow_text().to_string()
        } else {
            cow_display.to_string()
        };
        let _ = out.write_all(crate::sanitize::terminal_text(&cow_text).as_bytes());
        let _ = out.write_all(b"\n");
        let _ = out.flush();
        return Ok(());
    }

    // Mode 1: Pure DECSTBM margin split
    // Only lock scroll margins if enabled AND the terminal emulator supports DECSTBM
    let can_split_scroll = config.split_scroll && caps.emulator.supports_decstbm();
    if can_split_scroll && total_rows > rows + 2 {
        let scroll_top = (rows + 2).min(total_rows);
        let _ = out.write_all(
            format!("\x1b[?6l\x1b[{scroll_top};{total_rows}r\x1b[{scroll_top};1H").as_bytes(),
        );
        let _ = out.flush();
    }

    crate::log_info!(
        "engine",
        "Engine overlay initialized: {}x{} @ {} fps (cow='{}', effect='{}', split_scroll={}, can_split_scroll={})",
        cols,
        rows,
        config.fps,
        config.cow,
        config.effect,
        config.split_scroll,
        can_split_scroll
    );

    let (control_tx, control_rx) = unbounded::<ControlMsg>();
    let handoff = Arc::new(LatestFrameHandoff::new(cols, rows));

    let active_composed = Arc::new(std::sync::RwLock::new(String::new()));
    let sim = SimState::new(
        &config,
        cols,
        rows,
        cow_dna,
        instance_id,
        composed_text,
        data_dir.clone(),
        active_composed,
    );

    let render_state = RenderState::new_overlay(
        cols,
        rows,
        total_rows,
        can_split_scroll,
        parent_pid,
        out,
        resolve_subcell_mode(&config),
    );

    if let Some(external_rx) = cmd_rx {
        let tx = control_tx.clone();
        let external_rx = external_rx.clone();
        std::thread::Builder::new()
            .name("control-forward".into())
            .spawn(move || {
                while let Ok(cmd) = external_rx.recv() {
                    let msg = match cmd {
                        ControlCmd::Stop => ControlMsg::Stop,
                        ControlCmd::Pause => ControlMsg::Pause,
                        ControlCmd::Resume => ControlMsg::Resume,
                        ControlCmd::Effect(name) => ControlMsg::Effect(name),
                        ControlCmd::Speed(s) => ControlMsg::Speed(s),
                        ControlCmd::Cow(name) => ControlMsg::Cow(name),
                        ControlCmd::Text(text) => ControlMsg::Text(text),
                        ControlCmd::Think(text) => ControlMsg::Think(text),
                        ControlCmd::Eyes(eyes) => ControlMsg::Eyes(eyes),
                        ControlCmd::Tongue(tongue) => ControlMsg::Tongue(tongue),
                        ControlCmd::Color(color) => ControlMsg::ColorMode(color),
                        _ => continue,
                    };
                    if tx.send(msg).is_err() {
                        break;
                    }
                }
            })?;
    }

    let sim_shutdown = shutdown.clone();
    let render_shutdown = shutdown.clone();
    let sim_handoff = handoff.clone();
    let render_handoff = handoff.clone();
    let sim_start = Instant::now();
    let start_frames = FRAME_COUNT.load(Ordering::Relaxed);

    let sim_handle = std::thread::Builder::new()
        .name("sim".into())
        .spawn(move || {
            sim_thread(sim, control_rx, sim_handoff, sim_shutdown, max_frames);
        })?;

    let render_handle = std::thread::Builder::new()
        .name("render".into())
        .spawn(move || {
            render_thread(render_state, render_handoff, render_shutdown);
        })?;

    // In overlay mode, never touch or intercept stdin. Stdin belongs entirely to the active shell.
    // Dynamic resize detection polls terminal::size() and notifies the SIM thread via control channel.
    let mut cur_total_cols = total_cols;
    let mut cur_total_rows = total_rows;
    let cow_display = composed_text.unwrap_or(&config.text);
    let cow_foot = effects::find_cow_foot_y(cow_display);
    let req_lines = (cow_foot + 4)
        .max(cow_display.lines().count() + 3)
        .max(6)
        .max(overlay_rows);
    let req_cols = cow_display
        .lines()
        .map(crate::cow::str_display_width)
        .max()
        .unwrap_or(0);

    let deadline = if config.duration > 0 {
        Some(Instant::now() + Duration::from_secs(config.duration as u64))
    } else {
        None
    };

    while !shutdown.is_shutdown() {
        if let Some(dl) = deadline {
            if Instant::now() >= dl {
                shutdown.trigger();
                break;
            }
        }
        let (w_u16, h_u16) = forgum_platform::terminal_size();
        let w = (w_u16.max(20)) as usize;
        let h = (h_u16.max(1)) as usize;
        if w != cur_total_cols || h != cur_total_rows {
            cur_total_cols = w;
            cur_total_rows = h;
            let (new_cols, new_rows) = crate::render::compute_reserved_dimensions_with_cols(
                w, h, req_lines, req_cols, &config,
            );
            let session_id = forgum_platform::detect_session_id();
            let socket_path = forgum_platform::control_socket_path(&session_id);
            let _ = crate::daemon::write_daemon_state(
                instance_id,
                new_rows as u16,
                new_cols as u16,
                &socket_path,
            );
            crate::log_debug!(
                "engine",
                "Terminal resized to {}x{}; reserved canvas set to {}x{}",
                w,
                h,
                new_cols,
                new_rows
            );
            let _ = control_tx.send(ControlMsg::Resize {
                cols: new_cols as u16,
                rows: new_rows as u16,
            });
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let _ = sim_handle.join();
    let _ = render_handle.join();

    if config.profile {
        let total_time = sim_start.elapsed().as_secs_f64();
        let rendered_frames = FRAME_COUNT
            .load(Ordering::Relaxed)
            .saturating_sub(start_frames);
        let dropped = handoff.dropped_frames.load(Ordering::Relaxed);
        let avg_fps = if total_time > 0.0 {
            rendered_frames as f64 / total_time
        } else {
            0.0
        };
        eprintln!(
            "[forgum::profile] Total time: {:.3}s | Rendered frames: {} | Avg FPS: {:.1} | Dropped frames: {}",
            total_time, rendered_frames, avg_fps, dropped
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presenter_request_skips_probe_when_graphics_available() {
        // Review round 1 (MED-1): the graphics veto must short-circuit
        // BEFORE the DECRQM probe runs — the probe consumes stdin and must
        // not fire when the presenter is predetermined off.
        let probe_called = std::cell::Cell::new(false);
        let r = presenter_requested_with(true, || {
            probe_called.set(true);
            true
        });
        assert!(!r);
        assert!(
            !probe_called.get(),
            "probe must not run when graphics vetoes the presenter"
        );

        let probe_called = std::cell::Cell::new(false);
        let r = presenter_requested_with(false, || {
            probe_called.set(true);
            true
        });
        assert!(r);
        assert!(probe_called.get());

        assert!(!presenter_requested_with(false, || false));
    }

    #[test]
    fn frame_clone_produces_independent_snapshot() {
        let cells = vec![Cell::default(); 80 * 24];
        let frame = Arc::new(Frame {
            cells: cells.clone(),
            damage: vec![],
            cols: 80,
            rows: 24,
            full_redraw: false,
        });
        let frame2 = frame.clone();
        assert_eq!(frame.cells.len(), frame2.cells.len());
    }

    #[test]
    fn control_msg_variants_compile() {
        let msgs = [
            ControlMsg::Stop,
            ControlMsg::Pause,
            ControlMsg::Resume,
            ControlMsg::Effect("aurora".into()),
            ControlMsg::Speed(1.5),
            ControlMsg::Cow("dragon".into()),
            ControlMsg::Text("hello".into()),
            ControlMsg::Eyes("^^".into()),
            ControlMsg::Tongue("U ".into()),
            ControlMsg::ColorMode("rainbow".into()),
            ControlMsg::Resize { cols: 80, rows: 24 },
        ];
        assert_eq!(msgs.len(), 11);
    }

    #[test]
    fn sim_tick_damage_bounded_to_changed_cells() {
        // SimState::new sets the process-wide anisotropy (default 16 here);
        // serialize with the aniso tests so it cannot overwrite their level.
        let _guard = crate::color::ANISO_TEST_LOCK.lock().unwrap();
        let data_dir = std::env::temp_dir().join("forgum_test_damage");
        let _ = std::fs::create_dir_all(&data_dir);
        let config = SceneConfig::default();
        let cow_dna = CowDna::default();
        let active = Arc::new(std::sync::RwLock::new(String::new()));
        let mut sim = SimState::new(&config, 40, 12, cow_dna, 0, None, data_dir.clone(), active);

        let dt = Duration::from_secs_f32(1.0 / 30.0);

        // First tick: initial render.
        let frame1 = sim.tick(dt, dt);
        assert_eq!(frame1.cols, 40);

        // Second tick: same static cow, no animation change → zero or minimal damage.
        let frame2 = sim.tick(dt, dt);
        let total_cells = 40 * 12;
        assert!(
            frame2.damage.len() < total_cells / 4,
            "second tick on static cow should have minimal damage, got {} out of {total_cells}",
            frame2.damage.len(),
        );

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn sim_tick_produces_valid_frame() {
        // SimState::new sets the process-wide anisotropy (default 16 here);
        // serialize with the aniso tests so it cannot overwrite their level.
        let _guard = crate::color::ANISO_TEST_LOCK.lock().unwrap();
        let data_dir = std::env::temp_dir().join("forgum_test_frame");
        let _ = std::fs::create_dir_all(&data_dir);
        let config = SceneConfig::default();
        let cow_dna = CowDna::default();
        let active = Arc::new(std::sync::RwLock::new(String::new()));
        let mut sim = SimState::new(&config, 40, 12, cow_dna, 0, None, data_dir.clone(), active);

        let dt = Duration::from_secs_f32(1.0 / 30.0);
        let frame = sim.tick(dt, dt);
        assert_eq!(frame.cols, 40);
        assert_eq!(frame.rows, 12);
        assert_eq!(frame.cells.len(), 40 * 12);
        assert!(
            !frame.damage.is_empty(),
            "first tick must produce some damage"
        );

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn sim_hot_swap_eyes_tongue_color_updates_state() {
        // SimState::new sets the process-wide anisotropy (default 16 here);
        // serialize with the aniso tests so it cannot overwrite their level.
        let _guard = crate::color::ANISO_TEST_LOCK.lock().unwrap();
        let data_dir = std::env::temp_dir().join("forgum_test_hot_swap");
        let _ = std::fs::create_dir_all(&data_dir);
        let config = SceneConfig::default();
        let cow_dna = CowDna::default();
        let active = Arc::new(std::sync::RwLock::new(String::new()));
        let mut sim = SimState::new(&config, 40, 12, cow_dna, 0, None, data_dir.clone(), active);

        // Eyes hot-swap
        sim.handle_hot_swap(&ControlMsg::Eyes("^^".into()));
        assert_eq!(sim.config.eyes, "^^");

        // Tongue hot-swap
        sim.handle_hot_swap(&ControlMsg::Tongue("U ".into()));
        assert_eq!(sim.config.tongue, "U ");

        // ColorMode hot-swap
        sim.handle_hot_swap(&ControlMsg::ColorMode("rainbow".into()));
        assert_eq!(sim.config.color_mode, "rainbow");

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn sim_hot_swap_neutralizes_osc52_in_eyes_tongue_effect_colormode() {
        // R-7: control-socket payloads must be neutralized at EVERY
        // hot-swap arm, not just Text/Think. A raw ESC]52;...BEL over
        // the IPC socket must never be stored (it is later expanded
        // into cow art / emitted verbatim by the renderer).
        use crate::sanitize::test_helpers::{
            assert_no_singleline_injection, assert_no_terminal_injection, poisoned,
        };
        let _guard = crate::color::ANISO_TEST_LOCK.lock().unwrap();
        let data_dir = std::env::temp_dir().join("forgum_test_hot_swap_poison");
        let _ = std::fs::create_dir_all(&data_dir);
        let config = SceneConfig::default();
        let cow_dna = CowDna::default();
        let active = Arc::new(std::sync::RwLock::new(String::new()));
        let mut sim = SimState::new(&config, 40, 12, cow_dna, 0, None, data_dir.clone(), active);

        sim.handle_hot_swap(&ControlMsg::Eyes(poisoned("^^")));
        assert_no_singleline_injection(&sim.config.eyes);
        assert!(sim.config.eyes.contains("^^"));

        sim.handle_hot_swap(&ControlMsg::Tongue(poisoned("U ")));
        assert_no_singleline_injection(&sim.config.tongue);
        assert!(sim.config.tongue.contains("U"));

        sim.handle_hot_swap(&ControlMsg::Effect(poisoned("walk")));
        assert_no_terminal_injection(&sim.config.effect);
        assert!(sim.config.effect.contains("walk"));

        // ColorMode: the poisoned "natural" must ALSO match the
        // sanitized comparison (natural palette refresh branch).
        sim.handle_hot_swap(&ControlMsg::ColorMode(poisoned("natural")));
        assert_no_singleline_injection(&sim.config.color_mode);
        assert_eq!(sim.config.color_mode, "natural");

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn resolve_subcell_mode_routes_render_mode_config() {
        use crate::framebuffer::SubCellMode;

        // Default (no flag): 1x1 ASCII baseline — byte-identical to the
        // historical render path, so golden renders stay green.
        let cfg = SceneConfig::default();
        assert_eq!(cfg.render_mode, None);
        assert_eq!(resolve_subcell_mode(&cfg), SubCellMode::Ascii1x1);

        let cfg = SceneConfig {
            render_mode: Some("ascii".to_string()),
            ..Default::default()
        };
        assert_eq!(resolve_subcell_mode(&cfg), SubCellMode::Ascii1x1);

        // C-2: the scene framebuffer is cell-resolution, so sub-cell
        // modes must fall back to 1x1 ASCII (full viewport) instead of
        // squashing into the top-left. This holds for halfblock (the
        // cli quarantine target for braille/hybrid) and for braille/
        // hybrid reaching here via programmatic scenes (I-R5).
        let cfg = SceneConfig {
            render_mode: Some("halfblock".to_string()),
            ..Default::default()
        };
        assert_eq!(resolve_subcell_mode(&cfg), SubCellMode::Ascii1x1);

        let cfg = SceneConfig {
            render_mode: Some("braille".to_string()),
            ..Default::default()
        };
        assert_eq!(resolve_subcell_mode(&cfg), SubCellMode::Ascii1x1);

        let cfg = SceneConfig {
            render_mode: Some("HYBRID".to_string()),
            ..Default::default()
        };
        assert_eq!(resolve_subcell_mode(&cfg), SubCellMode::Ascii1x1);
    }

    #[test]
    fn sim_state_applies_anisotropic_filtering_from_config() {
        let _guard = crate::color::ANISO_TEST_LOCK.lock().unwrap();
        let data_dir = std::env::temp_dir().join("forgum_test_aniso");
        let _ = std::fs::create_dir_all(&data_dir);

        let config = SceneConfig {
            anisotropic_filtering: 4,
            ..Default::default()
        };
        let cow_dna = CowDna::default();
        let active = Arc::new(std::sync::RwLock::new(String::new()));
        let _sim = SimState::new(&config, 40, 12, cow_dna, 0, None, data_dir.clone(), active);
        assert_eq!(
            crate::color::active_anisotropy(),
            4,
            "--aniso must reach the palette sampler via SimState::new"
        );

        // Default config leaves the historical 16x behavior untouched.
        let config = SceneConfig::default();
        assert_eq!(config.anisotropic_filtering, 16);
        let cow_dna = CowDna::default();
        let active = Arc::new(std::sync::RwLock::new(String::new()));
        let _sim = SimState::new(&config, 40, 12, cow_dna, 0, None, data_dir.clone(), active);
        assert_eq!(crate::color::active_anisotropy(), 16);

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn frame_pacer_periods_exact_for_60_120_144_240() {
        for fps in [60u32, 120, 144, 240] {
            let expected = Duration::from_nanos(1_000_000_000 / u64::from(fps));
            assert_eq!(
                FramePacer::period_for_fps(fps),
                expected,
                "{fps} Hz period must be exact"
            );
            assert_eq!(FramePacer::new(fps).target_period(), expected);
            assert_eq!(
                FramePacer::new(fps).target_period_nanos(),
                expected.as_nanos() as u64
            );
        }
        // Legacy alias is the same type (no API break for existing callers).
        let alias: LiquidFrameGovernor = FramePacer::new(144);
        assert_eq!(alias.target_period(), FramePacer::period_for_fps(144));
    }

    #[test]
    fn frame_pacer_plan_coarse_sleep_spin_and_overrun() {
        let mut pacer = FramePacer::new(60);
        let now = Instant::now();

        pacer.next_deadline = now + Duration::from_millis(10);
        assert_eq!(
            pacer.plan(now),
            PacePlan::Sleep {
                coarse: Duration::from_micros(8500),
                spin: Duration::from_micros(1500),
            },
            "10 ms to deadline = 8.5 ms coarse sleep + 1.5 ms spin tail"
        );

        pacer.next_deadline = now + Duration::from_millis(1);
        assert_eq!(
            pacer.plan(now),
            PacePlan::Spin {
                spin: Duration::from_millis(1)
            },
            "inside the spin window there is no coarse sleep"
        );

        assert_eq!(
            pacer.plan(now + Duration::from_millis(5)),
            PacePlan::Overrun {
                late_by: Duration::from_millis(4)
            },
            "past deadline is an overrun, never a sleep"
        );
    }

    #[test]
    fn frame_pacer_clamped_dt_and_drain_drops_backlog_without_burst() {
        let mut pacer = FramePacer::new(60);
        let t0 = Instant::now();
        pacer.last_instant = t0;

        // A 10 s stall contributes at most MAX_FRAME_TIME of sim dt.
        let dt = pacer.clamped_dt(t0 + Duration::from_secs(10));
        assert_eq!(dt, MAX_FRAME_TIME, "dt must clamp to MAX_FRAME_TIME");
        assert!((pacer.elapsed_secs - MAX_FRAME_TIME).abs() < 1e-9);

        // Huge fixed-step backlog: at most MAX_FIXED_STEPS_PER_FRAME run;
        // the excess whole steps are clamped out of elapsed_secs too
        // (R-1), never dropped silently against the scenery clock.
        pacer.accumulator = 100.0 * FIXED_SIM_DT;
        let elapsed_before = pacer.elapsed_secs;
        let mut integrated = 0usize;
        let steps = pacer.drain_fixed(|d| {
            integrated += 1;
            assert!((d - FIXED_SIM_DT).abs() < 1e-12);
        });
        assert_eq!(steps, MAX_FIXED_STEPS_PER_FRAME);
        assert_eq!(integrated, MAX_FIXED_STEPS_PER_FRAME);
        assert_eq!(pacer.dropped_steps, 100 - MAX_FIXED_STEPS_PER_FRAME as u64);
        assert!(
            pacer.accumulator < FIXED_SIM_DT,
            "only the sub-step remainder is kept, got {}",
            pacer.accumulator
        );
        assert!(
            pacer.elapsed_secs <= elapsed_before,
            "elapsed must be clamped down by the dropped step time"
        );
    }

    #[test]
    fn frame_pacer_low_fps_steps_stay_in_sync_with_elapsed() {
        // R-1 regression: at 9 FPS (battery throttle) a frame needs ~13
        // fixed steps — more than the old cap of 8. All must run so
        // physics/walk stay in sync with elapsed-time scenery.
        let mut pacer = FramePacer::new(9);
        let t0 = Instant::now();
        pacer.last_instant = t0;
        let dt = pacer.clamped_dt(t0 + Duration::from_millis(111));
        let mut integrated = 0usize;
        let steps = pacer.drain_fixed(|_| integrated += 1);
        assert!(steps > 8, "low-FPS frame must run >8 steps, ran {steps}");
        assert_eq!(steps, integrated);
        assert_eq!(pacer.dropped_steps, 0);
        // Sync invariant: elapsed == stepped time + sub-step remainder.
        let accounted = steps as f64 * FIXED_SIM_DT + pacer.accumulator;
        assert!(
            (pacer.elapsed_secs - accounted).abs() < 1e-9,
            "elapsed {} vs stepped+remainder {}",
            pacer.elapsed_secs,
            accounted
        );
        assert!((dt - pacer.accumulator - steps as f64 * FIXED_SIM_DT).abs() < 1e-9);
    }

    #[test]
    fn frame_pacer_overrun_resyncs_immediately_without_catchup() {
        let mut pacer = FramePacer::new(60);
        pacer.next_deadline = Instant::now()
            .checked_sub(Duration::from_millis(50))
            .expect("instant arithmetic");
        let started = Instant::now();
        pacer.pace_frame(&ShutdownFlag::new());
        let took = started.elapsed();
        assert!(
            took < Duration::from_millis(20),
            "overrun must not sleep or replay missed beats (took {took:?})"
        );
        assert_eq!(pacer.overrun_count, 1);
        assert!(
            pacer.next_deadline > Instant::now(),
            "deadline resynced one period into the future"
        );
    }

    #[test]
    fn frame_pacer_waits_about_one_period_at_240hz() {
        let mut pacer = FramePacer::new(240);
        let started = Instant::now();
        pacer.pace_frame(&ShutdownFlag::new());
        let took = started.elapsed();
        assert!(
            took >= Duration::from_millis(2),
            "240 Hz pacer must wait ~4.17 ms, took {took:?}"
        );
        assert!(
            took < Duration::from_millis(100),
            "240 Hz pacer must not oversleep, took {took:?}"
        );
        // A loaded CI scheduler can overshoot the first 4.17 ms deadline, which
        // legitimately records one resync. One pace_frame call can never burst
        // more than one overrun (it resyncs instead of replaying), so bound it
        // rather than requiring exact zero on every machine.
        assert!(
            pacer.overrun_count <= 1,
            "240 Hz pacer must not burst, overruns: {}",
            pacer.overrun_count
        );
    }

    #[test]
    fn frame_pacer_returns_promptly_when_shutdown_set() {
        let mut pacer = FramePacer::new(60);
        let flag = ShutdownFlag::new();
        flag.trigger();
        let started = Instant::now();
        pacer.pace_frame(&flag);
        assert!(
            started.elapsed() < Duration::from_millis(50),
            "shutdown must interrupt coarse sleep/spin promptly"
        );
    }

    #[test]
    fn frame_pacer_set_fps_resyncs_deadline() {
        let mut pacer = FramePacer::new(60);
        pacer.set_fps(240);
        assert_eq!(
            pacer.target_period(),
            Duration::from_nanos(1_000_000_000 / 240)
        );
        let now = Instant::now();
        assert!(pacer.next_deadline > now, "deadline re-anchored in future");
        assert!(
            pacer.next_deadline <= now + pacer.target_period() + Duration::from_millis(5),
            "deadline is now + new period (no stale 60 Hz deadline)"
        );
    }
}
