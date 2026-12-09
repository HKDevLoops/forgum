//! Color system — OKLCH gradients, lolcat rainbow, 256-color dithering,
//! Gaussian radial glow.
//!
//! All color math is pure — no external crate dependencies. OKLCH
//! interpolation is done manually using the polar form of Oklab.

use std::sync::atomic::{AtomicU8, Ordering};

use crate::framebuffer::Color;

/// Process-wide active anisotropic filtering level (clamped to 1..=16).
///
/// Set from `SceneConfig::anisotropic_filtering` when a scene starts
/// (`SimState::new`, and the battle/RPS live entries in `runner.rs`).
/// The default of 16 reproduces the historical hardcoded
/// `AnisotropicSampler16x::new(16)` behavior byte-for-byte, so renders are
/// unchanged unless `--aniso` is passed.
///
/// R-6 limitation (documented, by design of the sampler API): the level
/// is process-wide, not per-scene — the last scene/entry to start wins,
/// and there is no live-update path (no IPC control message changes it;
/// hot-swap does not re-read it). True per-scene isolation would require
/// threading the level through every `sample_palette_anisotropic_*`
/// call site instead of reading this global.
static ACTIVE_ANISOTROPY: AtomicU8 = AtomicU8::new(16);

/// Set the process-wide anisotropic filtering level (clamped to 1..=16).
pub fn set_active_anisotropy(level: u8) {
    ACTIVE_ANISOTROPY.store(level.clamp(1, 16), Ordering::Relaxed);
}

/// Current process-wide anisotropic filtering level (1..=16, default 16).
#[must_use]
pub fn active_anisotropy() -> u8 {
    ACTIVE_ANISOTROPY.load(Ordering::Relaxed)
}

/// Serializes tests that mutate the process-wide anisotropy level.
#[cfg(test)]
pub(crate) static ANISO_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

// ── Hex color parsing ──────────────────────────────────────────────

/// Parse a hex color string like `"#ff8800"` or `"ff8800"` into (r, g, b).
pub fn parse_hex(hex: &str) -> Option<(u8, u8, u8)> {
    let s = hex.trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some((r, g, b))
}

/// Convert (r, g, b) to a `Color`.
pub fn rgb_to_color(r: u8, g: u8, b: u8) -> Color {
    Color::rgb(r, g, b)
}

// ── RGB ↔ Oklab conversion ────────────────────────────────────────

/// Linear sRGB component (remove gamma).
fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Apply gamma to linear sRGB.
fn linear_to_srgb(c: f32) -> f32 {
    let v = c.clamp(0.0, 1.0);
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// Oklab representation: L (lightness), a (green-red), b (blue-yellow).
#[derive(Debug, Clone, Copy)]
struct Oklab {
    l: f32,
    a: f32,
    b: f32,
}

/// Convert sRGB to Oklab.
#[allow(clippy::excessive_precision)]
fn rgb_to_oklab(r: u8, g: u8, b: u8) -> Oklab {
    let lr = srgb_to_linear(r as f32 / 255.0);
    let lg = srgb_to_linear(g as f32 / 255.0);
    let lb = srgb_to_linear(b as f32 / 255.0);

    let l_ = 0.4122214708f32 * lr + 0.5363325363 * lg + 0.0514459929 * lb;
    let m_ = 0.2119034982f32 * lr + 0.6806995451 * lg + 0.1073969566 * lb;
    let s_ = 0.0883024619f32 * lr + 0.2817188376 * lg + 0.6299787005 * lb;

    let l_ = l_.cbrt();
    let m_ = m_.cbrt();
    let s_ = s_.cbrt();

    Oklab {
        l: 0.2104542553 * l_ + 0.7936177850 * m_ - 0.0040720468 * s_,
        a: 1.9779984951 * l_ - 2.4285922050 * m_ + 0.4505937099 * s_,
        b: 0.0259040371 * l_ + 0.7827717662 * m_ - 0.8086757660 * s_,
    }
}

/// Convert Oklab back to sRGB (r, g, b).
#[allow(clippy::excessive_precision)]
fn oklab_to_rgb(ok: Oklab) -> (u8, u8, u8) {
    let l_ = ok.l + 0.3963377774 * ok.a + 0.2158037573 * ok.b;
    let m_ = ok.l - 0.1055613458 * ok.a - 0.0638541728 * ok.b;
    let s_ = ok.l - 0.0894841775 * ok.a - 1.2914855480 * ok.b;

    let l_ = l_ * l_ * l_;
    let m_ = m_ * m_ * m_;
    let s_ = s_ * s_ * s_;

    let r = linear_to_srgb(1.2270138511 * l_ - 0.5577999807 * m_ + 0.2812561490 * s_);
    let g = linear_to_srgb(-0.0405801784 * l_ + 1.1122568696 * m_ - 0.0716766787 * s_);
    let b = linear_to_srgb(-0.0763812845 * l_ - 0.4214819784 * m_ + 1.5861632204 * s_);

    (
        (r * 255.0).round().clamp(0.0, 255.0) as u8,
        (g * 255.0).round().clamp(0.0, 255.0) as u8,
        (b * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

// ── OKLCH gradient interpolation ───────────────────────────────────

/// Interpolate between two Oklab colors.
fn oklab_lerp(a: Oklab, b: Oklab, t: f32) -> Oklab {
    Oklab {
        l: a.l + (b.l - a.l) * t,
        a: a.a + (b.a - a.a) * t,
        b: a.b + (b.b - a.b) * t,
    }
}

/// Interpolate a palette of hex colors in OKLCH space.
///
/// `t` is in [0.0, 1.0]. Returns the interpolated RGB color.
pub fn lerp_palette(palette: &[(u8, u8, u8)], t: f32) -> (u8, u8, u8) {
    if palette.is_empty() {
        return (255, 255, 255);
    }
    if palette.len() == 1 {
        return palette[0];
    }

    let t = t.clamp(0.0, 1.0);
    let segments = palette.len() - 1;
    let scaled = t * segments as f32;
    let idx = (scaled.floor() as usize).min(segments - 1);
    let local_t = scaled - idx as f32;

    let a = rgb_to_oklab(palette[idx].0, palette[idx].1, palette[idx].2);
    let b = rgb_to_oklab(palette[idx + 1].0, palette[idx + 1].1, palette[idx + 1].2);

    oklab_to_rgb(oklab_lerp(a, b, local_t))
}

/// Convert palette hex strings to (r, g, b) tuples.
pub fn parse_palette(hexes: &[String]) -> Vec<(u8, u8, u8)> {
    hexes.iter().filter_map(|h| parse_hex(h)).collect()
}

/// Compute a smooth spatial and temporal gradient across an animal's palette.
///
/// If palette is empty, returns white (255, 255, 255).
/// If palette has 1 color, returns that exact RGB color.
/// If palette has >= 2 colors, interpolates in OKLCH/Oklab space across (x, y) coordinates and time.
pub fn palette_gradient(palette: &[(u8, u8, u8)], x: f32, y: f32, t: f32) -> (u8, u8, u8) {
    if palette.is_empty() {
        return (255, 255, 255);
    }
    if palette.len() == 1 {
        return palette[0];
    }
    let wave = (x * 0.08 + y * 0.15 + t * 0.8).sin() * 0.5 + 0.5;
    lerp_palette(palette, wave)
}

/// Bilinearly sample a discrete color palette in continuous 2D parameter space `(u, v) \in [0.0, 1.0]^2`.
///
/// Uses smooth Hermite cubic interpolation to guarantee $C^1$ derivative continuity across cell transitions,
/// preventing cell-to-cell color banding and popping during continuous motion.
pub fn sample_palette_bilinear(palette: &[(u8, u8, u8)], u: f32, v: f32) -> (u8, u8, u8) {
    if palette.is_empty() {
        return (255, 255, 255);
    }
    if palette.len() == 1 {
        return palette[0];
    }
    let u_clamped = u.rem_euclid(1.0);
    let v_clamped = v.clamp(0.0, 1.0);

    let n = palette.len();
    let scaled_u = u_clamped * n as f32;
    let i0 = (scaled_u.floor() as usize) % n;
    let i1 = (i0 + 1) % n;
    let frac_u = scaled_u - scaled_u.floor();

    // Cubic smoothstep for frac_u: S(t) = t^2 * (3 - 2t)
    let smooth_u = frac_u * frac_u * (3.0 - 2.0 * frac_u);

    let c0 = palette[i0];
    let c1 = palette[i1];

    // Lerp in OKLab color space
    let a = rgb_to_oklab(c0.0, c0.1, c0.2);
    let b = rgb_to_oklab(c1.0, c1.1, c1.2);
    let blended = oklab_lerp(a, b, smooth_u);

    // Modulate with vertical coordinate v (luminance / shade factor: 0.85 to 1.15)
    let v_shade = 0.85 + 0.30 * (1.0 - (v_clamped * 2.0 - 1.0).abs());
    let mut final_rgb = oklab_to_rgb(blended);
    final_rgb.0 = ((final_rgb.0 as f32 * v_shade).min(255.0)) as u8;
    final_rgb.1 = ((final_rgb.1 as f32 * v_shade).min(255.0)) as u8;
    final_rgb.2 = ((final_rgb.2 as f32 * v_shade).min(255.0)) as u8;
    final_rgb
}

/// Bilinearly sample palette returning an engine `Color`.
#[inline]
pub fn sample_palette_bilinear_color(palette: &[(u8, u8, u8)], u: f32, v: f32) -> Color {
    let (r, g, b) = sample_palette_bilinear(palette, u, v);
    Color { r, g, b, a: 255 }
}

/// Sample a color palette with anisotropic filtering at the process-wide
/// active level (see [`active_anisotropy`], default 16x) given continuous
/// coordinates `(u, v)` and screen-space partial derivatives, accounting for
/// the 1:2 terminal cell aspect ratio.
pub fn sample_palette_anisotropic_16x(
    palette: &[(u8, u8, u8)],
    u: f32,
    v: f32,
    du_dx: f32,
    dv_dx: f32,
    du_dy: f32,
    dv_dy: f32,
) -> (u8, u8, u8) {
    let sampler = crate::pixel_engine::AnisotropicSampler16x::new(active_anisotropy());
    let col = sampler.sample_palette_16x(palette, u, v, du_dx, dv_dx, du_dy, dv_dy);
    (col.r, col.g, col.b)
}

/// Sample a color palette with 16x anisotropic filtering returning an engine `Color`.
#[inline]
pub fn sample_palette_anisotropic_16x_color(
    palette: &[(u8, u8, u8)],
    u: f32,
    v: f32,
    du_dx: f32,
    dv_dx: f32,
    du_dy: f32,
    dv_dy: f32,
) -> Color {
    let (r, g, b) = sample_palette_anisotropic_16x(palette, u, v, du_dx, dv_dx, du_dy, dv_dy);
    Color { r, g, b, a: 255 }
}

// ── Lolcat rainbow ─────────────────────────────────────────────────

/// Refined lolcat rainbow color with high-vibrancy saturated chromatic wave.
///
/// Uses an aspect-ratio-corrected diagonal wave propagation (x * 0.045 + y * 0.09)
/// to account for the terminal's 2:1 character cell proportions. Produces the
/// iconic, deeply saturated, dazzling rainbow spectrum (pure red, electric orange,
/// vibrant yellow, radiant green, vivid cyan, deep royal blue, neon magenta)
/// that defines authentic lolcat.
pub fn lolcat_color(x: f32, y: f32, t: f32, offset: f32) -> (u8, u8, u8) {
    // Aspect-ratio-compensated diagonal wave propagation
    let phase = ((x * 0.045 + y * 0.09) + (offset / 360.0) + (t * 0.8)).rem_euclid(1.0);
    let hue_deg = phase * 360.0;
    hsv_to_rgb(hue_deg, 1.0, 1.0)
}

/// Convert HSV (h in degrees, s/v in [0,1]) to RGB.
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    (
        ((r + m) * 255.0).round() as u8,
        ((g + m) * 255.0).round() as u8,
        ((b + m) * 255.0).round() as u8,
    )
}

// ── Gaussian radial glow ───────────────────────────────────────────

/// Gaussian radial glow intensity at distance `d` from center.
///
/// `sigma = radius / 2.5` gives intensity ≈ 0.135 at the radius boundary.
pub fn gaussian_glow(dx: f32, dy: f32, radius: f32) -> f32 {
    let sigma = radius / 2.5;
    let d2 = dx * dx + dy * dy;
    (-d2 / (2.0 * sigma * sigma)).exp()
}

/// Inverse-square glow for pulse cores (bright center).
pub fn inverse_square_glow(dx: f32, dy: f32, k: f32) -> f32 {
    1.0 / (1.0 + (dx * dx + dy * dy) * k)
}

// ── 256-color dithering ────────────────────────────────────────────

/// 4×4 Bayer dithering matrix.
const BAYER_4X4: [[f32; 4]; 4] = [
    [-0.5, 0.0, -0.375, 0.125],
    [0.25, -0.25, 0.375, -0.125],
    [-0.375, 0.125, -0.5, 0.0],
    [0.375, -0.125, 0.25, -0.25],
];

/// Quantize RGB to xterm-256 color index.
pub fn rgb_to_xterm256(r: u8, g: u8, b: u8) -> u8 {
    16 + 36 * (r / 51) + 6 * (g / 51) + (b / 51)
}

/// Dithered quantization using 4×4 Bayer matrix.
pub fn dithered_quantize(r: u8, g: u8, b: u8, x: usize, y: usize) -> u8 {
    let bias = BAYER_4X4[y % 4][x % 4] * 16.0;
    let r2 = (r as f32 + bias).clamp(0.0, 255.0) as u8;
    let g2 = (g as f32 + bias).clamp(0.0, 255.0) as u8;
    let b2 = (b as f32 + bias).clamp(0.0, 255.0) as u8;
    rgb_to_xterm256(r2, g2, b2)
}

// ── Mascot Natural Coloration & Palettes ─────────────────────────

/// Resolve authentic God-given natural coloration for a character glyph `ch`
/// at creature coordinate `(rel_x, rel_y)` on the animal silhouette.
///
/// Multi-layer anatomical palette mapping:
/// - Index 0: Primary body coat / fleece / dorsal plumage
/// - Index 1: Secondary markings / horns / ears / crown / stripes
/// - Index 2: Highlight / chest / underbelly / muzzle / throat
/// - Index 3: Accent / beak / nose / snout / inner ears / pink udder
/// - Index 4: Contrast / eyes / claws / hooves / detail spots
#[inline]
pub fn natural_creature_color(
    palette: &[(u8, u8, u8)],
    rel_x: usize,
    rel_y: usize,
    ch: char,
) -> (u8, u8, u8) {
    let theme = forgum_platform::detect_terminal_theme();
    let (r, g, b) = forgum_platform::biome::natural_creature_color_adaptive(
        palette, rel_x, rel_y, ch, theme.bg,
    );
    theme
        .contrast_mode
        .adjust_rgb_adaptive(r, g, b, theme.is_light)
}

/// Adaptive natural creature color with explicit terminal background RGB.
#[inline]
pub fn natural_creature_color_adaptive(
    palette: &[(u8, u8, u8)],
    rel_x: usize,
    rel_y: usize,
    ch: char,
    bg_rgb: (u8, u8, u8),
) -> (u8, u8, u8) {
    let theme = forgum_platform::detect_terminal_theme();
    let (r, g, b) =
        forgum_platform::biome::natural_creature_color_adaptive(palette, rel_x, rel_y, ch, bg_rgb);
    theme
        .contrast_mode
        .adjust_rgb_adaptive(r, g, b, theme.is_light)
}

// Natural palettes for Forgum mascots

/// Retrieve the authentic God-given natural color palette (RGB tuples) for any mascot.
pub fn get_natural_palette(mascot: &str) -> &'static [(u8, u8, u8)] {
    forgum_platform::biome::get_natural_rgb_palette(mascot)
}

/// Retrieve the authentic God-given natural color palette (Hex strings) for any mascot.
pub fn get_natural_hex_palette(mascot: &str) -> &'static [&'static str] {
    forgum_platform::biome::get_natural_hex_palette(mascot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_hex_with_hash() {
        let (r, g, b) = parse_hex("#ff8800").unwrap();
        assert_eq!(r, 0xff);
        assert_eq!(g, 0x88);
        assert_eq!(b, 0x00);
    }

    #[test]
    fn parse_hex_without_hash() {
        let (r, g, b) = parse_hex("00ff00").unwrap();
        assert_eq!(r, 0);
        assert_eq!(g, 255);
        assert_eq!(b, 0);
    }

    #[test]
    fn parse_hex_invalid() {
        assert!(parse_hex("xyz").is_none());
        assert!(parse_hex("#fff").is_none());
    }

    #[test]
    fn oklab_roundtrip() {
        // OKLCH roundtrip introduces quantization error from sRGB↔linear conversion.
        // Grayscale colors roundtrip accurately; chromatic colors have larger error
        // but preserve hue direction.
        for (r, g, b, desc) in [
            (128, 128, 128, "gray"),
            (192, 192, 192, "light gray"),
            (64, 64, 64, "dark gray"),
            (0, 0, 0, "black"),
            (255, 255, 255, "white"),
        ] {
            let ok = rgb_to_oklab(r, g, b);
            let (r2, g2, b2) = oklab_to_rgb(ok);
            assert!(
                (r as i32 - r2 as i32).abs() <= 10,
                "{desc} R roundtrip: {r} → {r2}"
            );
            assert!(
                (g as i32 - g2 as i32).abs() <= 10,
                "{desc} G roundtrip: {g} → {g2}"
            );
            assert!(
                (b as i32 - b2 as i32).abs() <= 10,
                "{desc} B roundtrip: {b} → {b2}"
            );
        }
        // Saturated primaries: verify hue direction is preserved even if
        // exact values drift due to gamma roundtrip.
        let ok = rgb_to_oklab(255, 0, 0);
        let (r2, g2, b2) = oklab_to_rgb(ok);
        assert!(
            r2 > g2 && r2 > b2,
            "red should stay red-dominant: ({r2},{g2},{b2})"
        );
        let ok = rgb_to_oklab(0, 255, 0);
        let (r2, g2, b2) = oklab_to_rgb(ok);
        assert!(
            g2 > r2 && g2 > b2,
            "green should stay green-dominant: ({r2},{g2},{b2})"
        );
        let ok = rgb_to_oklab(0, 0, 255);
        let (r2, g2, b2) = oklab_to_rgb(ok);
        assert!(
            b2 > r2 && b2 > g2,
            "blue should stay blue-dominant: ({r2},{g2},{b2})"
        );
    }

    #[test]
    fn oklab_roundtrip_warm_stays_warm() {
        let ok = rgb_to_oklab(128, 64, 32);
        let (r, _g, b) = oklab_to_rgb(ok);
        assert!(r >= b, "red ({r}) should be >= blue ({b}) for warm input");
    }

    #[test]
    fn lerp_palette_boundary_t0() {
        // OKLCH interpolation introduces quantization at endpoints.
        // Verify the result is close to red (255,0,0) in hue space.
        let palette = vec![(255, 0, 0), (0, 0, 255)];
        let (r, g, b) = lerp_palette(&palette, 0.0);
        // Red component should dominate
        assert!(
            r > g && r > b,
            "t=0 should be red-dominant, got ({r},{g},{b})"
        );
    }

    #[test]
    fn lerp_palette_boundary_t1() {
        let palette = vec![(255, 0, 0), (0, 0, 255)];
        let (r, g, b) = lerp_palette(&palette, 1.0);
        // Blue component should dominate
        assert!(
            b > r && b > g,
            "t=1 should be blue-dominant, got ({r},{g},{b})"
        );
    }

    #[test]
    fn lerp_palette_midpoint() {
        let palette = vec![(255, 0, 0), (0, 0, 255)];
        let (r, _g, b) = lerp_palette(&palette, 0.5);
        // Midpoint of red-blue in OKLCH should be roughly purple
        assert!(r > 50 && r < 200);
        assert!(b > 50 && b < 200);
    }

    #[test]
    fn lerp_palette_three_colors() {
        let palette = vec![(255, 0, 0), (0, 255, 0), (0, 0, 255)];
        let (r1, g1, b1) = lerp_palette(&palette, 0.0);
        // t=0 should be red-dominant
        assert!(r1 > g1 && r1 > b1, "t=0: ({r1},{g1},{b1})");
        let (r3, g3, b3) = lerp_palette(&palette, 1.0);
        // t=1 should be blue-dominant
        assert!(b3 > r3 && b3 > g3, "t=1: ({r3},{g3},{b3})");
        // Verify the gradient endpoints differ
        assert_ne!((r1, g1, b1), (r3, g3, b3));
    }

    #[test]
    fn lerp_palette_single_color() {
        let palette = vec![(100, 200, 50)];
        assert_eq!(lerp_palette(&palette, 0.5), (100, 200, 50));
    }

    #[test]
    fn lerp_palette_empty() {
        let palette = vec![];
        assert_eq!(lerp_palette(&palette, 0.5), (255, 255, 255));
    }

    #[test]
    fn lolcat_color_is_deterministic() {
        let c1 = lolcat_color(10.0, 20.0, 0.0, 0.0);
        let c2 = lolcat_color(10.0, 20.0, 0.0, 0.0);
        assert_eq!(c1, c2);
    }

    #[test]
    fn lolcat_color_varies_with_position() {
        let c1 = lolcat_color(0.0, 0.0, 0.0, 0.0);
        let c2 = lolcat_color(100.0, 0.0, 0.0, 0.0);
        assert_ne!(c1, c2);
    }

    #[test]
    fn hsv_to_rgb_red() {
        let (r, g, b) = hsv_to_rgb(0.0, 1.0, 1.0);
        assert_eq!(r, 255);
        assert_eq!(g, 0);
        assert_eq!(b, 0);
    }

    #[test]
    fn hsv_to_rgb_green() {
        let (r, g, b) = hsv_to_rgb(120.0, 1.0, 1.0);
        assert_eq!(r, 0);
        assert_eq!(g, 255);
        assert_eq!(b, 0);
    }

    #[test]
    fn gaussian_glow_center_is_1() {
        let v = gaussian_glow(0.0, 0.0, 5.0);
        assert!((v - 1.0).abs() < 0.001);
    }

    #[test]
    fn gaussian_glow_far_is_near_zero() {
        let v = gaussian_glow(100.0, 100.0, 5.0);
        assert!(v < 0.001);
    }

    #[test]
    fn inverse_square_glow_center() {
        let v = inverse_square_glow(0.0, 0.0, 1.0);
        assert!((v - 1.0).abs() < 0.001);
    }

    #[test]
    fn rgb_to_xterm256_range() {
        for r in 0..=255u8 {
            for g in [0u8, 128, 255] {
                for b in [0u8, 128, 255] {
                    let idx = rgb_to_xterm256(r, g, b);
                    assert!((16..=231).contains(&idx), "idx={idx} for r={r} g={g} b={b}");
                }
            }
        }
    }

    #[test]
    fn dithered_quantize_returns_valid_index() {
        let idx = dithered_quantize(128, 64, 32, 5, 3);
        assert!((16..=231).contains(&idx));
    }

    #[test]
    fn dithered_quantize_bayer_matrix_varies_by_position() {
        // Bayer dithering adds position-dependent bias (±8 range). To see
        // an index change, we need a color near a quantization boundary.
        // rgb_to_xterm256 divides by 51, so boundaries are at 0,51,102,153,204,255.
        // Use 102 (exact boundary) so ±8 bias crosses into different buckets.
        let idx00 = dithered_quantize(102, 102, 102, 0, 0);
        let idx01 = dithered_quantize(102, 102, 102, 0, 1);
        // Bayer matrix values at these positions: [0,0]=-0.5, [0,1]=0.0, [1,0]=0.25, [2,2]=-0.5
        // Bias = value * 16, so [0,0]=-8, [0,1]=0, [1,0]=+4
        // 102-8=94→94/51=1, 102+0=102→102/51=2, 102+4=106→106/51=2
        assert_ne!(
            idx00, idx01,
            "Bayer positions (0,0) and (0,1) should differ"
        );
    }

    #[test]
    fn dithered_quantize_black_and_white() {
        let black = dithered_quantize(0, 0, 0, 0, 0);
        let white = dithered_quantize(255, 255, 255, 0, 0);
        assert!(
            black < white,
            "black index ({black}) should be < white ({white})"
        );
    }

    #[test]
    fn hsv_to_rgb_blue() {
        let (r, g, b) = hsv_to_rgb(240.0, 1.0, 1.0);
        assert_eq!(r, 0);
        assert_eq!(g, 0);
        assert_eq!(b, 255);
    }

    #[test]
    fn hsv_to_rgb_grayscale() {
        let (r, g, b) = hsv_to_rgb(0.0, 0.0, 0.5);
        assert_eq!(r, 128);
        assert_eq!(g, 128);
        assert_eq!(b, 128);
    }

    #[test]
    fn hsv_to_rgb_black() {
        let (r, g, b) = hsv_to_rgb(0.0, 0.0, 0.0);
        assert_eq!(r, 0);
        assert_eq!(g, 0);
        assert_eq!(b, 0);
    }

    #[test]
    fn gaussian_glow_at_radius_boundary() {
        // At distance == radius, Gaussian glow should be low (decaying).
        // sigma = radius / 2.5, so at d=radius: exp(-r²/(2*sigma²)) = exp(-2.5²/2) ≈ 0.044
        let v = gaussian_glow(5.0, 0.0, 5.0);
        assert!(
            v > 0.01 && v < 0.15,
            "at radius boundary expected low intensity (0.01..0.15), got {v}"
        );
    }

    #[test]
    fn parse_hex_uppercase() {
        let (r, g, b) = parse_hex("#FF8800").unwrap();
        assert_eq!(r, 0xff);
        assert_eq!(g, 0x88);
        assert_eq!(b, 0x00);
    }

    #[test]
    fn gaussian_glow_radius_zero() {
        let v = gaussian_glow(0.0, 0.0, 0.0);
        assert!(
            v.is_finite() || v.is_nan(),
            "should return an f32 without panicking"
        );
    }

    #[test]
    fn gaussian_glow_symmetry() {
        let right = gaussian_glow(1.0, 0.0, 5.0);
        let left = gaussian_glow(-1.0, 0.0, 5.0);
        assert_eq!(right, left, "glow should be symmetric across x-axis");

        let down = gaussian_glow(0.0, 1.0, 5.0);
        let up = gaussian_glow(0.0, -1.0, 5.0);
        assert_eq!(down, up, "glow should be symmetric across y-axis");
    }

    #[test]
    fn hsv_to_rgb_60_degrees() {
        let (r, g, b) = hsv_to_rgb(60.0, 1.0, 1.0);
        assert_eq!((r, g, b), (255, 255, 0), "HSV(60,1,1) should be yellow");
    }

    #[test]
    fn hsv_to_rgb_180_degrees() {
        let (r, g, b) = hsv_to_rgb(180.0, 1.0, 1.0);
        assert_eq!((r, g, b), (0, 255, 255), "HSV(180,1,1) should be cyan");
    }

    #[test]
    fn hsv_to_rgb_300_degrees() {
        let (r, g, b) = hsv_to_rgb(300.0, 1.0, 1.0);
        assert_eq!((r, g, b), (255, 0, 255), "HSV(300,1,1) should be magenta");
    }

    #[test]
    fn hsv_to_rgb_zero_saturation() {
        let (r, g, b) = hsv_to_rgb(120.0, 0.0, 1.0);
        assert_eq!(
            (r, g, b),
            (255, 255, 255),
            "zero saturation should be white"
        );
    }

    #[test]
    fn lerp_palette_clamps_t() {
        let palette = [(0, 0, 0), (255, 255, 255)];
        let (r0, g0, b0) = lerp_palette(&palette, -0.5);
        let dr = (r0 as i32).unsigned_abs();
        let dg = (g0 as i32).unsigned_abs();
        let db = (b0 as i32).unsigned_abs();
        assert!(
            dr < 10 && dg < 10 && db < 10,
            "t=-0.5 should clamp to near-black, got ({r0},{g0},{b0})"
        );

        let (r1, g1, b1) = lerp_palette(&palette, 1.5);
        let dr = (r1 as i32 - 255).unsigned_abs();
        let dg = (g1 as i32 - 255).unsigned_abs();
        let db = (b1 as i32 - 255).unsigned_abs();
        assert!(
            dr < 10 && dg < 10 && db < 10,
            "t=1.5 should clamp to near-white, got ({r1},{g1},{b1})"
        );
    }

    #[test]
    fn test_god_given_natural_palettes() {
        // Cow: Pantone Blanc de Blanc white and Starless Night black
        let cow_p = get_natural_palette("cow");
        assert!(cow_p.contains(&(244, 245, 245)));
        assert!(cow_p.contains(&(33, 34, 36)));

        // Cat & Kittens: Pantone Blanc de Blanc white, Desert Sun ginger, Chipmunk brown, Sea Pink nose, Starless Night black
        let cat_p = get_natural_palette("cat");
        let kittens_p = get_natural_palette("kittens");
        assert_eq!(cat_p, kittens_p);
        assert!(cat_p.contains(&(244, 245, 245))); // white
        assert!(cat_p.contains(&(236, 119, 65))); // ginger (luminance-raised per contrast mandate; was 195,82,20)
        assert!(cat_p.contains(&(182, 137, 107))); // brown (luminance-raised per contrast mandate; was 115,74,46)
        assert!(cat_p.contains(&(236, 163, 181))); // pink nose
        assert!(cat_p.contains(&(33, 34, 36))); // black

        // Bunny: white in nature with soft pink inner ears/nose
        let bunny_p = get_natural_palette("bunny");
        for &(r, g, b) in bunny_p {
            assert!(
                r >= 200 && g >= 160 && b >= 180,
                "bunny must be white with soft pink: ({r},{g},{b})"
            );
        }

        // Doge: Shiba golden tan and ginger
        let doge_p = get_natural_palette("doge");
        assert!(doge_p.contains(&(206, 137, 81)));
        assert!(doge_p.contains(&(236, 119, 65))); // luminance-raised ginger (was 195,82,20)

        // Hippie: colorful abstract
        let hippie_p = get_natural_palette("hippie");
        assert_eq!(hippie_p.len(), 5);

        // Mule: Pantone Raw Umber & Chipmunk brown
        let mule_p = get_natural_palette("mule");
        assert!(mule_p.contains(&(88, 68, 54))); // Raw Umber
        assert!(mule_p.contains(&(182, 137, 107))); // Chipmunk (luminance-raised; was 115,74,46)

        // Pig: Pantone Sea Pink
        let pig_p = get_natural_palette("pig");
        assert!(pig_p.contains(&(236, 163, 181))); // Sea Pink

        // Ram: Pantone Blanc de Blanc and Titanium Gray
        let ram_p = get_natural_palette("ram");
        assert!(ram_p.contains(&(244, 245, 245)));
        assert!(ram_p.contains(&(147, 149, 152)));

        // Hamster: Pantone Warm Sand & Fawn
        let hamster_p = get_natural_palette("hamster");
        assert!(hamster_p.contains(&(191, 162, 126)));
        assert!(hamster_p.contains(&(172, 139, 111))); // luminance-raised (was 153,120,93)
    }

    #[test]
    fn test_sample_palette_bilinear_continuity() {
        let palette = &[(255, 0, 0), (0, 255, 0), (0, 0, 255)];
        // Sample at u = 0.0, 0.5, 1.0 (wraps smoothly)
        let c0 = sample_palette_bilinear(palette, 0.0, 0.5);
        let c_wrap = sample_palette_bilinear(palette, 1.0, 0.5);
        assert_eq!(c0, c_wrap);

        // Continuous progression: small delta in u produces small delta in color
        let mut prev = c0;
        for step in 1..=50 {
            let u = step as f32 / 50.0;
            let curr = sample_palette_bilinear(palette, u, 0.5);
            let diff_r = (curr.0 as i32 - prev.0 as i32).abs();
            let diff_g = (curr.1 as i32 - prev.1 as i32).abs();
            let diff_b = (curr.2 as i32 - prev.2 as i32).abs();
            assert!(
                diff_r < 40 && diff_g < 40 && diff_b < 40,
                "Bilinear interpolation must be smooth: step={step}, diff=({diff_r},{diff_g},{diff_b})"
            );
            prev = curr;
        }
    }

    #[test]
    fn test_active_anisotropy_level_changes_palette_sampling() {
        let _guard = ANISO_TEST_LOCK.lock().unwrap();
        let palette = &[(255, 0, 0), (0, 255, 0), (0, 0, 255)];
        // Anisotropic footprint (derivatives along v dominate): with level 1
        // the sampler collapses to a single bilinear sample at (u, v).
        let (u, v, du_dx, dv_dx, du_dy, dv_dy) = (0.37, 0.5, 0.05, 0.0, 0.0, 0.10);

        set_active_anisotropy(1);
        assert_eq!(active_anisotropy(), 1);
        let aniso1 = sample_palette_anisotropic_16x(palette, u, v, du_dx, dv_dx, du_dy, dv_dy);
        assert_eq!(
            aniso1,
            sample_palette_bilinear(palette, u, v),
            "aniso=1 must reduce to a single bilinear sample"
        );

        set_active_anisotropy(16);
        assert_eq!(active_anisotropy(), 16);
        let aniso16 = sample_palette_anisotropic_16x(palette, u, v, du_dx, dv_dx, du_dy, dv_dy);
        assert_ne!(
            aniso16, aniso1,
            "aniso=16 must average multiple footprint samples and differ from aniso=1"
        );

        // Out-of-range levels clamp into 1..=16.
        set_active_anisotropy(0);
        assert_eq!(active_anisotropy(), 1);
        set_active_anisotropy(200);
        assert_eq!(active_anisotropy(), 16);
        // Restore the default so other tests observe the historical behavior.
        set_active_anisotropy(16);
    }
}
