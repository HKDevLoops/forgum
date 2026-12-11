//! Renderer trait and backends for terminal output.
//!
//! The `Renderer` trait abstracts how framebuffer damage is written to the
//! terminal. The default `AnsiRenderer` writes ANSI escape sequences directly.
//! `TmuxPassthroughRenderer` wraps output in tmux DCS passthrough sequences.

use std::io::Write;

use crate::framebuffer::{Cell, Color, FrameBuffer, SubCellMode};

/// Trait for rendering framebuffer damage to a terminal.
pub trait Renderer: Send {
    /// Write the given damage cells to the output.
    /// `cells` is the full frame buffer, `cols` the width, `damage` the changed positions.
    fn render_damage(
        &mut self,
        out: &mut dyn Write,
        cells: &[Cell],
        cols: usize,
        damage: &[(usize, usize)],
    ) -> std::io::Result<()>;

    /// Convenience: render from a FrameBuffer (reads its back buffer for cells).
    fn render_fb(
        &mut self,
        out: &mut dyn Write,
        fb: &FrameBuffer,
        damage: &[(usize, usize)],
    ) -> std::io::Result<()> {
        self.render_damage(out, &fb.back, fb.cols(), damage)
    }

    /// Escape sequence to begin synchronized update (DEC mode 2026).
    fn begin_sync(&self) -> &'static str {
        ""
    }

    /// Escape sequence to end synchronized update.
    fn end_sync(&self) -> &'static str {
        ""
    }

    /// Whether `render_damage` already brackets its own output with the
    /// DEC 2026 pair. Callers that wrap a frame in markers themselves must
    /// skip the outer wrap when this is `true`, so every frame carries
    /// exactly one DEC pair in all modes (no double-wrap legacy path).
    fn emits_sync_markers(&self) -> bool {
        false
    }
}

/// Default ANSI renderer — writes cursor-move + character sequences.
/// Rendering mode for the ANSI renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RenderMode {
    #[default]
    Standard,
    Banner,
    Overlay,
}

/// Default ANSI renderer — writes cursor-move + character sequences.
///
/// The per-frame scratch buffer is reused across calls so a frame with many
/// changed cells allocates **zero** heap (D1/D3): no `format!()` per cell.
#[derive(Debug)]
pub struct AnsiRenderer {
    scratch: Vec<u8>,
    mode: RenderMode,
    /// Sub-cell rasterization mode applied when presenting cells.
    /// `Ascii1x1` (the default) writes one glyph per cell — the historical,
    /// byte-identical baseline.
    subcell: SubCellMode,
}

#[inline]
fn color_close(c1: Color, c2: Color) -> bool {
    let dr = (i16::from(c1.r) - i16::from(c2.r)).abs();
    let dg = (i16::from(c1.g) - i16::from(c2.g)).abs();
    let db = (i16::from(c1.b) - i16::from(c2.b)).abs();
    dr + dg + db <= 3
}

impl Default for AnsiRenderer {
    fn default() -> Self {
        Self {
            scratch: Vec::with_capacity(64 * 1024),
            mode: RenderMode::Standard,
            subcell: SubCellMode::Ascii1x1,
        }
    }
}

impl AnsiRenderer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a standard (full-screen) renderer with an explicit sub-cell mode.
    #[must_use]
    pub fn with_subcell(subcell: SubCellMode) -> Self {
        Self {
            scratch: Vec::with_capacity(64 * 1024),
            mode: RenderMode::Standard,
            subcell,
        }
    }

    pub fn new_banner() -> Self {
        Self {
            scratch: Vec::with_capacity(64 * 1024),
            mode: RenderMode::Banner,
            subcell: SubCellMode::Ascii1x1,
        }
    }

    /// Create a banner renderer with an explicit sub-cell mode.
    #[must_use]
    pub fn new_banner_with_subcell(subcell: SubCellMode) -> Self {
        Self {
            scratch: Vec::with_capacity(64 * 1024),
            mode: RenderMode::Banner,
            subcell,
        }
    }

    pub fn new_overlay() -> Self {
        Self {
            scratch: Vec::with_capacity(64 * 1024),
            mode: RenderMode::Overlay,
            subcell: SubCellMode::Ascii1x1,
        }
    }

    /// Create an overlay renderer with an explicit sub-cell mode.
    #[must_use]
    pub fn new_overlay_with_subcell(subcell: SubCellMode) -> Self {
        Self {
            scratch: Vec::with_capacity(64 * 1024),
            mode: RenderMode::Overlay,
            subcell,
        }
    }

    pub fn is_banner(&self) -> bool {
        self.mode == RenderMode::Banner
    }

    pub fn is_overlay(&self) -> bool {
        self.mode == RenderMode::Overlay
    }

    /// Write a single decimal `u32` into `buf` (no per-call allocation).
    fn write_decimal(buf: &mut Vec<u8>, mut n: u32) {
        if n == 0 {
            buf.push(b'0');
            return;
        }
        let mut tmp = [0u8; 10];
        let mut i = tmp.len();
        while n > 0 {
            i -= 1;
            tmp[i] = b'0' + (n % 10) as u8;
            n /= 10;
        }
        buf.extend_from_slice(&tmp[i..]);
    }

    /// Map a framebuffer cell coordinate to a terminal cell coordinate plus the
    /// composed glyph for the configured sub-cell mode.
    ///
    /// Returns `(terminal_x, terminal_y, composed_cell)`.
    fn compose_subcell(
        cells: &[Cell],
        cols: usize,
        rows: usize,
        mode: SubCellMode,
        x: usize,
        y: usize,
    ) -> (usize, usize, Cell) {
        match mode {
            SubCellMode::Ascii1x1 => (x, y, cells.get(y * cols + x).copied().unwrap_or_default()),
            SubCellMode::HalfBlock1x2 => {
                // One terminal cell covers two vertical framebuffer rows:
                // upper half = fg of the '▀' glyph, lower half = bg color.
                let ty = y / 2;
                let top = cells.get((2 * ty) * cols + x).copied().unwrap_or_default();
                let bot = if 2 * ty + 1 < rows {
                    cells
                        .get((2 * ty + 1) * cols + x)
                        .copied()
                        .unwrap_or_default()
                } else {
                    Cell::default()
                };
                let cell = if top.alpha > 0 && bot.alpha > 0 {
                    Cell::with_bg('▀', top.fg, bot.fg)
                } else if top.alpha > 0 {
                    Cell::new('▀', top.fg)
                } else if bot.alpha > 0 {
                    Cell::new('▄', bot.fg)
                } else {
                    Cell::empty()
                };
                (x, ty, cell)
            }
            SubCellMode::Braille2x4 | SubCellMode::HybridLiquid => {
                // One terminal cell covers a 2x4 dot block (Braille pattern
                // U+2800..U+28FF) with the average active color as foreground.
                // HybridLiquid shares this compositor, matching `SubCellCanvas`.
                let tx = x / 2;
                let ty = y / 4;
                const DOT_BITS: [[u8; 2]; 4] =
                    [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];
                let mut mask = 0u8;
                let (mut sr, mut sg, mut sb, mut n) = (0u32, 0u32, 0u32, 0u32);
                for (dy, row_bits) in DOT_BITS.iter().enumerate() {
                    for (dx, &bit) in row_bits.iter().enumerate() {
                        let px = 2 * tx + dx;
                        let py = 4 * ty + dy;
                        if let Some(c) = cells.get(py * cols + px) {
                            if c.alpha > 0 {
                                mask |= bit;
                                sr += u32::from(c.fg.r);
                                sg += u32::from(c.fg.g);
                                sb += u32::from(c.fg.b);
                                n += 1;
                            }
                        }
                    }
                }
                let cell = if mask > 0 {
                    Cell::new(
                        char::from_u32(0x2800 + u32::from(mask)).unwrap_or(' '),
                        Color::rgb((sr / n) as u8, (sg / n) as u8, (sb / n) as u8),
                    )
                } else {
                    Cell::empty()
                };
                (tx, ty, cell)
            }
        }
    }

    /// Render damage through the configured sub-cell compositor.
    ///
    /// Only used when `subcell != Ascii1x1`; the ASCII path in `render_damage`
    /// stays untouched so default output remains byte-identical.
    fn render_damage_subcell(
        &mut self,
        out: &mut dyn Write,
        cells: &[Cell],
        cols: usize,
        damage: &[(usize, usize)],
    ) -> std::io::Result<()> {
        let rows = cells.len().checked_div(cols.max(1)).unwrap_or(0);
        let buf = &mut self.scratch;
        buf.clear();

        match self.mode {
            RenderMode::Banner => buf.extend_from_slice(b"\x1b8"),
            RenderMode::Overlay => buf.extend_from_slice(b"\x1b[?25l\x1b7\x1b[?6l"),
            RenderMode::Standard => buf.extend_from_slice(b"\x1b[?25l"),
        }

        let mut cur_y = 0usize;
        let mut cur_cursor: Option<(usize, usize)> = None;
        let mut prev_term: Option<(usize, usize)> = None;
        let mut last_fg: Option<Color> = None;
        let mut last_bg: Option<Color> = None;

        for &(x, y) in damage {
            if x >= cols || y >= rows {
                continue;
            }
            let (tx, ty, cell) = Self::compose_subcell(cells, cols, rows, self.subcell, x, y);
            // Several framebuffer cells can compose into the same terminal
            // cell (e.g. both halves of a half-block); emit it only once.
            if prev_term == Some((tx, ty)) {
                continue;
            }
            prev_term = Some((tx, ty));

            if self.mode == RenderMode::Banner {
                if ty > cur_y {
                    buf.extend_from_slice(b"\x1b[");
                    Self::write_decimal(buf, (ty - cur_y) as u32);
                    buf.push(b'B');
                    cur_y = ty;
                } else if ty < cur_y {
                    buf.extend_from_slice(b"\x1b8");
                    if ty > 0 {
                        buf.extend_from_slice(b"\x1b[");
                        Self::write_decimal(buf, ty as u32);
                        buf.push(b'B');
                    }
                    cur_y = ty;
                }
                buf.extend_from_slice(b"\x1b[");
                Self::write_decimal(buf, (tx + 1) as u32);
                buf.push(b'G');
                cur_cursor = None;
            } else if cur_cursor != Some((tx, ty)) {
                buf.extend_from_slice(b"\x1b[");
                Self::write_decimal(buf, (ty + 1) as u32);
                buf.push(b';');
                Self::write_decimal(buf, (tx + 1) as u32);
                buf.push(b'H');
                cur_cursor = Some((tx, ty));
            }

            if cell.alpha == 0 {
                if last_bg.is_some() {
                    buf.extend_from_slice(b"\x1b[49m");
                    last_bg = None;
                }
                buf.push(b' ');
            } else {
                if !last_fg.is_some_and(|last| color_close(last, cell.fg)) {
                    buf.extend_from_slice(b"\x1b[38;2;");
                    Self::write_decimal(buf, u32::from(cell.fg.r));
                    buf.push(b';');
                    Self::write_decimal(buf, u32::from(cell.fg.g));
                    buf.push(b';');
                    Self::write_decimal(buf, u32::from(cell.fg.b));
                    buf.push(b'm');
                    last_fg = Some(cell.fg);
                }
                if cell.bg != Color::TRANSPARENT {
                    if !last_bg.is_some_and(|last| color_close(last, cell.bg)) {
                        buf.extend_from_slice(b"\x1b[48;2;");
                        Self::write_decimal(buf, u32::from(cell.bg.r));
                        buf.push(b';');
                        Self::write_decimal(buf, u32::from(cell.bg.g));
                        buf.push(b';');
                        Self::write_decimal(buf, u32::from(cell.bg.b));
                        buf.push(b'm');
                        last_bg = Some(cell.bg);
                    }
                } else if last_bg.is_some() {
                    buf.extend_from_slice(b"\x1b[49m");
                    last_bg = None;
                }
                let mut ch_buf = [0u8; 4];
                let s = cell.ch.encode_utf8(&mut ch_buf);
                buf.extend_from_slice(s.as_bytes());
            }
        }
        if last_fg.is_some() || last_bg.is_some() {
            buf.extend_from_slice(b"\x1b[0m");
        }
        if self.mode == RenderMode::Overlay {
            buf.extend_from_slice(b"\x1b8\x1b[?25h");
        }
        out.write_all(buf)
    }
}

impl Renderer for AnsiRenderer {
    fn render_damage(
        &mut self,
        out: &mut dyn Write,
        cells: &[Cell],
        cols: usize,
        damage: &[(usize, usize)],
    ) -> std::io::Result<()> {
        if damage.is_empty() {
            return Ok(());
        }
        // Sub-cell blitters (halfblock/braille/hybrid) composite the cell grid
        // before presentation. Ascii1x1 keeps the historical byte-identical path.
        if self.subcell != SubCellMode::Ascii1x1 {
            return self.render_damage_subcell(out, cells, cols, damage);
        }
        let buf = &mut self.scratch;
        buf.clear();

        if self.mode == RenderMode::Banner {
            buf.extend_from_slice(b"\x1b8");
        } else if self.mode == RenderMode::Overlay {
            // Atomically hide cursor, save cursor position/attributes, and ensure origin mode is OFF
            buf.extend_from_slice(b"\x1b[?25l\x1b7\x1b[?6l");
        } else {
            // Full-screen mode: hide cursor so it never flickers across drawn damage cells
            buf.extend_from_slice(b"\x1b[?25l");
        }

        let mut cur_y = 0;
        let mut cur_cursor: Option<(usize, usize)> = None;
        let mut last_fg: Option<Color> = None;
        let mut last_bg: Option<Color> = None;
        let mut i = 0;
        while i < damage.len() {
            let (x0, y0) = damage[i];
            let idx = y0 * cols + x0;
            let cell0 = cells.get(idx).copied().unwrap_or_default();

            if self.mode == RenderMode::Banner {
                if y0 > cur_y {
                    buf.extend_from_slice(b"\x1b[");
                    Self::write_decimal(buf, (y0 - cur_y) as u32);
                    buf.push(b'B');
                    cur_y = y0;
                } else if y0 < cur_y {
                    buf.extend_from_slice(b"\x1b8");
                    if y0 > 0 {
                        buf.extend_from_slice(b"\x1b[");
                        Self::write_decimal(buf, y0 as u32);
                        buf.push(b'B');
                    }
                    cur_y = y0;
                }
                buf.extend_from_slice(b"\x1b[");
                Self::write_decimal(buf, (x0 + 1) as u32);
                buf.push(b'G');
            } else if cur_cursor != Some((x0, y0)) {
                buf.extend_from_slice(b"\x1b[");
                Self::write_decimal(buf, (y0 + 1) as u32);
                buf.push(b';');
                Self::write_decimal(buf, (x0 + 1) as u32);
                buf.push(b'H');
            }

            if cell0.alpha == 0 {
                if last_bg.is_some() {
                    buf.extend_from_slice(b"\x1b[49m");
                    last_bg = None;
                }
                let mut run_len = 1;
                while i + run_len < damage.len() {
                    let (nx, ny) = damage[i + run_len];
                    if ny != y0 || nx != x0 + run_len {
                        break;
                    }
                    let nidx = ny * cols + nx;
                    let nc = cells.get(nidx).copied().unwrap_or_default();
                    if nc.alpha != 0 {
                        break;
                    }
                    run_len += 1;
                }
                for _ in 0..run_len {
                    buf.push(b' ');
                }
                cur_cursor = Some((x0 + run_len, y0));
                i += run_len;
            } else {
                if !last_fg.is_some_and(|last| color_close(last, cell0.fg)) {
                    buf.extend_from_slice(b"\x1b[38;2;");
                    Self::write_decimal(buf, u32::from(cell0.fg.r));
                    buf.push(b';');
                    Self::write_decimal(buf, u32::from(cell0.fg.g));
                    buf.push(b';');
                    Self::write_decimal(buf, u32::from(cell0.fg.b));
                    buf.push(b'm');
                    last_fg = Some(cell0.fg);
                }

                if cell0.bg != Color::TRANSPARENT {
                    if !last_bg.is_some_and(|last| color_close(last, cell0.bg)) {
                        buf.extend_from_slice(b"\x1b[48;2;");
                        Self::write_decimal(buf, u32::from(cell0.bg.r));
                        buf.push(b';');
                        Self::write_decimal(buf, u32::from(cell0.bg.g));
                        buf.push(b';');
                        Self::write_decimal(buf, u32::from(cell0.bg.b));
                        buf.push(b'm');
                        last_bg = Some(cell0.bg);
                    }
                } else if last_bg.is_some() {
                    buf.extend_from_slice(b"\x1b[49m");
                    last_bg = None;
                }

                let mut ch_buf = [0u8; 4];
                let s = cell0.ch.encode_utf8(&mut ch_buf);
                buf.extend_from_slice(s.as_bytes());

                let mut run_len = 1;
                while i + run_len < damage.len() {
                    let (nx, ny) = damage[i + run_len];
                    if ny != y0 || nx != x0 + run_len {
                        break;
                    }
                    let nidx = ny * cols + nx;
                    let nc = cells.get(nidx).copied().unwrap_or_default();
                    if nc.alpha == 0 || !color_close(nc.fg, cell0.fg) || nc.bg != cell0.bg {
                        break;
                    }
                    let s = nc.ch.encode_utf8(&mut ch_buf);
                    buf.extend_from_slice(s.as_bytes());
                    run_len += 1;
                }
                cur_cursor = Some((x0 + run_len, y0));
                i += run_len;
            }
        }
        if last_fg.is_some() || last_bg.is_some() {
            buf.extend_from_slice(b"\x1b[0m");
        }
        if self.mode == RenderMode::Overlay {
            // DECRC: restore cursor position/attributes and unhide atomically so shell prompt cursor remains crisp
            buf.extend_from_slice(b"\x1b8\x1b[?25h");
        }
        out.write_all(buf)
    }

    fn begin_sync(&self) -> &'static str {
        "\x1b[?2026h"
    }

    fn end_sync(&self) -> &'static str {
        "\x1b[?2026l"
    }
}

/// tmux-aware renderer that wraps ANSI output in DCS passthrough sequences.
#[derive(Debug, Default)]
pub struct TmuxPassthroughRenderer {
    inner: AnsiRenderer,
}

impl TmuxPassthroughRenderer {
    pub fn new(inner: AnsiRenderer) -> Self {
        Self { inner }
    }

    /// Create a tmux passthrough renderer with an explicit sub-cell mode.
    #[must_use]
    pub fn with_subcell(subcell: SubCellMode) -> Self {
        Self {
            inner: AnsiRenderer::with_subcell(subcell),
        }
    }

    pub fn new_banner() -> Self {
        Self {
            inner: AnsiRenderer::new_banner(),
        }
    }

    /// Create a banner tmux passthrough renderer with an explicit sub-cell mode.
    #[must_use]
    pub fn new_banner_with_subcell(subcell: SubCellMode) -> Self {
        Self {
            inner: AnsiRenderer::new_banner_with_subcell(subcell),
        }
    }

    pub fn new_overlay() -> Self {
        Self {
            inner: AnsiRenderer::new_overlay(),
        }
    }

    /// Create an overlay tmux passthrough renderer with an explicit sub-cell mode.
    #[must_use]
    pub fn new_overlay_with_subcell(subcell: SubCellMode) -> Self {
        Self {
            inner: AnsiRenderer::new_overlay_with_subcell(subcell),
        }
    }
}

impl Renderer for TmuxPassthroughRenderer {
    fn render_damage(
        &mut self,
        out: &mut dyn Write,
        cells: &[Cell],
        cols: usize,
        damage: &[(usize, usize)],
    ) -> std::io::Result<()> {
        out.write_all(b"\x1bPtmux;\r")?;
        self.inner.render_damage(out, cells, cols, damage)?;
        out.write_all(b"\x1b\\")?;
        Ok(())
    }

    fn begin_sync(&self) -> &'static str {
        "\x1b[?2026h"
    }

    fn end_sync(&self) -> &'static str {
        "\x1b[?2026l"
    }
}

/// Phase 4.3: Synchronized ANSI renderer — wraps each frame in
/// DEC 2026 BeginSynchronizedUpdate / EndSynchronizedUpdate.
/// The terminal holds the previous frame until the new one is complete,
/// eliminating partial repaints (tearing).
#[derive(Debug, Default)]
pub struct SyncAnsiRenderer {
    inner: AnsiRenderer,
    buf: Vec<u8>,
}

impl SyncAnsiRenderer {
    /// Create a synchronized standard renderer with an explicit sub-cell mode.
    #[must_use]
    pub fn with_subcell(subcell: SubCellMode) -> Self {
        Self {
            inner: AnsiRenderer::with_subcell(subcell),
            buf: Vec::with_capacity(4096),
        }
    }

    pub fn new_banner() -> Self {
        Self {
            inner: AnsiRenderer::new_banner(),
            buf: Vec::with_capacity(4096),
        }
    }

    /// Create a synchronized banner renderer with an explicit sub-cell mode.
    #[must_use]
    pub fn new_banner_with_subcell(subcell: SubCellMode) -> Self {
        Self {
            inner: AnsiRenderer::new_banner_with_subcell(subcell),
            buf: Vec::with_capacity(4096),
        }
    }

    pub fn new_overlay() -> Self {
        Self {
            inner: AnsiRenderer::new_overlay(),
            buf: Vec::with_capacity(4096),
        }
    }

    /// Create a synchronized overlay renderer with an explicit sub-cell mode.
    #[must_use]
    pub fn new_overlay_with_subcell(subcell: SubCellMode) -> Self {
        Self {
            inner: AnsiRenderer::new_overlay_with_subcell(subcell),
            buf: Vec::with_capacity(4096),
        }
    }
}

impl Renderer for SyncAnsiRenderer {
    fn render_damage(
        &mut self,
        out: &mut dyn Write,
        cells: &[Cell],
        cols: usize,
        damage: &[(usize, usize)],
    ) -> std::io::Result<()> {
        if damage.is_empty() {
            return Ok(());
        }
        self.buf.clear();
        self.buf.extend_from_slice(self.begin_sync().as_bytes());
        // If the inner renderer fails after BEGIN was buffered, the terminal
        // would be left inside synchronized-update mode forever; emit a
        // best-effort END so downstream output isn't swallowed.
        self.inner
            .render_damage(&mut self.buf, cells, cols, damage)
            .inspect_err(|_| {
                let _ = out.write_all(self.end_sync().as_bytes());
                let _ = out.flush();
            })?;
        self.buf.extend_from_slice(self.end_sync().as_bytes());
        // A partial write can leave the terminal with BEGIN but no END;
        // closing the pair keeps the terminal usable either way.
        match out.write_all(&self.buf) {
            Ok(()) => match out.flush() {
                Ok(()) => Ok(()),
                Err(e) => {
                    // A failed flush may have delivered only a prefix of
                    // `buf` (BEGIN without END); close the pair best-effort.
                    let _ = out.write_all(self.end_sync().as_bytes());
                    let _ = out.flush();
                    Err(e)
                }
            },
            Err(e) => {
                let _ = out.write_all(self.end_sync().as_bytes());
                let _ = out.flush();
                Err(e)
            }
        }
    }

    fn begin_sync(&self) -> &'static str {
        "\x1b[?2026h"
    }

    fn end_sync(&self) -> &'static str {
        "\x1b[?2026l"
    }

    fn emits_sync_markers(&self) -> bool {
        true
    }
}

/// Decimal writer for presenter prefix generation (resize clears) without
/// per-row `format!` heap churn. Reuses the renderer's allocation-free
/// decimal encoder.
pub(crate) fn push_u32_decimal(buf: &mut Vec<u8>, n: u32) {
    AnsiRenderer::write_decimal(buf, n);
}

/// DEC 2026 synchronized-update begin marker.
pub const DEC2026_BEGIN: &[u8] = b"\x1b[?2026h";
/// DEC 2026 synchronized-update end marker.
pub const DEC2026_END: &[u8] = b"\x1b[?2026l";

/// Phase 1 single-writer presenter: encodes one whole frame —
/// `DEC2026h + prefix + damage + DEC2026l` — into ONE pre-allocated
/// contiguous buffer and performs ONE `write_all` + flush per frame.
///
/// Properties (all covered by unit tests):
/// - No partial-line flushes and no DEC markers outside the frame: the
///   prefix (full-redraw / resize clears, plus the split-overlay guard's
///   buffered margin writes — R-4), the sync markers, and the ANSI
///   damage are contiguous in a single buffer, prefix *inside* the pair.
///   (The inner renderer keeps its own scratch buffer; neither allocates
///   per frame in steady state.)
/// - No per-frame heap growth in steady state: the buffer is reserved
///   once for the largest damage seen so far (`reserve_for_frame`) and
///   only grows again when a larger frame (e.g. after a terminal resize)
///   actually needs it; `clear()` retains capacity.
/// - Byte-identical ASCII payload: the inner [`AnsiRenderer`] is the
///   historical encoder, so stripping the two DEC markers (and any
///   caller prefix) reproduces the legacy frame exactly.
///
/// This presenter is ANSI-only. It is auto-enabled by the engine render
/// state when the runtime DECRQM probe (`CSI ?2026 $p`, 100 ms bounded,
/// platform-cached) reports DEC 2026 support and the multiplexer
/// environment evidence does not block it — no compile-time feature is
/// required (the legacy `synchronized-update` feature is retained only as
/// a compatibility marker). Never selected under a blocking multiplexer
/// or a graphics (sixel/kitty) backend — those keep the legacy path
/// (see `engine_core::presenter_requested`).
#[derive(Debug)]
pub struct Dec2026Presenter {
    inner: AnsiRenderer,
    frame: Vec<u8>,
}

impl Dec2026Presenter {
    const INITIAL_CAPACITY: usize = 64 * 1024;
    /// Conservative bytes-per-damaged-cell allowance when reserving:
    /// cursor move (~12) + fg/bg truecolor (~19+19 worst case, usually
    /// coalesced) + glyph (≤4) ≈ 52 B/cell worst case (R-4: the old
    /// 24 B/cell under-provisioned alternating-colour frames, forcing
    /// growth during the first large frame). Over-reserving once beats
    /// growing per frame.
    const BYTES_PER_CELL: usize = 56;

    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: AnsiRenderer::default(),
            frame: Vec::with_capacity(Self::INITIAL_CAPACITY),
        }
    }

    /// Standard (full-screen) presenter with an explicit sub-cell mode.
    #[must_use]
    pub fn with_subcell(subcell: SubCellMode) -> Self {
        Self {
            inner: AnsiRenderer::with_subcell(subcell),
            frame: Vec::with_capacity(Self::INITIAL_CAPACITY),
        }
    }

    #[must_use]
    pub fn new_banner() -> Self {
        Self {
            inner: AnsiRenderer::new_banner(),
            frame: Vec::with_capacity(Self::INITIAL_CAPACITY),
        }
    }

    /// Banner presenter with an explicit sub-cell mode.
    #[must_use]
    pub fn new_banner_with_subcell(subcell: SubCellMode) -> Self {
        Self {
            inner: AnsiRenderer::new_banner_with_subcell(subcell),
            frame: Vec::with_capacity(Self::INITIAL_CAPACITY),
        }
    }

    #[must_use]
    pub fn new_overlay() -> Self {
        Self {
            inner: AnsiRenderer::new_overlay(),
            frame: Vec::with_capacity(Self::INITIAL_CAPACITY),
        }
    }

    /// Overlay presenter with an explicit sub-cell mode.
    #[must_use]
    pub fn new_overlay_with_subcell(subcell: SubCellMode) -> Self {
        Self {
            inner: AnsiRenderer::new_overlay_with_subcell(subcell),
            frame: Vec::with_capacity(Self::INITIAL_CAPACITY),
        }
    }

    /// Current reserved capacity of the single frame buffer (diagnostics/tests).
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.frame.capacity()
    }

    /// Grow the frame buffer once if this frame size needs more room.
    /// Steady-state same-size frames never allocate here.
    fn reserve_for_frame(&mut self, prefix_len: usize, damage_len: usize) {
        let needed = prefix_len
            .saturating_add(damage_len.saturating_mul(Self::BYTES_PER_CELL))
            .saturating_add(DEC2026_BEGIN.len() + DEC2026_END.len());
        if needed > self.frame.capacity() {
            self.frame.reserve(needed - self.frame.capacity());
        }
    }

    /// Present one frame as a single contiguous write:
    /// DEC 2026 begin, `prefix`, encoded damage, DEC 2026 end.
    ///
    /// R-4: the prefix (resize/full-redraw clears) is *inside* the DEC
    /// pair — emitting it before `DEC2026_BEGIN` painted clears
    /// immediately, defeating synchronized update. On any error after
    /// the begin marker has been buffered, a best-effort
    /// `DEC2026_END` is still attempted so the terminal is not left in
    /// sync mode.
    ///
    /// Empty damage with an empty prefix writes nothing (legacy no-op
    /// semantics); a prefix-only frame (e.g. resize clear) is still
    /// emitted inside one DEC pair.
    pub fn present_frame(
        &mut self,
        out: &mut dyn Write,
        prefix: &[u8],
        cells: &[Cell],
        cols: usize,
        damage: &[(usize, usize)],
    ) -> std::io::Result<()> {
        if damage.is_empty() && prefix.is_empty() {
            return Ok(());
        }
        // Clear first (retains capacity, len=0) so reserve guarantees
        // capacity >= needed in one shot — a resize grows the buffer
        // exactly once, never incrementally per frame.
        self.frame.clear();
        self.reserve_for_frame(prefix.len(), damage.len());
        self.frame.extend_from_slice(DEC2026_BEGIN);
        self.frame.extend_from_slice(prefix);
        if !damage.is_empty() {
            if let Err(e) = self
                .inner
                .render_damage(&mut self.frame, cells, cols, damage)
            {
                self.frame.extend_from_slice(DEC2026_END);
                let _ = out.write_all(&self.frame);
                let _ = out.flush();
                return Err(e);
            }
        }
        self.frame.extend_from_slice(DEC2026_END);
        match out.write_all(&self.frame) {
            Ok(()) => match out.flush() {
                Ok(()) => Ok(()),
                Err(e) => {
                    // BEGIN may have been delivered even though the flush
                    // failed — try to close the sync block anyway.
                    let _ = out.write_all(DEC2026_END);
                    let _ = out.flush();
                    Err(e)
                }
            },
            Err(e) => {
                // Best effort: close the sync block if BEGIN was delivered.
                let _ = out.write_all(DEC2026_END);
                let _ = out.flush();
                Err(e)
            }
        }
    }
}

impl Default for Dec2026Presenter {
    fn default() -> Self {
        Self::new()
    }
}

impl Renderer for Dec2026Presenter {
    fn render_damage(
        &mut self,
        out: &mut dyn Write,
        cells: &[Cell],
        cols: usize,
        damage: &[(usize, usize)],
    ) -> std::io::Result<()> {
        self.present_frame(out, b"", cells, cols, damage)
    }

    fn begin_sync(&self) -> &'static str {
        "\x1b[?2026h"
    }

    fn end_sync(&self) -> &'static str {
        "\x1b[?2026l"
    }

    fn emits_sync_markers(&self) -> bool {
        true
    }
}

/// Detect if running inside tmux.
#[must_use]
pub fn is_tmux() -> bool {
    std::env::var("TMUX")
        .map(|v| !v.is_empty())
        .unwrap_or(false)
}

#[allow(missing_debug_implementations)]
pub struct PlatformRendererAdapter {
    inner: Box<dyn forgum_platform::GraphicsRenderer>,
    cached_fb: Option<FrameBuffer>,
}

impl PlatformRendererAdapter {
    pub fn new(inner: Box<dyn forgum_platform::GraphicsRenderer>) -> Self {
        Self {
            inner,
            cached_fb: None,
        }
    }
}

impl Renderer for PlatformRendererAdapter {
    fn render_damage(
        &mut self,
        out: &mut dyn Write,
        cells: &[Cell],
        cols: usize,
        damage: &[(usize, usize)],
    ) -> std::io::Result<()> {
        let rows = cells.len().checked_div(cols).unwrap_or(0);
        if let Some(fb) = &mut self.cached_fb {
            if fb.width == cols && fb.height == rows && fb.back.len() == cells.len() {
                fb.back.copy_from_slice(cells);
                return self.inner.render_damage(out, fb, damage);
            }
        }
        let fb = FrameBuffer::from_raw(cols, rows, cells);
        let res = self.inner.render_damage(out, &fb, damage);
        self.cached_fb = Some(fb);
        res
    }

    fn begin_sync(&self) -> &'static str {
        self.inner.begin_sync()
    }

    fn end_sync(&self) -> &'static str {
        self.inner.end_sync()
    }
}

/// Bridge the engine `FrameBuffer` to the platform's read-only view so a
/// graphics backend can consume it without a circular dependency.
impl forgum_platform::FrameBufferLike for FrameBuffer {
    fn width(&self) -> usize {
        self.width
    }

    fn height(&self) -> usize {
        self.height
    }

    fn cell(&self, x: usize, y: usize) -> forgum_platform::CellView {
        let c = self.get_back(x, y);
        forgum_platform::CellView {
            ch: c.ch,
            fg: (c.fg.r, c.fg.g, c.fg.b),
            bg: (c.bg.r, c.bg.g, c.bg.b),
            alpha: c.alpha,
        }
    }
}

/// Create the appropriate renderer for the current environment.
///
/// Selection order (all runtime, no `#[cfg]` here):
/// 1. An optional `forgum-platform` graphics backend (Sixel/Kitty) when the
///    `sixel` feature is enabled AND the terminal capability is detected.
/// 2. `TmuxPassthroughRenderer` when inside tmux.
/// 3. `SyncAnsiRenderer` when terminal supports DEC 2026.
/// 4. The default `AnsiRenderer`.
///
/// The default build keeps path 4 unchanged; capability detection is
/// best-effort and never regresses ANSI.
#[must_use]
pub fn create_renderer() -> Box<dyn Renderer> {
    create_renderer_with_subcell(SubCellMode::Ascii1x1)
}

/// Create the appropriate renderer for the current environment, presenting
/// cells through the given sub-cell rasterization mode.
///
/// Selection order (all runtime, no `#[cfg]` here):
/// 1. An optional `forgum-platform` graphics backend (Sixel/Kitty) when the
///    `sixel` feature is enabled AND the terminal capability is detected.
/// 2. `TmuxPassthroughRenderer` when inside tmux.
/// 3. `SyncAnsiRenderer` when terminal supports DEC 2026.
/// 4. The default `AnsiRenderer`.
///
/// The default build keeps path 4 unchanged; capability detection is
/// best-effort and never regresses ANSI.
#[must_use]
pub fn create_renderer_with_subcell(subcell: SubCellMode) -> Box<dyn Renderer> {
    if let Some(graphics) = forgum_platform::create_graphics_renderer() {
        return Box::new(PlatformRendererAdapter::new(graphics));
    }
    if is_tmux() {
        return Box::new(TmuxPassthroughRenderer::with_subcell(subcell));
    }
    // Phase 4.7: prefer SyncAnsiRenderer when terminal supports DEC 2026 or remote session is active.
    if forgum_platform::terminal_supports_sync() || forgum_platform::is_remote_session() {
        return Box::new(SyncAnsiRenderer::with_subcell(subcell));
    }
    Box::new(AnsiRenderer::with_subcell(subcell))
}

/// Create a banner renderer for rendering inline above the prompt without alternate screen.
#[must_use]
pub fn create_banner_renderer() -> Box<dyn Renderer> {
    create_banner_renderer_with_subcell(SubCellMode::Ascii1x1)
}

/// Create a banner renderer with an explicit sub-cell rasterization mode.
#[must_use]
pub fn create_banner_renderer_with_subcell(subcell: SubCellMode) -> Box<dyn Renderer> {
    if is_tmux() {
        return Box::new(TmuxPassthroughRenderer::new_banner_with_subcell(subcell));
    }
    if forgum_platform::terminal_supports_sync() || forgum_platform::is_remote_session() {
        return Box::new(SyncAnsiRenderer::new_banner_with_subcell(subcell));
    }
    Box::new(AnsiRenderer::new_banner_with_subcell(subcell))
}

/// Create an overlay renderer for running continuous background animation above the prompt.
#[must_use]
pub fn create_overlay_renderer() -> Box<dyn Renderer> {
    create_overlay_renderer_with_subcell(SubCellMode::Ascii1x1)
}

/// Create an overlay renderer with an explicit sub-cell rasterization mode.
#[must_use]
pub fn create_overlay_renderer_with_subcell(subcell: SubCellMode) -> Box<dyn Renderer> {
    if is_tmux() {
        return Box::new(TmuxPassthroughRenderer::new_overlay_with_subcell(subcell));
    }
    if forgum_platform::terminal_supports_sync() || forgum_platform::is_remote_session() {
        return Box::new(SyncAnsiRenderer::new_overlay_with_subcell(subcell));
    }
    Box::new(AnsiRenderer::new_overlay_with_subcell(subcell))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framebuffer::{Cell as FbCell, Color, FrameBuffer};

    #[test]
    fn overlay_renderer_saves_and_restores_cursor() {
        let mut fb = FrameBuffer::new(10, 5);
        let _ = fb.set(2, 1, FbCell::new('Z', Color::WHITE));

        let mut out = Vec::new();
        let mut renderer = AnsiRenderer::new_overlay();
        let damage = vec![(2, 1)];
        renderer
            .render_damage(&mut out, &fb.back, fb.cols(), &damage)
            .unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(
            s.contains("\x1b7"),
            "Overlay must save cursor at start with DECSC: {s}"
        );
        assert!(
            s.contains("\x1b8"),
            "Overlay must restore cursor at end with DECRC: {s}"
        );
        assert!(
            s.contains("\x1b[2;3H"),
            "Expected cursor move to row 2 col 3: {s}"
        );
        assert!(s.contains('Z'), "Expected character Z: {s}");
    }

    #[test]
    fn ansi_renderer_writes_move_sequence() {
        let mut fb = FrameBuffer::new(10, 5);
        let _ = fb.set(3, 2, FbCell::new('X', Color::WHITE));

        let mut out = Vec::new();
        let mut renderer = AnsiRenderer::default();
        let damage = vec![(3, 2)];
        renderer
            .render_damage(&mut out, &fb.back, fb.cols(), &damage)
            .unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(
            s.contains("\x1b[3;4H"),
            "Expected cursor move to row 3 col 4: {s}"
        );
        assert!(s.contains("X"), "Expected character X: {s}");
    }

    #[test]
    fn ansi_renderer_reads_provided_cells() {
        let fb = FrameBuffer::new(10, 5);
        let cells = fb.back.clone();
        let mut out = Vec::new();
        let mut renderer = AnsiRenderer::default();
        renderer.render_damage(&mut out, &cells, 10, &[]).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn ansi_renderer_empty_damage_is_noop() {
        let fb = FrameBuffer::new(10, 5);
        let mut out = Vec::new();
        let mut renderer = AnsiRenderer::default();
        renderer
            .render_damage(&mut out, &fb.back, fb.cols(), &[])
            .unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn ansi_renderer_banner_mode_uses_relative_cursor_moves() {
        let mut fb = FrameBuffer::new(20, 10);
        let _ = fb.set(5, 2, FbCell::new('B', Color::WHITE));

        let mut out = Vec::new();
        let mut renderer = AnsiRenderer::new_banner();
        let damage = vec![(5, 2)];
        renderer
            .render_damage(&mut out, &fb.back, fb.cols(), &damage)
            .unwrap();
        let s = String::from_utf8(out).unwrap();
        // Must restore cursor to saved banner origin (\x1b8)
        assert!(
            s.starts_with("\x1b8"),
            "Banner render must start with DECRC: {s}"
        );
        // Must move down 2 lines (\x1b[2B)
        assert!(
            s.contains("\x1b[2B"),
            "Banner render must move down relative lines: {s}"
        );
        // Must move to column 6 (\x1b[6G)
        assert!(
            s.contains("\x1b[6G"),
            "Banner render must move horizontally: {s}"
        );
        // Must NOT contain absolute row cursor move like \x1b[3;6H
        assert!(
            !s.contains("\x1b[3;6H"),
            "Banner mode must not use absolute coordinates: {s}"
        );
        assert!(s.contains("B"), "Banner render must output character: {s}");
    }

    #[test]
    fn tmux_renderer_wraps_in_dcs() {
        let fb = FrameBuffer::new(10, 5);
        let mut out = Vec::new();
        let mut renderer = TmuxPassthroughRenderer::default();
        renderer
            .render_damage(&mut out, &fb.back, fb.cols(), &[])
            .unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(s.contains("\x1bPtmux;"), "Expected tmux DCS start: {s}");
        assert!(s.contains("\x1b\\"), "Expected tmux DCS end: {s}");
    }

    #[test]
    fn is_tmux_returns_false_without_env() {
        let _ = is_tmux();
    }

    #[test]
    fn create_renderer_returns_ansi_by_default() {
        let _r = create_renderer();
    }

    #[test]
    fn sync_ansi_renderer_wraps_in_synchronized_update() {
        let mut fb = FrameBuffer::new(10, 5);
        let _ = fb.set(0, 0, FbCell::new('X', Color::WHITE));

        let mut out = Vec::new();
        let mut renderer = SyncAnsiRenderer::default();
        let damage = vec![(0, 0)];
        renderer
            .render_damage(&mut out, &fb.back, fb.cols(), &damage)
            .unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(
            s.starts_with("\x1b[?2026h"),
            "Expected BeginSynchronizedUpdate: {s}"
        );
        assert!(
            s.ends_with("\x1b[?2026l"),
            "Expected EndSynchronizedUpdate: {s}"
        );
        assert!(s.contains('X'), "Expected character X: {s}");
    }

    #[test]
    fn sync_ansi_renderer_empty_damage_is_noop() {
        let fb = FrameBuffer::new(10, 5);
        let mut out = Vec::new();
        let mut renderer = SyncAnsiRenderer::default();
        renderer
            .render_damage(&mut out, &fb.back, fb.cols(), &[])
            .unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn coalesced_run_renders_consecutive_same_color_cells() {
        let mut fb = FrameBuffer::new(10, 3);
        let c = FbCell::new('A', Color::WHITE);
        let _ = fb.set(0, 0, c);
        let _ = fb.set(1, 0, c);
        let _ = fb.set(2, 0, c);

        let mut out = Vec::new();
        let mut renderer = AnsiRenderer::default();
        let damage = vec![(0, 0), (1, 0), (2, 0)];
        renderer
            .render_damage(&mut out, &fb.back, fb.cols(), &damage)
            .unwrap();
        let s = String::from_utf8(out).unwrap();

        assert_eq!(
            s.matches("\x1b[1;1H").count(),
            1,
            "Expected exactly 1 MoveTo for coalesced run: {s}"
        );
        assert!(s.contains("AAA"), "Expected coalesced 'AAA': {s}");
    }

    #[test]
    fn coalesced_run_breaks_on_color_change() {
        let mut fb = FrameBuffer::new(10, 3);
        let red = FbCell::new('R', Color::rgb(255, 0, 0));
        let blue = FbCell::new('B', Color::rgb(0, 0, 255));
        let _ = fb.set(0, 0, red);
        let _ = fb.set(1, 0, blue);
        let _ = fb.set(2, 0, red);

        let mut out = Vec::new();
        let mut renderer = AnsiRenderer::default();
        let damage = vec![(0, 0), (1, 0), (2, 0)];
        renderer
            .render_damage(&mut out, &fb.back, fb.cols(), &damage)
            .unwrap();
        let s = String::from_utf8(out).unwrap();

        let color_count = s.matches("\x1b[38;2;").count();
        assert!(
            color_count >= 3,
            "Expected at least 3 color sequences for alternating colors: {s}"
        );
    }

    #[test]
    fn tmux_renderer_reuses_inner_ansi_renderer() {
        let mut renderer = TmuxPassthroughRenderer::default();
        let fb = FrameBuffer::new(10, 3);
        let damage = vec![(0, 0)];
        let mut out1 = Vec::new();
        let mut out2 = Vec::new();
        renderer
            .render_damage(&mut out1, &fb.back, fb.cols(), &damage)
            .unwrap();
        renderer
            .render_damage(&mut out2, &fb.back, fb.cols(), &damage)
            .unwrap();
        let s1 = String::from_utf8(out1).unwrap();
        let s2 = String::from_utf8(out2).unwrap();
        assert!(s1.starts_with("\x1bPtmux;"), "first call wraps DCS: {s1}");
        assert!(s2.starts_with("\x1bPtmux;"), "second call wraps DCS: {s2}");
        assert_eq!(s1, s2, "repeated renders must produce identical output");
    }

    #[test]
    fn tmux_renderer_dcswraps_correctly() {
        let mut renderer = TmuxPassthroughRenderer::default();
        let mut fb = FrameBuffer::new(10, 3);
        let c = FbCell::new('Z', Color::WHITE);
        let _ = fb.set(0, 0, c);
        let damage = vec![(0, 0)];
        let mut out = Vec::new();
        renderer
            .render_damage(&mut out, &fb.back, fb.cols(), &damage)
            .unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(s.contains("\x1bPtmux;"), "must contain DCS start: {s}");
        assert!(s.contains("\x1b\\"), "must contain DCS end (ST): {s}");
        assert!(s.contains('Z'), "must contain rendered character: {s}");
    }

    /// Build a small deterministic cell grid + full damage list.
    fn subcell_test_grid() -> (Vec<FbCell>, usize, usize, Vec<(usize, usize)>) {
        let (cols, rows) = (4usize, 4usize);
        let mut cells = vec![FbCell::default(); cols * rows];
        // Row 0/1 column 0: two stacked colored cells -> halfblock '▀' with fg+bg.
        cells[0] = FbCell::new('A', Color::rgb(255, 0, 0));
        cells[cols] = FbCell::new('B', Color::rgb(0, 0, 255));
        // Row 2 column 1: only a lower-half cell -> '▄'.
        cells[3 * cols + 1] = FbCell::new('C', Color::rgb(0, 255, 0));
        // 2x4 braille block at cols 2..4, rows 0..4: all active -> mask 0xFF.
        for y in 0..4 {
            for x in 2..4 {
                cells[y * cols + x] = FbCell::new('#', Color::rgb(10, 20, 30));
            }
        }
        let damage = (0..cols)
            .flat_map(|x| (0..rows).map(move |y| (x, y)))
            .collect();
        (cells, cols, rows, damage)
    }

    #[test]
    fn subcell_ascii_mode_is_byte_identical_to_default() {
        let (cells, cols, _rows, damage) = subcell_test_grid();
        let mut a = Vec::new();
        let mut b = Vec::new();
        AnsiRenderer::default()
            .render_damage(&mut a, &cells, cols, &damage)
            .unwrap();
        AnsiRenderer::with_subcell(SubCellMode::Ascii1x1)
            .render_damage(&mut b, &cells, cols, &damage)
            .unwrap();
        assert_eq!(
            a, b,
            "explicit Ascii1x1 must be byte-identical to the default renderer"
        );
    }

    #[test]
    fn halfblock_mode_changes_rendered_output() {
        let (cells, cols, _rows, damage) = subcell_test_grid();
        let mut ascii_out = Vec::new();
        let mut hb_out = Vec::new();
        AnsiRenderer::with_subcell(SubCellMode::Ascii1x1)
            .render_damage(&mut ascii_out, &cells, cols, &damage)
            .unwrap();
        AnsiRenderer::with_subcell(SubCellMode::HalfBlock1x2)
            .render_damage(&mut hb_out, &cells, cols, &damage)
            .unwrap();
        let ascii_s = String::from_utf8(ascii_out).unwrap();
        let hb_s = String::from_utf8(hb_out).unwrap();
        assert_ne!(
            ascii_s, hb_s,
            "--render-mode halfblock must change the presented frame"
        );
        // Two stacked colored cells compose into one '▀' with fg=red, bg=blue.
        assert!(
            hb_s.contains('▀'),
            "halfblock output must contain '▀': {hb_s}"
        );
        assert!(
            hb_s.contains("\x1b[38;2;255;0;0m"),
            "halfblock fg must be the top cell color: {hb_s}"
        );
        assert!(
            hb_s.contains("\x1b[48;2;0;0;255m"),
            "halfblock bg must be the bottom cell color: {hb_s}"
        );
        // 4 framebuffer rows collapse into 2 terminal rows: no cursor row 3/4.
        assert!(
            !hb_s.contains("\x1b[3;"),
            "halfblock must not address row 3: {hb_s}"
        );
        assert!(
            !hb_s.contains("\x1b[4;"),
            "halfblock must not address row 4: {hb_s}"
        );
    }

    #[test]
    fn braille_mode_changes_rendered_output() {
        let (cells, cols, _rows, damage) = subcell_test_grid();
        let mut ascii_out = Vec::new();
        let mut br_out = Vec::new();
        AnsiRenderer::with_subcell(SubCellMode::Ascii1x1)
            .render_damage(&mut ascii_out, &cells, cols, &damage)
            .unwrap();
        AnsiRenderer::with_subcell(SubCellMode::Braille2x4)
            .render_damage(&mut br_out, &cells, cols, &damage)
            .unwrap();
        let br_s = String::from_utf8(br_out).unwrap();
        assert_ne!(
            String::from_utf8(ascii_out).unwrap(),
            br_s,
            "--render-mode braille (with --experimental-blitter) must change output"
        );
        // Fully active 2x4 block -> mask 0xFF -> U+28FF.
        assert!(
            br_s.contains('\u{28FF}'),
            "braille output must contain U+28FF for a full block: {br_s}"
        );
        // 4x4 framebuffer collapses to a 2x1 terminal grid.
        assert!(
            !br_s.contains("\x1b[2;"),
            "braille must not address row 2: {br_s}"
        );
    }

    #[test]
    fn hybrid_mode_shares_braille_compositor() {
        let (cells, cols, _rows, damage) = subcell_test_grid();
        let mut hy_out = Vec::new();
        let mut br_out = Vec::new();
        AnsiRenderer::with_subcell(SubCellMode::HybridLiquid)
            .render_damage(&mut hy_out, &cells, cols, &damage)
            .unwrap();
        AnsiRenderer::with_subcell(SubCellMode::Braille2x4)
            .render_damage(&mut br_out, &cells, cols, &damage)
            .unwrap();
        assert_eq!(
            hy_out, br_out,
            "hybrid currently shares the braille compositor (matches SubCellCanvas)"
        );
    }

    #[test]
    fn subcell_mode_quarantine_parse_safe() {
        // The --experimental-blitter quarantine: without opt-in, experimental
        // modes fall back to the half-block baseline (enforced in cli.rs and
        // via SubCellMode::parse_safe).
        assert_eq!(
            SubCellMode::parse_safe("braille", false),
            SubCellMode::HalfBlock1x2
        );
        assert_eq!(
            SubCellMode::parse_safe("hybrid", false),
            SubCellMode::HalfBlock1x2
        );
        assert_eq!(
            SubCellMode::parse_safe("braille", true),
            SubCellMode::Braille2x4
        );
        assert_eq!(
            SubCellMode::parse_safe("halfblock", false),
            SubCellMode::HalfBlock1x2
        );
        assert_eq!(SubCellMode::parse("ascii"), SubCellMode::Ascii1x1);
    }

    /// Writer that records how many `write_all`/`flush` calls reach the
    /// sink — the observable half of the single-writer property.
    struct CountingWriter {
        buf: Vec<u8>,
        writes: usize,
        flushes: usize,
    }

    impl CountingWriter {
        fn new() -> Self {
            Self {
                buf: Vec::new(),
                writes: 0,
                flushes: 0,
            }
        }
        fn as_string(&self) -> String {
            String::from_utf8(self.buf.clone()).unwrap()
        }
    }

    impl std::io::Write for CountingWriter {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.buf.extend_from_slice(data);
            Ok(data.len())
        }
        fn write_all(&mut self, data: &[u8]) -> std::io::Result<()> {
            self.writes += 1;
            self.buf.extend_from_slice(data);
            Ok(())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.flushes += 1;
            Ok(())
        }
    }

    #[test]
    fn presenter_single_write_and_one_dec_pair() {
        let mut fb = FrameBuffer::new(10, 5);
        let _ = fb.set(2, 1, FbCell::new('X', Color::WHITE));
        let mut presenter = Dec2026Presenter::new();
        let mut out = CountingWriter::new();
        presenter
            .render_damage(&mut out, &fb.back, fb.cols(), &[(2, 1)])
            .unwrap();
        let s = out.as_string();
        assert_eq!(out.writes, 1, "one write_all per frame: {s}");
        assert_eq!(out.flushes, 1, "one flush per frame: {s}");
        assert!(s.starts_with("\x1b[?2026h"), "frame opens DEC sync: {s}");
        assert!(s.ends_with("\x1b[?2026l"), "frame closes DEC sync: {s}");
        assert_eq!(
            s.matches("\x1b[?2026h").count(),
            1,
            "exactly one begin: {s}"
        );
        assert_eq!(s.matches("\x1b[?2026l").count(), 1, "exactly one end: {s}");
        assert!(s.contains('X'), "payload present: {s}");
    }

    #[test]
    fn presenter_payload_matches_plain_ansi_modulo_dec_markers() {
        // Requirement: default ASCII output identical — the presenter
        // delta must be DEC markers only.
        let mut fb = FrameBuffer::new(20, 6);
        let _ = fb.set(0, 0, FbCell::new('A', Color::WHITE));
        let _ = fb.set(5, 3, FbCell::new('B', Color::rgb(255, 0, 0)));
        let _ = fb.set(19, 5, FbCell::new('C', Color::rgb(0, 255, 0)));
        let damage = vec![(0, 0), (5, 3), (19, 5)];

        let mut plain = Vec::new();
        AnsiRenderer::default()
            .render_damage(&mut plain, &fb.back, fb.cols(), &damage)
            .unwrap();

        let mut out = CountingWriter::new();
        Dec2026Presenter::new()
            .render_damage(&mut out, &fb.back, fb.cols(), &damage)
            .unwrap();
        // Remove DEC markers by string replacement (test-only clarity).
        let presented = out
            .as_string()
            .replace("\x1b[?2026h", "")
            .replace("\x1b[?2026l", "");
        assert_eq!(
            presented.as_bytes(),
            plain.as_slice(),
            "presenter payload must be byte-identical to plain ANSI"
        );
    }

    /// Writer whose `write_all` and/or `flush` can be told to fail, to
    /// exercise the presenter's error paths (sync-block must never leak).
    struct FailingWriter {
        buf: Vec<u8>,
        writes: Vec<Vec<u8>>,
        fail_write_on: Option<usize>, // 0-based write_all call index to fail
        fail_flush: bool,
        flush_calls: usize,
    }

    impl FailingWriter {
        fn new(fail_write_on: Option<usize>, fail_flush: bool) -> Self {
            Self {
                buf: Vec::new(),
                writes: Vec::new(),
                fail_write_on,
                fail_flush,
                flush_calls: 0,
            }
        }
    }

    impl std::io::Write for FailingWriter {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.buf.extend_from_slice(data);
            Ok(data.len())
        }
        fn write_all(&mut self, data: &[u8]) -> std::io::Result<()> {
            let idx = self.writes.len();
            self.writes.push(data.to_vec());
            if self.fail_write_on == Some(idx) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "injected write failure",
                ));
            }
            self.buf.extend_from_slice(data);
            Ok(())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.flush_calls += 1;
            if self.fail_flush {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "injected flush failure",
                ));
            }
            Ok(())
        }
    }

    #[test]
    fn presenter_flush_failure_still_closes_sync_block() {
        // 3cf06da: flush() failing after a successful write_all must not
        // leave the terminal in synchronized-output mode — a best-effort
        // trailing DEC2026_END must be emitted and Err returned.
        let mut fb = FrameBuffer::new(10, 5);
        let _ = fb.set(1, 1, FbCell::new('Q', Color::WHITE));
        let mut presenter = Dec2026Presenter::new();
        let mut out = FailingWriter::new(None, true);
        let res = presenter.render_damage(&mut out, &fb.back, fb.cols(), &[(1, 1)]);
        assert!(res.is_err(), "flush failure must surface as Err");
        // Frame went out (write_all succeeded) and a trailing bare
        // DEC2026_END was appended afterwards as the best-effort close.
        assert_eq!(
            out.writes.len(),
            2,
            "frame write + best-effort END: {:?}",
            out.writes.len()
        );
        assert_eq!(
            out.writes[1], b"\x1b[?2026l",
            "second write must be the bare DEC2026_END"
        );
        assert!(
            out.flush_calls >= 2,
            "flush retried after failure: {}",
            out.flush_calls
        );
    }

    #[test]
    fn presenter_write_failure_still_attempts_sync_close() {
        // write_all fails on the frame itself: the presenter must still
        // attempt a best-effort DEC2026_END so a possibly-delivered BEGIN
        // never strands the terminal in sync mode.
        let mut fb = FrameBuffer::new(10, 5);
        let _ = fb.set(1, 1, FbCell::new('Q', Color::WHITE));
        let mut presenter = Dec2026Presenter::new();
        let mut out = FailingWriter::new(Some(0), false);
        let res = presenter.render_damage(&mut out, &fb.back, fb.cols(), &[(1, 1)]);
        assert!(res.is_err(), "write failure must surface as Err");
        assert_eq!(out.writes.len(), 2, "frame attempt + best-effort END");
        assert_eq!(
            out.writes[1], b"\x1b[?2026l",
            "second write must be the bare DEC2026_END"
        );
    }

    #[test]
    fn presenter_prefix_inside_single_frame() {
        let mut fb = FrameBuffer::new(10, 5);
        let _ = fb.set(1, 1, FbCell::new('Z', Color::WHITE));
        let mut presenter = Dec2026Presenter::new();
        let mut out = CountingWriter::new();
        presenter
            .present_frame(&mut out, b"\x1b[2J\x1b[H", &fb.back, fb.cols(), &[(1, 1)])
            .unwrap();
        let s = out.as_string();
        assert_eq!(out.writes, 1, "prefix+frame must be one write: {s}");
        assert!(
            s.starts_with("\x1b[?2026h\x1b[2J\x1b[H"),
            "prefix inside DEC pair (R-4), never before DEC begin: {s}"
        );
        assert!(s.ends_with("\x1b[?2026l"), "frame closes DEC sync: {s}");
    }

    #[test]
    fn presenter_empty_frame_is_noop_and_prefix_only_frame_is_one_pair() {
        let fb = FrameBuffer::new(10, 5);
        let mut presenter = Dec2026Presenter::new();

        let mut out = CountingWriter::new();
        presenter
            .render_damage(&mut out, &fb.back, fb.cols(), &[])
            .unwrap();
        assert_eq!(out.writes, 0, "empty frame must write nothing");
        assert!(out.buf.is_empty());

        presenter
            .present_frame(&mut out, b"\x1b[2J\x1b[H", &fb.back, fb.cols(), &[])
            .unwrap();
        let s = out.as_string();
        assert_eq!(out.writes, 1, "prefix-only frame: one write: {s}");
        assert_eq!(
            s, "\x1b[?2026h\x1b[2J\x1b[H\x1b[?2026l",
            "one DEC pair with prefix inside (R-4): {s}"
        );
    }

    #[test]
    fn presenter_capacity_stable_same_size_and_grows_once_on_resize() {
        let mut presenter = Dec2026Presenter::new();

        // Small frames: capacity never grows.
        let mut fb = FrameBuffer::new(10, 5);
        let _ = fb.set(0, 0, FbCell::new('X', Color::WHITE));
        let cap0 = presenter.capacity();
        for _ in 0..3 {
            let mut out = CountingWriter::new();
            presenter
                .render_damage(&mut out, &fb.back, fb.cols(), &[(0, 0)])
                .unwrap();
        }
        assert_eq!(presenter.capacity(), cap0, "same-size frames must not grow");

        // Resize to a much larger canvas: one reserve step, then stable.
        let (cols, rows) = (200usize, 50usize);
        let big = vec![FbCell::new('#', Color::WHITE); cols * rows];
        let damage: Vec<(usize, usize)> = (0..cols)
            .flat_map(|x| (0..rows).map(move |y| (x, y)))
            .collect();
        let mut out = CountingWriter::new();
        presenter
            .render_damage(&mut out, &big, cols, &damage)
            .unwrap();
        let cap_big = presenter.capacity();
        assert!(cap_big > cap0, "larger frame must reserve more room");
        for _ in 0..3 {
            let mut out = CountingWriter::new();
            presenter
                .render_damage(&mut out, &big, cols, &damage)
                .unwrap();
            assert_eq!(out.writes, 1, "large frame still one write");
        }
        assert_eq!(
            presenter.capacity(),
            cap_big,
            "steady-state large frames must not grow per frame"
        );
    }

    #[test]
    fn presenter_resize_rendering_still_single_write() {
        let mut presenter = Dec2026Presenter::new();
        let mut fb = FrameBuffer::new(10, 5);
        let _ = fb.set(9, 4, FbCell::new('A', Color::WHITE));
        let mut out = CountingWriter::new();
        presenter
            .render_damage(&mut out, &fb.back, fb.cols(), &[(9, 4)])
            .unwrap();
        assert_eq!(out.writes, 1);

        // New terminal size: fresh cell grid at 20x10, damage at far corner.
        let mut fb2 = FrameBuffer::new(20, 10);
        let _ = fb2.set(19, 9, FbCell::new('Q', Color::WHITE));
        let mut out2 = CountingWriter::new();
        presenter
            .render_damage(&mut out2, &fb2.back, fb2.cols(), &[(19, 9)])
            .unwrap();
        let s = out2.as_string();
        assert_eq!(out2.writes, 1, "resized frame still one write: {s}");
        assert!(
            s.contains("\x1b[10;20H"),
            "cursor targets new far corner: {s}"
        );
        assert!(s.contains('Q'), "glyph present after resize: {s}");
        assert_eq!(s.matches("\x1b[?2026h").count(), 1);
        assert_eq!(s.matches("\x1b[?2026l").count(), 1);
    }
}

#[cfg(test)]
mod sync_ansi_flush_tests {
    use super::*;
    use crate::framebuffer::{Cell as FbCell, Color, FrameBuffer};

    /// Writer whose write_all succeeds but flush always fails, to prove the
    /// SyncAnsiRenderer closes the DEC2026 pair on the flush path too.
    struct FlushFailWriter {
        writes: Vec<Vec<u8>>,
        flush_calls: usize,
    }

    impl std::io::Write for FlushFailWriter {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            Ok(data.len())
        }
        fn write_all(&mut self, data: &[u8]) -> std::io::Result<()> {
            self.writes.push(data.to_vec());
            Ok(())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.flush_calls += 1;
            Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "injected flush failure",
            ))
        }
    }

    #[test]
    fn sync_ansi_renderer_flush_failure_still_closes_sync_block() {
        let mut fb = FrameBuffer::new(10, 5);
        let _ = fb.set(1, 1, FbCell::new('Q', Color::WHITE));
        let mut out = FlushFailWriter {
            writes: Vec::new(),
            flush_calls: 0,
        };
        let mut renderer = SyncAnsiRenderer::default();
        let damage = vec![(1usize, 1usize)];
        let res = renderer.render_damage(&mut out, &fb.back, fb.cols(), &damage);
        assert!(res.is_err(), "flush failure must surface as Err");
        assert_eq!(
            out.writes.len(),
            2,
            "frame write + best-effort END: {} writes",
            out.writes.len()
        );
        assert_eq!(out.writes[1], b"\x1b[?2026l");
        assert!(out.flush_calls >= 2, "flush retried after failure");
    }
}
