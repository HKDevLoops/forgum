//! Double-buffered framebuffer.
//!
//! **The fix for BUG-E1**: `Cell` previously derived `PartialEq` including a
//! `dirty: bool` field. Since `clear()` set `dirty=false` and `Cell::new()`
//! set `dirty=true`, every rendered cell was always "different" — the
//! scheduler therefore never saw zero damage and idled at 60 fps for a
//! static cow. The fix is a manual `PartialEq` comparing only `ch, fg, bg,
//! alpha` — and dropping the `dirty` field entirely.
//!
//! **Perf (T1/D1/D3):** damage is tracked *incrementally* inside `set()`,
//! comparing the incoming cell against `front` (the last drawn frame). The
//! bitmap + reused damage list make `compute_damage()` `O(changed cells)`,
//! `O(1)` amortized per cell, and **zero-allocation when the frame is
//! static** (no `HashSet` per frame). `clear()` marks nothing dirty; only
//! subsequent `set()`s against the still-old front do (G1). `swap()` =
//! `mem::swap(back, front)` and resets the trackers.

/// RGBA color with 8-bit channels. Alpha is 0 = transparent, 255 = opaque.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const BLACK: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: 255,
    };
    pub const WHITE: Self = Self {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };
    pub const TRANSPARENT: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: 0,
    };

    #[must_use]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    #[must_use]
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Scale RGB components by a luminance multiplier factor, clamping to [0, 255].
    #[must_use]
    pub fn scale_luminance(self, factor: f32) -> Self {
        let f = factor.max(0.0);
        Self {
            r: ((self.r as f32) * f).round().min(255.0) as u8,
            g: ((self.g as f32) * f).round().min(255.0) as u8,
            b: ((self.b as f32) * f).round().min(255.0) as u8,
            a: self.a,
        }
    }
}

/// One cell in the framebuffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
    pub alpha: u8,
}

impl Cell {
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            ch: ' ',
            fg: Color::WHITE,
            bg: Color::TRANSPARENT,
            alpha: 0,
        }
    }

    #[must_use]
    pub const fn new(ch: char, fg: Color) -> Self {
        let code = ch as u32;
        // Security: Neutralize control characters (C0: 0x00..0x1F, DEL: 0x7F, C1: 0x80..0x9F)
        // to prevent terminal escape sequence injection and malicious cursor/clipboard manipulation.
        let sanitized_glyph = if code < 0x20 || code == 0x7F || (code >= 0x80 && code <= 0x9F) {
            ' '
        } else {
            ch
        };
        Self {
            ch: sanitized_glyph,
            fg,
            bg: Color::TRANSPARENT,
            alpha: 255,
        }
    }

    #[must_use]
    pub const fn with_bg(ch: char, fg: Color, bg: Color) -> Self {
        let code = ch as u32;
        let sanitized_glyph = if code < 0x20 || code == 0x7F || (code >= 0x80 && code <= 0x9F) {
            ' '
        } else {
            ch
        };
        Self {
            ch: sanitized_glyph,
            fg,
            bg,
            alpha: 255,
        }
    }
}

impl Default for Cell {
    fn default() -> Self {
        Self::empty()
    }
}

/// Double-buffered framebuffer. The front buffer is what we last *drew*;
/// the back buffer is what we're building for the *next* frame.
#[derive(Debug, Clone)]
pub struct FrameBuffer {
    pub width: usize,
    pub height: usize,
    pub back: Vec<Cell>,
    pub front: Vec<Cell>,
    /// Per-cell dirty flag: `true` iff `back[i] != front[i]` since the last
    /// `clear()`/`swap()`. Indexed the same as `back`/`front`.
    dirty: Vec<bool>,
    /// Reused list of `(x, y)` damage cells for the current frame. Emptied on
    /// `clear()`/`swap()`; appended to by `set()`.
    damage_list: Vec<(usize, usize)>,
}

pub const MAX_WIDTH: usize = 8192;
pub const MAX_HEIGHT: usize = 4096;

impl FrameBuffer {
    #[must_use]
    pub fn new(width: usize, height: usize) -> Self {
        let width = width.min(MAX_WIDTH);
        let height = height.min(MAX_HEIGHT);
        let sz = width.saturating_mul(height);
        Self {
            width,
            height,
            back: vec![Cell::empty(); sz],
            front: vec![Cell::empty(); sz],
            dirty: vec![false; sz],
            damage_list: Vec::with_capacity(sz),
        }
    }

    /// Create a FrameBuffer from a raw cell slice (for the 3-thread engine).
    /// The `cells` slice becomes the back buffer; front starts empty.
    #[must_use]
    pub fn from_raw(width: usize, height: usize, cells: &[Cell]) -> Self {
        let width = width.min(MAX_WIDTH);
        let height = height.min(MAX_HEIGHT);
        let sz = width.saturating_mul(height);
        let mut back = cells.to_vec();
        back.resize(sz, Cell::empty());
        Self {
            width,
            height,
            back,
            front: vec![Cell::empty(); sz],
            dirty: vec![false; sz],
            damage_list: Vec::with_capacity(sz),
        }
    }

    /// Create a FrameBuffer by taking ownership of a cell vector.
    /// The vector becomes the back buffer; front starts empty.
    /// Used by the SIM thread to avoid cloning when building frames.
    #[must_use]
    pub fn from_raw_owned(width: usize, height: usize, cells: Vec<Cell>) -> Self {
        let width = width.min(MAX_WIDTH);
        let height = height.min(MAX_HEIGHT);
        let sz = width.saturating_mul(height);
        let mut back = cells;
        back.resize(sz, Cell::empty());
        Self {
            width,
            height,
            back,
            front: vec![Cell::empty(); sz],
            dirty: vec![false; sz],
            damage_list: Vec::with_capacity(sz),
        }
    }

    /// Replace the back buffer with empty cells (does *not* touch front).
    ///
    /// Marks **nothing** dirty — only cells written via `set()` afterwards
    /// become damaged (G1). Resets the incremental trackers.
    pub fn clear(&mut self) {
        self.back.fill(Cell::empty());
        self.dirty.fill(false);
        self.damage_list.clear();
    }

    /// Write a cell into the back buffer at `(x, y)`. Returns `true` if the
    /// cell was within bounds.
    ///
    /// If the new cell differs from `front[i]` (the last drawn frame), the
    /// cell is marked dirty and recorded in the damage list (O(changed),
    /// no allocation when nothing changes).
    pub fn set(&mut self, x: usize, y: usize, cell: Cell) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        let i = y * self.width + x;
        self.back[i] = cell;
        if cell != self.front[i] && !self.dirty[i] {
            self.dirty[i] = true;
            self.damage_list.push((x, y));
        }
        true
    }

    /// Read a cell from the front buffer.
    #[must_use]
    pub fn get(&self, x: usize, y: usize) -> Cell {
        if x >= self.width || y >= self.height {
            return Cell::empty();
        }
        self.front[y * self.width + x]
    }

    /// Read a cell from the **back** buffer (the frame currently being built).
    ///
    /// This is what the renderer should read so the *just-rendered* frame is
    /// drawn rather than the stale last-swapped one (BUG-A stale-frame fix).
    #[must_use]
    pub fn get_back(&self, x: usize, y: usize) -> Cell {
        if x >= self.width || y >= self.height {
            return Cell::empty();
        }
        self.back[y * self.width + x]
    }

    /// Resize. Both buffers are reset to empty and the trackers cleared.
    pub fn resize(&mut self, width: usize, height: usize) {
        let width = width.min(MAX_WIDTH);
        let height = height.min(MAX_HEIGHT);
        if self.width == width && self.height == height {
            return;
        }
        let sz = width.saturating_mul(height);
        self.width = width;
        self.height = height;
        self.back.clear();
        self.back.resize(sz, Cell::empty());
        self.front.clear();
        self.front.resize(sz, Cell::empty());
        self.dirty.clear();
        self.dirty.resize(sz, false);
        self.damage_list.clear();
    }

    /// Return the set of `(x, y)` cells that changed in the back buffer since
    /// the last `clear()`/`swap()`. This is **`O(changed cells)`** and
    /// **zero-alloc when the frame is static** (no `HashSet`).
    #[must_use]
    pub fn compute_damage(&self) -> &[(usize, usize)] {
        &self.damage_list
    }

    /// Evaluates full damage into a pre-allocated vector `out`, clearing it first and avoiding re-allocations.
    pub fn compute_full_damage_into(&self, out: &mut Vec<(usize, usize)>) {
        out.clear();
        out.extend_from_slice(&self.damage_list);
        for y in 0..self.height {
            let row_offset = y * self.width;
            for x in 0..self.width {
                let i = row_offset + x;
                if self.front[i].alpha > 0 && self.back[i].alpha == 0 && !self.dirty[i] {
                    out.push((x, y));
                }
            }
        }
        out.sort_unstable_by_key(|&(x, y)| (y, x));
        out.dedup();
    }

    /// Return all changed `(x, y)` cells, including cells that were visible in `front`
    /// but vacated (cleared to empty) in `back`. This ensures the terminal renderer
    /// writes whitespace to erase vacated cells, eliminating any ghost trails or residue.
    #[must_use]
    pub fn compute_full_damage(&self) -> Vec<(usize, usize)> {
        let mut damage = Vec::with_capacity(self.damage_list.len() + 16);
        self.compute_full_damage_into(&mut damage);
        damage
    }

    #[must_use]
    pub fn cols(&self) -> usize {
        self.width
    }

    /// Apply Color Vision Deficiency (CVD) accessibility translation filter to all active back-buffer cells.
    pub fn apply_colorblind_filter(&mut self, mode: forgum_platform::ColorblindMode) {
        if mode == forgum_platform::ColorblindMode::None {
            return;
        }
        for (i, cell) in self.back.iter_mut().enumerate() {
            if cell.alpha > 0 {
                let (r, g, b) = mode.adjust_rgb(cell.fg.r, cell.fg.g, cell.fg.b);
                if (cell.fg.r, cell.fg.g, cell.fg.b) != (r, g, b) {
                    cell.fg.r = r;
                    cell.fg.g = g;
                    cell.fg.b = b;
                    let x = i % self.width;
                    let y = i / self.width;
                    if !self.dirty[i] {
                        self.dirty[i] = true;
                        self.damage_list.push((x, y));
                    }
                }
            }
        }
    }

    /// Quantize all active back-buffer colors to the specified bit depth to coalesce ANSI escapes.
    pub fn quantize_colors(&mut self, quant_bits: u8) {
        if quant_bits == 0 {
            return;
        }
        for cell in self.back.iter_mut() {
            if cell.alpha > 0 {
                let (r, g, b) = quantize_rgb(cell.fg.r, cell.fg.g, cell.fg.b, quant_bits);
                cell.fg.r = r;
                cell.fg.g = g;
                cell.fg.b = b;
                if cell.bg != Color::TRANSPARENT {
                    let (br, bg, bb) = quantize_rgb(cell.bg.r, cell.bg.g, cell.bg.b, quant_bits);
                    cell.bg.r = br;
                    cell.bg.g = bg;
                    cell.bg.b = bb;
                }
            }
        }
    }

    /// Create a high-resolution 2D TrueColor `PixelCanvas` mapped to this FrameBuffer's dimensions.
    #[must_use]
    pub fn to_pixel_canvas(&self) -> crate::pixel_engine::PixelCanvas {
        let mut canvas = crate::pixel_engine::PixelCanvas::new(self.width, self.height);
        canvas.blit_from_framebuffer(self);
        canvas
    }

    /// Blit a `PixelCanvas` directly into this FrameBuffer's back buffer using dual-pixel encoding.
    pub fn blit_pixel_canvas(&mut self, canvas: &crate::pixel_engine::PixelCanvas) {
        canvas.blit_to_framebuffer(self);
    }

    /// Swap buffers: `front` becomes the frame just built in `back`, and `back`
    /// is repopulated as a copy of that displayed frame so the next frame is
    /// built on top of it.
    ///
    /// Damage is measured by comparing each `set()` against `front` (the last
    /// displayed frame). Resetting the trackers here means the next frame's
    /// `set()` calls measure damage against the freshly-displayed front buffer
    /// (G1), and `get_back` returns the displayed content until overwritten —
    /// which is what `render_damage` reads to draw the current (non-stale)
    /// frame (BUG-A).
    pub fn swap(&mut self) {
        std::mem::swap(&mut self.back, &mut self.front);
        self.dirty.fill(false);
        self.damage_list.clear();
    }
}

/// Quantize RGB components to reduce ANSI TrueColor escape sequence churn.
/// - bits = 4: Quantize to 4 bits per channel (16 uniform levels).
/// - bits = 8: Quantize to 8-bit color cube (3-3-2).
/// - bits = 16: Quantize to 16-bit 5-6-5 color space.
/// - bits = 0: No quantization (pass through unchanged).
#[inline]
#[must_use]
pub fn quantize_rgb(r: u8, g: u8, b: u8, bits: u8) -> (u8, u8, u8) {
    match bits {
        4 => {
            let q = |v: u8| -> u8 {
                let v4 = (u16::from(v) * 15 + 127) / 255;
                (v4 * 17) as u8
            };
            (q(r), q(g), q(b))
        }
        8 => {
            let qr = ((u16::from(r >> 5) * 255) / 7) as u8;
            let qg = ((u16::from(g >> 5) * 255) / 7) as u8;
            let qb = ((u16::from(b >> 6) * 255) / 3) as u8;
            (qr, qg, qb)
        }
        16 => {
            let qr = ((u16::from(r >> 3) * 255) / 31) as u8;
            let qg = ((u16::from(g >> 2) * 255) / 63) as u8;
            let qb = ((u16::from(b >> 3) * 255) / 31) as u8;
            (qr, qg, qb)
        }
        _ => (r, g, b),
    }
}

/// Sub-cell rasterization mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SubCellMode {
    #[default]
    Ascii1x1,
    HalfBlock1x2,
    Braille2x4,
    HybridLiquid,
}

impl SubCellMode {
    #[must_use]
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "halfblock" | "half-block" | "half_block" | "1x2" => Self::HalfBlock1x2,
            "braille" | "2x4" => Self::Braille2x4,
            "hybrid" | "hybridliquid" | "liquid" => Self::HybridLiquid,
            _ => Self::Ascii1x1,
        }
    }

    /// Safely resolves sub-cell mode enforcing quarantine when experimental blitters are not opted into.
    #[must_use]
    pub fn parse_safe(s: &str, experimental_blitter: bool) -> Self {
        let mode = Self::parse(s);
        if mode.is_experimental() && !experimental_blitter {
            Self::HalfBlock1x2
        } else {
            mode
        }
    }

    /// Indicates whether this blitter is in quarantine.
    #[must_use]
    pub const fn is_experimental(self) -> bool {
        matches!(self, Self::Braille2x4 | Self::HybridLiquid)
    }
}

/// High-resolution sub-cell canvas rasterizer.
#[derive(Debug, Clone)]
pub struct SubCellCanvas {
    pub cell_width: usize,
    pub cell_height: usize,
    pub mode: SubCellMode,
    pub dots: Vec<bool>,
    pub colors: Vec<Color>,
}

impl SubCellCanvas {
    #[must_use]
    pub fn new(cell_width: usize, cell_height: usize, mode: SubCellMode) -> Self {
        let (pw, ph) = match mode {
            SubCellMode::Braille2x4 | SubCellMode::HybridLiquid => {
                (cell_width * 2, cell_height * 4)
            }
            SubCellMode::HalfBlock1x2 => (cell_width, cell_height * 2),
            SubCellMode::Ascii1x1 => (cell_width, cell_height),
        };
        let total = pw * ph;
        Self {
            cell_width,
            cell_height,
            mode,
            dots: vec![false; total],
            colors: vec![Color::TRANSPARENT; total],
        }
    }

    pub fn clear(&mut self) {
        self.dots.fill(false);
        self.colors.fill(Color::TRANSPARENT);
    }

    #[must_use]
    pub fn pixel_dimensions(&self) -> (usize, usize) {
        match self.mode {
            SubCellMode::Braille2x4 | SubCellMode::HybridLiquid => {
                (self.cell_width * 2, self.cell_height * 4)
            }
            SubCellMode::HalfBlock1x2 => (self.cell_width, self.cell_height * 2),
            SubCellMode::Ascii1x1 => (self.cell_width, self.cell_height),
        }
    }

    pub fn set_pixel(&mut self, px: usize, py: usize, color: Color) -> bool {
        let (pw, ph) = self.pixel_dimensions();
        if px >= pw || py >= ph {
            return false;
        }
        let idx = py * pw + px;
        self.dots[idx] = true;
        self.colors[idx] = color;
        true
    }

    /// Rasterize the sub-cell pixels onto a target `FrameBuffer`.
    pub fn render_to_framebuffer(&self, fb: &mut FrameBuffer, color_quant: Option<u8>) {
        let quant_bits = color_quant.unwrap_or(0);
        match self.mode {
            SubCellMode::Braille2x4 | SubCellMode::HybridLiquid => {
                let pw = self.cell_width * 2;
                for cy in 0..self.cell_height {
                    for cx in 0..self.cell_width {
                        let mut mask = 0u8;
                        let mut sum_r = 0u32;
                        let mut sum_g = 0u32;
                        let mut sum_b = 0u32;
                        let mut active_count = 0u32;

                        let dot_bits = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];

                        for (dy, row_bits) in dot_bits.iter().enumerate() {
                            let py = cy * 4 + dy;
                            for (dx, &bit) in row_bits.iter().enumerate() {
                                let px = cx * 2 + dx;
                                let idx = py * pw + px;
                                if idx < self.dots.len() && self.dots[idx] {
                                    mask |= bit;
                                    let col = self.colors[idx];
                                    sum_r += u32::from(col.r);
                                    sum_g += u32::from(col.g);
                                    sum_b += u32::from(col.b);
                                    active_count += 1;
                                }
                            }
                        }

                        if mask > 0 {
                            let ch = char::from_u32(0x2800 + u32::from(mask)).unwrap_or(' ');
                            let mut avg_col = Color::rgb(
                                (sum_r / active_count) as u8,
                                (sum_g / active_count) as u8,
                                (sum_b / active_count) as u8,
                            );
                            if quant_bits > 0 {
                                let (qr, qg, qb) =
                                    quantize_rgb(avg_col.r, avg_col.g, avg_col.b, quant_bits);
                                avg_col.r = qr;
                                avg_col.g = qg;
                                avg_col.b = qb;
                            }
                            fb.set(cx, cy, Cell::new(ch, avg_col));
                        }
                    }
                }
            }
            SubCellMode::HalfBlock1x2 => {
                let pw = self.cell_width;
                for cy in 0..self.cell_height {
                    for cx in 0..self.cell_width {
                        let top_idx = (cy * 2) * pw + cx;
                        let bot_idx = (cy * 2 + 1) * pw + cx;
                        let top_active = top_idx < self.dots.len() && self.dots[top_idx];
                        let bot_active = bot_idx < self.dots.len() && self.dots[bot_idx];

                        if top_active || bot_active {
                            let (ch, mut fg, mut bg) = if top_active && bot_active {
                                ('▀', self.colors[top_idx], self.colors[bot_idx])
                            } else if top_active {
                                ('▀', self.colors[top_idx], Color::TRANSPARENT)
                            } else {
                                ('▄', self.colors[bot_idx], Color::TRANSPARENT)
                            };

                            if quant_bits > 0 {
                                let (fr, fg_, fb_) = quantize_rgb(fg.r, fg.g, fg.b, quant_bits);
                                fg.r = fr;
                                fg.g = fg_;
                                fg.b = fb_;
                                if bg != Color::TRANSPARENT {
                                    let (br, bg_, bb_) = quantize_rgb(bg.r, bg.g, bg.b, quant_bits);
                                    bg.r = br;
                                    bg.g = bg_;
                                    bg.b = bb_;
                                }
                            }
                            let mut cell = Cell::new(ch, fg);
                            cell.bg = bg;
                            fb.set(cx, cy, cell);
                        }
                    }
                }
            }
            SubCellMode::Ascii1x1 => {
                let pw = self.cell_width;
                for cy in 0..self.cell_height {
                    for cx in 0..self.cell_width {
                        let idx = cy * pw + cx;
                        if idx < self.dots.len() && self.dots[idx] {
                            let mut col = self.colors[idx];
                            if quant_bits > 0 {
                                let (qr, qg, qb) = quantize_rgb(col.r, col.g, col.b, quant_bits);
                                col.r = qr;
                                col.g = qg;
                                col.b = qb;
                            }
                            fb.set(cx, cy, Cell::new('*', col));
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── Cell ──────────────────────────────────────────────────────

    #[test]
    fn cell_partial_eq_compares_content_not_identity() {
        let a = Cell::new('x', Color::WHITE);
        let b = Cell::new('x', Color::WHITE);
        assert_eq!(a, b, "identical cells must be equal");
        // Different character
        let c = Cell::new('y', Color::WHITE);
        assert_ne!(a, c, "different chars must not be equal");
        // Different color
        let d = Cell::new('x', Color::BLACK);
        assert_ne!(a, d, "different colors must not be equal");
        // Different alpha
        let e = Cell {
            ch: 'x',
            fg: Color::WHITE,
            bg: Color::TRANSPARENT,
            alpha: 128,
        };
        assert_ne!(a, e, "different alpha must not be equal");
    }

    #[test]
    fn cell_empty_is_transparent() {
        let cell = Cell::empty();
        assert_eq!(cell.ch, ' ');
        assert_eq!(cell.fg, Color::WHITE);
        assert_eq!(cell.bg, Color::TRANSPARENT);
        assert_eq!(cell.alpha, 0);
    }

    #[test]
    fn cell_new_is_opaque() {
        let cell = Cell::new('X', Color::rgb(10, 20, 30));
        assert_eq!(cell.ch, 'X');
        assert_eq!(cell.fg, Color::rgb(10, 20, 30));
        assert_eq!(cell.bg, Color::TRANSPARENT);
        assert_eq!(cell.alpha, 255);
    }

    // ── Color ─────────────────────────────────────────────────────

    #[test]
    fn color_constants_values() {
        assert_eq!(
            Color::BLACK,
            Color {
                r: 0,
                g: 0,
                b: 0,
                a: 255
            }
        );
        assert_eq!(
            Color::WHITE,
            Color {
                r: 255,
                g: 255,
                b: 255,
                a: 255
            }
        );
        assert_eq!(
            Color::TRANSPARENT,
            Color {
                r: 0,
                g: 0,
                b: 0,
                a: 0
            }
        );
    }

    #[test]
    fn color_rgb_sets_alpha_255() {
        let c = Color::rgb(100, 150, 200);
        assert_eq!(c.r, 100);
        assert_eq!(c.g, 150);
        assert_eq!(c.b, 200);
        assert_eq!(c.a, 255);
    }

    #[test]
    fn color_rgba_preserves_alpha() {
        let c = Color::rgba(100, 150, 200, 42);
        assert_eq!(c.a, 42);
    }

    // ── FrameBuffer construction ──────────────────────────────────

    #[test]
    fn framebuffer_zero_size() {
        let fb = FrameBuffer::new(0, 0);
        assert_eq!(fb.width, 0);
        assert_eq!(fb.height, 0);
        assert!(fb.back.is_empty());
        assert!(fb.front.is_empty());
    }

    #[test]
    fn framebuffer_normal_size() {
        let fb = FrameBuffer::new(80, 24);
        assert_eq!(fb.width, 80);
        assert_eq!(fb.height, 24);
        assert_eq!(fb.back.len(), 80 * 24);
        assert_eq!(fb.front.len(), 80 * 24);
        // All cells should be empty
        for cell in &fb.back {
            assert_eq!(*cell, Cell::empty());
        }
    }

    #[test]
    fn framebuffer_1x1() {
        let mut fb = FrameBuffer::new(1, 1);
        assert!(fb.set(0, 0, Cell::new('x', Color::WHITE)));
        assert!(!fb.set(1, 0, Cell::new('x', Color::WHITE)));
        assert!(!fb.set(0, 1, Cell::new('x', Color::WHITE)));
        assert!(!fb.set(1, 1, Cell::new('x', Color::WHITE)));
    }

    // ── set/get ───────────────────────────────────────────────────

    #[test]
    fn set_writes_to_back_buffer() {
        let mut fb = FrameBuffer::new(4, 4);
        fb.set(2, 1, Cell::new('A', Color::WHITE));
        // Before swap: front is empty, back has the cell
        assert_eq!(fb.get(2, 1).ch, ' ', "front should be empty before swap");
        // After swap: front gets the cell
        fb.swap();
        assert_eq!(
            fb.get(2, 1).ch,
            'A',
            "after swap, front should have the cell"
        );
    }

    #[test]
    fn get_reads_from_front_buffer() {
        let mut fb = FrameBuffer::new(4, 4);
        fb.set(2, 1, Cell::new('A', Color::WHITE));
        fb.swap();
        // After swap, front has the cell
        assert_eq!(fb.get(2, 1).ch, 'A');
    }

    #[test]
    fn get_back_reads_back_buffer() {
        let mut fb = FrameBuffer::new(4, 4);
        // Set a cell in back, before any swap.
        fb.set(2, 1, Cell::new('A', Color::WHITE));
        // Before swap: back has 'A', front is empty.
        assert_eq!(fb.get_back(2, 1).ch, 'A', "back should have the cell");
        assert_eq!(fb.get(2, 1).ch, ' ', "front should be empty before swap");
        // Swap: back (empty, old front) <-> front (has 'A').
        fb.swap();
        // After swap: front has 'A', back has the old empty front.
        assert_eq!(fb.get(2, 1).ch, 'A', "front has the swapped content");
        assert_eq!(fb.get_back(2, 1).ch, ' ', "back has old empty front");
        // Now write a NEW cell to back without swapping.
        fb.set(0, 0, Cell::new('B', Color::WHITE));
        // back has 'B' at (0,0); front has 'A' at (2,1).
        assert_eq!(fb.get_back(0, 0).ch, 'B');
        assert_eq!(
            fb.get(0, 0).ch,
            ' ',
            "front must not see the unswapped back change"
        );
        assert_eq!(
            fb.get_back(2, 1).ch,
            ' ',
            "back no longer has old front's 'A'"
        );
    }

    #[test]
    fn out_of_bounds_set_returns_false() {
        let mut fb = FrameBuffer::new(2, 2);
        assert!(!fb.set(2, 0, Cell::new('x', Color::WHITE)));
        assert!(!fb.set(0, 2, Cell::new('x', Color::WHITE)));
        assert!(!fb.set(99, 99, Cell::new('x', Color::WHITE)));
        // In bounds
        assert!(fb.set(0, 0, Cell::new('x', Color::WHITE)));
        assert!(fb.set(1, 1, Cell::new('x', Color::WHITE)));
    }

    #[test]
    fn out_of_bounds_get_returns_empty() {
        let fb = FrameBuffer::new(2, 2);
        assert_eq!(fb.get(2, 0), Cell::empty());
        assert_eq!(fb.get(0, 2), Cell::empty());
        assert_eq!(fb.get(99, 99), Cell::empty());
    }

    // ── swap ──────────────────────────────────────────────────────

    #[test]
    fn swap_exchanges_buffers() {
        let mut fb = FrameBuffer::new(2, 1);
        fb.set(0, 0, Cell::new('A', Color::WHITE));
        fb.swap();
        assert_eq!(
            fb.get(0, 0).ch,
            'A',
            "after swap, front should have the cell"
        );
        // After swap, back gets the old front (empty). The next clear()
        // fills it, and effects render into it. No clone needed.
        assert_eq!(fb.back[0].ch, ' ', "after swap, back has old front");
    }

    #[test]
    fn double_swap_restores() {
        let mut fb = FrameBuffer::new(2, 1);
        fb.set(0, 0, Cell::new('A', Color::WHITE));
        fb.swap();
        fb.swap();
        // After two swaps without clone, back has the empty old front from the first swap
        // and front has what was originally back with 'A'. Then the second swap
        // exchanges them again.
        assert_eq!(fb.get(0, 0).ch, ' ');
    }

    // ── clear ─────────────────────────────────────────────────────

    #[test]
    fn clear_empties_back_buffer() {
        let mut fb = FrameBuffer::new(4, 4);
        fb.set(0, 0, Cell::new('a', Color::WHITE));
        fb.set(3, 3, Cell::new('b', Color::BLACK));
        fb.clear();
        for cell in &fb.back {
            assert_eq!(*cell, Cell::empty(), "cleared cell must be empty");
        }
    }

    #[test]
    fn clear_does_not_affect_front() {
        let mut fb = FrameBuffer::new(4, 4);
        fb.set(0, 0, Cell::new('a', Color::WHITE));
        fb.swap();
        fb.clear();
        // Front still has 'a'
        assert_eq!(fb.get(0, 0).ch, 'a');
    }

    #[test]
    fn clear_marks_nothing_dirty() {
        let mut fb = FrameBuffer::new(4, 4);
        fb.set(1, 1, Cell::new('a', Color::WHITE));
        fb.swap();
        fb.clear();
        // clear() must not record damage on its own; only later sets do.
        assert!(
            fb.compute_damage().is_empty(),
            "clear() must mark nothing dirty"
        );
    }

    // ── resize ────────────────────────────────────────────────────

    #[test]
    fn resize_resets_both_buffers() {
        let mut fb = FrameBuffer::new(2, 2);
        fb.set(0, 0, Cell::new('a', Color::WHITE));
        fb.set(1, 1, Cell::new('b', Color::WHITE));
        fb.swap();
        fb.resize(4, 4);
        assert_eq!(fb.width, 4);
        assert_eq!(fb.height, 4);
        assert_eq!(fb.back.len(), 16);
        assert_eq!(fb.front.len(), 16);
        // Both buffers should be empty
        for cell in &fb.back {
            assert_eq!(*cell, Cell::empty());
        }
        for cell in &fb.front {
            assert_eq!(*cell, Cell::empty());
        }
    }

    #[test]
    fn resize_to_smaller_invalidates_old_positions() {
        let mut fb = FrameBuffer::new(4, 4);
        fb.set(3, 3, Cell::new('x', Color::WHITE));
        fb.swap();
        fb.resize(2, 2);
        // Old position (3,3) is now out of bounds
        assert_eq!(fb.get(3, 3), Cell::empty());
        assert!(!fb.set(3, 3, Cell::new('y', Color::WHITE)));
    }

    #[test]
    fn resize_to_same_size_works() {
        let mut fb = FrameBuffer::new(4, 4);
        fb.set(0, 0, Cell::new('a', Color::WHITE));
        fb.resize(4, 4);
        assert_eq!(fb.width, 4);
        assert_eq!(fb.height, 4);
        // After resize, buffers are reset
        assert_eq!(fb.get(0, 0), Cell::empty());
    }

    // ── compute_damage (incremental, O(changed), no HashSet) ──────

    #[test]
    fn damage_empty_buffers() {
        let fb = FrameBuffer::new(3, 3);
        assert!(fb.compute_damage().is_empty());
    }

    #[test]
    fn damage_detects_erased_cells_preventing_ghost_residue() {
        let mut fb = FrameBuffer::new(4, 4);
        // Frame 1: draw character at (2, 2)
        fb.set(2, 2, Cell::new('x', Color::WHITE));
        fb.swap();
        // Frame 2: clear back buffer (cow moves or character disappears)
        fb.clear();
        // Cow draws at (1, 1), and explicitly sets (2, 2) to empty space
        fb.set(1, 1, Cell::new('y', Color::WHITE));
        fb.set(2, 2, Cell::empty());

        let dmg = fb.compute_damage();
        // BOTH the new cell (1, 1) and the erased cell (2, 2) must be in damage!
        assert!(dmg.contains(&(1, 1)), "new cell must be damaged");
        assert!(
            dmg.contains(&(2, 2)),
            "erased cell must be damaged so renderer clears it with space"
        );
        assert_eq!(dmg.len(), 2);
    }

    #[test]
    fn damage_after_set_and_swap() {
        let mut fb = FrameBuffer::new(4, 4);
        fb.set(1, 1, Cell::new('a', Color::WHITE));
        fb.swap();
        fb.clear();
        // clear() marks nothing dirty; overwriting the displayed cell with a
        // *different* value produces damage (G1: only subsequent sets do).
        fb.set(1, 1, Cell::new('b', Color::BLACK));
        let dmg = fb.compute_damage();
        assert!(dmg.contains(&(1, 1)));
        assert_eq!(dmg.len(), 1);
    }

    #[test]
    fn damage_same_content_no_damage() {
        let mut fb = FrameBuffer::new(4, 4);
        fb.set(1, 1, Cell::new('a', Color::WHITE));
        fb.swap();
        fb.clear();
        fb.set(1, 1, Cell::new('a', Color::WHITE));
        let dmg = fb.compute_damage();
        assert!(
            dmg.is_empty(),
            "same content should produce no damage, got {dmg:?}"
        );
    }

    #[test]
    fn damage_different_color_detected() {
        let mut fb = FrameBuffer::new(4, 4);
        fb.set(0, 0, Cell::new('a', Color::WHITE));
        fb.swap();
        fb.clear();
        fb.set(0, 0, Cell::new('a', Color::BLACK));
        let dmg = fb.compute_damage();
        assert!(dmg.contains(&(0, 0)));
    }

    #[test]
    fn damage_all_cells_changed() {
        let mut fb = FrameBuffer::new(2, 2);
        fb.set(0, 0, Cell::new('a', Color::WHITE));
        fb.set(1, 0, Cell::new('b', Color::WHITE));
        fb.set(0, 1, Cell::new('c', Color::WHITE));
        fb.set(1, 1, Cell::new('d', Color::WHITE));
        fb.swap();
        fb.clear();
        fb.set(0, 0, Cell::new('w', Color::BLACK));
        fb.set(1, 0, Cell::new('x', Color::BLACK));
        fb.set(0, 1, Cell::new('y', Color::BLACK));
        fb.set(1, 1, Cell::new('z', Color::BLACK));
        let dmg = fb.compute_damage();
        assert_eq!(dmg.len(), 4, "all 4 cells should be damaged");
        assert!(dmg.contains(&(0, 0)));
        assert!(dmg.contains(&(1, 0)));
        assert!(dmg.contains(&(0, 1)));
        assert!(dmg.contains(&(1, 1)));
    }

    #[test]
    fn damage_partial_change() {
        let mut fb = FrameBuffer::new(3, 3);
        // Fill all 9 cells in back, then swap so front = all 'a'
        for y in 0..3 {
            for x in 0..3 {
                fb.set(x, y, Cell::new('a', Color::WHITE));
            }
        }
        fb.swap();
        // Now back is empty (old front), front has all 'a'
        // Re-fill back with all 'a' (matching front), then change only (1,1)
        for y in 0..3 {
            for x in 0..3 {
                fb.set(x, y, Cell::new('a', Color::WHITE));
            }
        }
        fb.set(1, 1, Cell::new('b', Color::WHITE));
        let dmg = fb.compute_damage();
        assert_eq!(dmg.len(), 1, "only one cell changed, got {}", dmg.len());
        assert!(dmg.contains(&(1, 1)));
    }

    #[test]
    fn damage_not_duplicated_on_repeat_set() {
        let mut fb = FrameBuffer::new(4, 4);
        fb.set(1, 1, Cell::new('a', Color::WHITE));
        fb.swap();
        fb.clear();
        // Multiple identical sets on the same dirty cell must record it once.
        fb.set(1, 1, Cell::new('b', Color::BLACK));
        fb.set(1, 1, Cell::new('b', Color::BLACK));
        fb.set(1, 1, Cell::new('c', Color::WHITE));
        let dmg = fb.compute_damage();
        assert_eq!(dmg.len(), 1, "cell recorded once, got {}", dmg.len());
        assert!(dmg.contains(&(1, 1)));
    }

    #[test]
    fn damage_reset_by_swap() {
        let mut fb = FrameBuffer::new(4, 4);
        fb.set(0, 0, Cell::new('a', Color::WHITE));
        fb.swap();
        fb.clear();
        fb.set(0, 0, Cell::new('b', Color::BLACK));
        assert_eq!(fb.compute_damage().len(), 1);
        // swap resets the tracker; next frame starts clean.
        fb.swap();
        assert!(fb.compute_damage().is_empty());
    }

    // ── BUG-E1 invariant: identical cells → 0 damage ──────────────

    #[test]
    fn bug_e1_regression_identical_cells_zero_damage() {
        let mut fb = FrameBuffer::new(80, 24);
        // Fill back with a pattern
        for y in 0..24 {
            for x in 0..80 {
                let ch = ((x + y) % 26) as u8 + b'a';
                fb.set(x, y, Cell::new(ch as char, Color::WHITE));
            }
        }
        fb.swap();
        fb.clear();
        // Re-fill with the exact same pattern
        for y in 0..24 {
            for x in 0..80 {
                let ch = ((x + y) % 26) as u8 + b'a';
                fb.set(x, y, Cell::new(ch as char, Color::WHITE));
            }
        }
        let dmg = fb.compute_damage();
        assert!(
            dmg.is_empty(),
            "BUG-E1 regression: identical content should produce 0 damage, got {}",
            dmg.len()
        );
    }

    #[test]
    fn bug_e1_regression_single_cell_change() {
        let mut fb = FrameBuffer::new(80, 24);
        for y in 0..24 {
            for x in 0..80 {
                fb.set(x, y, Cell::new('x', Color::WHITE));
            }
        }
        fb.swap();
        fb.clear();
        for y in 0..24 {
            for x in 0..80 {
                fb.set(x, y, Cell::new('x', Color::WHITE));
            }
        }
        // Change one cell
        fb.set(40, 12, Cell::new('y', Color::WHITE));
        let dmg = fb.compute_damage();
        assert_eq!(dmg.len(), 1, "only one cell changed");
        assert!(dmg.contains(&(40, 12)));
    }

    // ── Clone ─────────────────────────────────────────────────────

    #[test]
    fn framebuffer_clone_independent() {
        let mut fb = FrameBuffer::new(4, 4);
        fb.set(0, 0, Cell::new('A', Color::WHITE));
        fb.swap();
        let mut clone = fb.clone();
        clone.set(0, 0, Cell::new('B', Color::BLACK));
        // Original unchanged — front still has 'A'
        assert_eq!(fb.get(0, 0).ch, 'A');
        // Clone's front also has 'A' (set writes to back, get reads front)
        assert_eq!(clone.get(0, 0).ch, 'A');
        // But clone's back has 'B'
        assert_eq!(clone.back[0].ch, 'B');
    }

    #[test]
    fn swap_preserves_front_for_next_damage_comparison() {
        let mut fb = FrameBuffer::new(10, 5);

        // Frame 1: render "A" at (0,0).
        fb.clear();
        fb.set(0, 0, Cell::new('A', Color::WHITE));
        let dmg1 = fb.compute_damage().to_vec();
        assert!(!dmg1.is_empty(), "frame 1 must produce damage");
        fb.swap();

        // After swap: front has "A", back has the previous empty front.
        assert_eq!(fb.get(0, 0).ch, 'A', "front must hold 'A' after swap");

        // Frame 2: render "A" again (no change).
        fb.clear();
        fb.set(0, 0, Cell::new('A', Color::WHITE));
        let dmg2 = fb.compute_damage().to_vec();
        assert!(
            dmg2.is_empty(),
            "identical frame should produce zero damage, got {}",
            dmg2.len()
        );
        fb.swap();

        // Frame 3: change to "B" at (0,0).
        fb.clear();
        fb.set(0, 0, Cell::new('B', Color::WHITE));
        let dmg3 = fb.compute_damage().to_vec();
        assert_eq!(
            dmg3.len(),
            1,
            "one cell changed, should produce exactly 1 damage"
        );
        assert!(dmg3.contains(&(0, 0)));
    }

    #[test]
    fn damage_is_empty_for_static_frame_after_multiple_swaps() {
        let mut fb = FrameBuffer::new(8, 4);
        fb.clear();
        fb.set(3, 1, Cell::new('X', Color::WHITE));
        fb.swap();

        // Render identical frames 5 times.
        for _ in 0..5 {
            fb.clear();
            fb.set(3, 1, Cell::new('X', Color::WHITE));
            let dmg = fb.compute_damage().to_vec();
            assert!(
                dmg.is_empty(),
                "static frame must produce zero damage after swaps, got {}",
                dmg.len()
            );
            fb.swap();
        }
    }

    #[test]
    fn damage_detects_vacated_cells_preventing_ghost_residue() {
        let mut fb = FrameBuffer::new(8, 4);

        // Frame 1: character 'X' drawn at (3, 1)
        fb.clear();
        fb.set(3, 1, Cell::new('X', Color::WHITE));
        fb.swap();
        assert_eq!(fb.get(3, 1).ch, 'X');

        // Frame 2: character vacated (not set in back, cleared to empty)
        fb.clear();
        // Nothing drawn at (3, 1)
        let full_dmg = fb.compute_full_damage();
        assert!(
            full_dmg.contains(&(3, 1)),
            "compute_full_damage must include vacated cell (3, 1) so renderer clears it with space"
        );
    }

    #[test]
    fn damage_compute_full_damage_into_reuses_buffer_without_realloc() {
        let mut fb = FrameBuffer::new(10, 5);
        fb.clear();
        fb.set(2, 2, Cell::new('Z', Color::WHITE));
        fb.swap();

        fb.clear();
        let mut reusable_damage = Vec::with_capacity(32);
        let cap_before = reusable_damage.capacity();
        fb.compute_full_damage_into(&mut reusable_damage);

        assert!(reusable_damage.contains(&(2, 2)));
        assert_eq!(reusable_damage.capacity(), cap_before);
    }

    #[test]
    fn quantize_rgb_modes() {
        let (r, g, b) = quantize_rgb(255, 128, 64, 4);
        assert_eq!(r, 255);
        assert_eq!(g, 136); // nearest 4-bit step
        assert_eq!(b, 68);

        let (r8, g8, b8) = quantize_rgb(255, 128, 64, 8);
        assert_eq!(r8, 255);
        assert!(g8 > 100);
        assert!(b8 > 0);

        let (r16, g16, b16) = quantize_rgb(255, 128, 64, 16);
        assert_eq!(r16, 255);
        assert!(g16 > 120);
        assert!(b16 > 0);

        let (r0, g0, b0) = quantize_rgb(255, 128, 64, 0);
        assert_eq!((r0, g0, b0), (255, 128, 64));
    }

    #[test]
    fn subcell_braille_canvas_rasterization() {
        let mut canvas = SubCellCanvas::new(2, 2, SubCellMode::Braille2x4);
        assert_eq!(canvas.pixel_dimensions(), (4, 8));

        // Dot 1 at (0, 0)
        canvas.set_pixel(0, 0, Color::rgb(255, 0, 0));
        let mut fb = FrameBuffer::new(2, 2);
        canvas.render_to_framebuffer(&mut fb, None);

        // Dot 1 corresponds to '\u{2801}' (⠁)
        let cell = fb.get_back(0, 0);
        assert_eq!(cell.ch, '\u{2801}');
        assert_eq!(cell.fg, Color::rgb(255, 0, 0));
    }

    #[test]
    fn subcell_halfblock_canvas_rasterization() {
        let mut canvas = SubCellCanvas::new(2, 2, SubCellMode::HalfBlock1x2);
        assert_eq!(canvas.pixel_dimensions(), (2, 4));

        // Top pixel only at (0, 0)
        canvas.set_pixel(0, 0, Color::rgb(0, 255, 0));
        let mut fb = FrameBuffer::new(2, 2);
        canvas.render_to_framebuffer(&mut fb, None);

        let cell = fb.get_back(0, 0);
        assert_eq!(cell.ch, '▀');
        assert_eq!(cell.fg, Color::rgb(0, 255, 0));
        assert_eq!(cell.bg, Color::TRANSPARENT);
    }

    #[test]
    fn subcell_mode_quarantine_enforcement() {
        assert!(SubCellMode::Braille2x4.is_experimental());
        assert!(SubCellMode::HybridLiquid.is_experimental());
        assert!(!SubCellMode::HalfBlock1x2.is_experimental());
        assert!(!SubCellMode::Ascii1x1.is_experimental());

        // Without experimental opt-in, braille and hybrid fallback to HalfBlock1x2
        assert_eq!(
            SubCellMode::parse_safe("braille", false),
            SubCellMode::HalfBlock1x2
        );
        assert_eq!(
            SubCellMode::parse_safe("2x4", false),
            SubCellMode::HalfBlock1x2
        );
        assert_eq!(
            SubCellMode::parse_safe("hybrid", false),
            SubCellMode::HalfBlock1x2
        );
        assert_eq!(
            SubCellMode::parse_safe("liquid", false),
            SubCellMode::HalfBlock1x2
        );

        // With experimental opt-in, original modes are preserved
        assert_eq!(
            SubCellMode::parse_safe("braille", true),
            SubCellMode::Braille2x4
        );
        assert_eq!(
            SubCellMode::parse_safe("hybrid", true),
            SubCellMode::HybridLiquid
        );
        assert_eq!(
            SubCellMode::parse_safe("halfblock", false),
            SubCellMode::HalfBlock1x2
        );
        assert_eq!(
            SubCellMode::parse_safe("ascii", false),
            SubCellMode::Ascii1x1
        );
    }
}
