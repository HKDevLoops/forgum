//! Terminal theme, color scheme, and background detection.
//!
//! Introspects active terminal emulator configuration files (Windows Terminal,
//! WezTerm, Alacritty, Kitty, Ghostty, Foot), environment variables (`COLORFGBG`),
//! and operating system appearance preferences to determine the terminal's
//! background color and contrast profile.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Background contrast profile for terminal transparency and acrylic glass compensation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ContrastMode {
    /// Default standard terminal palette fidelity.
    #[default]
    Standard,
    /// Transparency compensation: elevated minimum luminance floor, boosted chromatic saturation,
    /// and bold foreground styling to prevent wash-out against liquid glass / acrylic / blurred desktop wallpapers.
    AcrylicGlass,
    /// Maximum visibility floor and high-contrast bold strokes for low opacity & direct glare.
    HighContrast,
    /// Ultra-rich chromatic saturation boost for vibrant neon and punchy mascot highlights.
    Vibrant,
}

pub type BackgroundPreset = ContrastMode;
pub type ContrastProfile = ContrastMode;

impl ContrastMode {
    pub const ALL: [ContrastMode; 4] = [
        ContrastMode::Standard,
        ContrastMode::AcrylicGlass,
        ContrastMode::HighContrast,
        ContrastMode::Vibrant,
    ];

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            ContrastMode::Standard => "standard",
            ContrastMode::AcrylicGlass => "acrylic_glass",
            ContrastMode::HighContrast => "high_contrast",
            ContrastMode::Vibrant => "vibrant",
        }
    }

    #[must_use]
    pub fn display_name(self) -> &'static str {
        match self {
            ContrastMode::Standard => "Standard",
            ContrastMode::AcrylicGlass => "Acrylic Glass (Transparency)",
            ContrastMode::HighContrast => "High Contrast",
            ContrastMode::Vibrant => "Vibrant",
        }
    }

    #[must_use]
    pub fn description(self) -> &'static str {
        match self {
            ContrastMode::Standard => "Standard terminal colors (default)",
            ContrastMode::AcrylicGlass => {
                "Transparency compensation (elevated luminance & saturation for acrylic/glass)"
            }
            ContrastMode::HighContrast => {
                "Maximum contrast floor and bold strokes for low opacity & direct glare"
            }
            ContrastMode::Vibrant => "Deep saturation and elevated chromatic intensity",
        }
    }

    #[must_use]
    pub fn from_str_loose(s: &str) -> Self {
        let cleaned = s.to_lowercase().replace(['-', '_', ' '], "");
        match cleaned.as_str() {
            "acrylicglass" | "acrylic" | "glass" | "transparency" | "transparent" => {
                ContrastMode::AcrylicGlass
            }
            "highcontrast" | "high" | "contrast" | "hc" => ContrastMode::HighContrast,
            "vibrant" | "vivid" | "saturated" | "punchy" => ContrastMode::Vibrant,
            _ => ContrastMode::Standard,
        }
    }

    #[must_use]
    pub fn min_luminance_floor(self) -> f32 {
        match self {
            ContrastMode::Standard => 70.0,
            ContrastMode::AcrylicGlass => 120.0,
            ContrastMode::HighContrast => 165.0,
            ContrastMode::Vibrant => 105.0,
        }
    }

    #[must_use]
    pub fn saturation_factor(self) -> f32 {
        match self {
            ContrastMode::Standard => 1.0,
            ContrastMode::AcrylicGlass => 1.4,
            ContrastMode::HighContrast => 1.15,
            ContrastMode::Vibrant => 1.6,
        }
    }

    #[must_use]
    pub fn requires_bold(self) -> bool {
        matches!(
            self,
            ContrastMode::AcrylicGlass | ContrastMode::HighContrast
        )
    }

    /// Adjust an RGB color according to this contrast mode.
    #[must_use]
    pub fn adjust_rgb(self, r: u8, g: u8, b: u8) -> (u8, u8, u8) {
        match self {
            ContrastMode::Standard => (r, g, b),
            ContrastMode::AcrylicGlass => {
                let (r_sat, g_sat, b_sat) = boost_saturation(r, g, b, 1.4);
                elevate_luminance(r_sat, g_sat, b_sat, 120.0)
            }
            ContrastMode::HighContrast => {
                let (r_sat, g_sat, b_sat) = boost_saturation(r, g, b, 1.15);
                elevate_luminance(r_sat, g_sat, b_sat, 165.0)
            }
            ContrastMode::Vibrant => {
                let (r_sat, g_sat, b_sat) = boost_saturation(r, g, b, 1.6);
                elevate_luminance(r_sat, g_sat, b_sat, 105.0)
            }
        }
    }

    /// Adjust an RGB color according to this contrast mode with light terminal adaptation.
    #[must_use]
    pub fn adjust_rgb_adaptive(self, r: u8, g: u8, b: u8, is_light_bg: bool) -> (u8, u8, u8) {
        if !is_light_bg {
            return self.adjust_rgb(r, g, b);
        }
        match self {
            ContrastMode::Standard => (r, g, b),
            ContrastMode::AcrylicGlass => {
                let lum = 0.299 * (r as f32) + 0.587 * (g as f32) + 0.114 * (b as f32);
                if lum > 140.0 {
                    let scale = (140.0 / lum.max(1.0)).clamp(0.2, 0.95);
                    (
                        ((r as f32) * scale).round() as u8,
                        ((g as f32) * scale).round() as u8,
                        ((b as f32) * scale).round() as u8,
                    )
                } else {
                    (r, g, b)
                }
            }
            ContrastMode::HighContrast => {
                let lum = 0.299 * (r as f32) + 0.587 * (g as f32) + 0.114 * (b as f32);
                if lum > 100.0 {
                    let scale = (100.0 / lum.max(1.0)).clamp(0.1, 0.9);
                    (
                        ((r as f32) * scale).round() as u8,
                        ((g as f32) * scale).round() as u8,
                        ((b as f32) * scale).round() as u8,
                    )
                } else {
                    (r, g, b)
                }
            }
            ContrastMode::Vibrant => boost_saturation(r, g, b, 1.4),
        }
    }
}

/// Color Vision Deficiency (CVD) accessibility translation mode.
///
/// Implements accessible Daltonization and physiological LMS cone projection matrices
/// (Brettel-Viénot-Mollon 1997 / Machado et al. 2009 / Okabe-Ito 2008) to provide
/// clear, soothing, high-differentiation color translation for users with color vision deficiencies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ColorblindMode {
    /// Default: standard truecolor without alteration.
    #[default]
    None,
    /// Protanopia (Red-Blind / L-cone deficiency): Daltonized red->gold/blue shift for distinction.
    Protanopia,
    /// Deuteranopia (Green-Blind / M-cone deficiency): Daltonized green->blue/yellow shift for distinction.
    Deuteranopia,
    /// Tritanopia (Blue-Blind / S-cone deficiency): Daltonized blue/yellow->cyan/red-orange shift for distinction.
    Tritanopia,
    /// Achromatopsia / Monochromacy: High-contrast ITU-R BT.709 perceptual luminance grayscale.
    Achromatopsia,
    /// Protanopia Simulation: Physiological LMS simulation of red-cone blindness.
    ProtanopiaSim,
    /// Deuteranopia Simulation: Physiological LMS simulation of green-cone blindness.
    DeuteranopiaSim,
    /// Tritanopia Simulation: Physiological LMS simulation of blue-cone blindness.
    TritanopiaSim,
}

impl ColorblindMode {
    pub const ALL: [ColorblindMode; 8] = [
        ColorblindMode::None,
        ColorblindMode::Protanopia,
        ColorblindMode::Deuteranopia,
        ColorblindMode::Tritanopia,
        ColorblindMode::Achromatopsia,
        ColorblindMode::ProtanopiaSim,
        ColorblindMode::DeuteranopiaSim,
        ColorblindMode::TritanopiaSim,
    ];

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            ColorblindMode::None => "none",
            ColorblindMode::Protanopia => "protanopia",
            ColorblindMode::Deuteranopia => "deuteranopia",
            ColorblindMode::Tritanopia => "tritanopia",
            ColorblindMode::Achromatopsia => "achromatopsia",
            ColorblindMode::ProtanopiaSim => "protanopia_sim",
            ColorblindMode::DeuteranopiaSim => "deuteranopia_sim",
            ColorblindMode::TritanopiaSim => "tritanopia_sim",
        }
    }

    #[must_use]
    pub fn display_name(self) -> &'static str {
        match self {
            ColorblindMode::None => "Normal (None)",
            ColorblindMode::Protanopia => "Protanopia (Red-Blind)",
            ColorblindMode::Deuteranopia => "Deuteranopia (Green-Blind)",
            ColorblindMode::Tritanopia => "Tritanopia (Blue-Blind)",
            ColorblindMode::Achromatopsia => "Achromatopsia (Monochrome)",
            ColorblindMode::ProtanopiaSim => "Protanopia Sim (LMS)",
            ColorblindMode::DeuteranopiaSim => "Deuteranopia Sim (LMS)",
            ColorblindMode::TritanopiaSim => "Tritanopia Sim (LMS)",
        }
    }

    #[must_use]
    pub fn description(self) -> &'static str {
        match self {
            ColorblindMode::None => "Standard truecolor palette (unaltered)",
            ColorblindMode::Protanopia => {
                "Daltonized red-blind correction (shifts red to gold/blue)"
            }
            ColorblindMode::Deuteranopia => {
                "Daltonized green-blind correction (shifts green to yellow/blue)"
            }
            ColorblindMode::Tritanopia => {
                "Daltonized blue-blind correction (shifts blue/yellow to cyan/rust)"
            }
            ColorblindMode::Achromatopsia => "Rec. 709 high-contrast perceptual grayscale",
            ColorblindMode::ProtanopiaSim => "LMS physiological simulation of L-cone deficiency",
            ColorblindMode::DeuteranopiaSim => "LMS physiological simulation of M-cone deficiency",
            ColorblindMode::TritanopiaSim => "LMS physiological simulation of S-cone deficiency",
        }
    }

    #[must_use]
    pub fn from_str_loose(s: &str) -> Self {
        let cleaned = s.to_lowercase().replace(['-', '_', ' '], "");
        match cleaned.as_str() {
            "protanopia" | "protan" | "redblind" => ColorblindMode::Protanopia,
            "deuteranopia" | "deutan" | "greenblind" => ColorblindMode::Deuteranopia,
            "tritanopia" | "tritan" | "blueblind" => ColorblindMode::Tritanopia,
            "achromatopsia" | "grayscale" | "monochrome" | "mono" | "achromat" => {
                ColorblindMode::Achromatopsia
            }
            "protanopiasim" | "protansim" | "protanlms" => ColorblindMode::ProtanopiaSim,
            "deuteranopiasim" | "deutansim" | "deutanlms" => ColorblindMode::DeuteranopiaSim,
            "tritanopiasim" | "tritansim" | "tritanlms" => ColorblindMode::TritanopiaSim,
            _ => ColorblindMode::None,
        }
    }

    #[must_use]
    pub fn adjust_rgb(self, r: u8, g: u8, b: u8) -> (u8, u8, u8) {
        apply_colorblind_transform(r, g, b, self)
    }
}

/// Apply Color Vision Deficiency (CVD) translation or simulation to an RGB triple.
#[must_use]
pub fn apply_colorblind_transform(r: u8, g: u8, b: u8, mode: ColorblindMode) -> (u8, u8, u8) {
    if mode == ColorblindMode::None {
        return (r, g, b);
    }

    let to_linear = |c: u8| -> f32 {
        let val = c as f32 / 255.0;
        if val <= 0.04045 {
            val / 12.92
        } else {
            ((val + 0.055) / 1.055).powf(2.4)
        }
    };

    let from_linear = |c: f32| -> u8 {
        let val = c.clamp(0.0, 1.0);
        let srgb = if val <= 0.0031308 {
            val * 12.92
        } else {
            1.055 * val.powf(1.0 / 2.4) - 0.055
        };
        (srgb * 255.0).round().clamp(0.0, 255.0) as u8
    };

    let lr = to_linear(r);
    let lg = to_linear(g);
    let lb = to_linear(b);

    match mode {
        ColorblindMode::None => (r, g, b),
        ColorblindMode::Achromatopsia => {
            // ITU-R BT.709 perceptual luminance weighting
            let lum = 0.2126 * lr + 0.7152 * lg + 0.0722 * lb;
            let val = from_linear(lum);
            (val, val, val)
        }
        ColorblindMode::ProtanopiaSim => {
            // Machado/Brettel LMS Protanopia simulation matrix
            let sim_r = 0.56667 * lr + 0.43333 * lg;
            let sim_g = 0.55833 * lr + 0.44167 * lg;
            let sim_b = 0.24167 * lg + 0.75833 * lb;
            (from_linear(sim_r), from_linear(sim_g), from_linear(sim_b))
        }
        ColorblindMode::DeuteranopiaSim => {
            // Machado/Brettel LMS Deuteranopia simulation matrix
            let sim_r = 0.625 * lr + 0.375 * lg;
            let sim_g = 0.70 * lr + 0.30 * lg;
            let sim_b = 0.30 * lg + 0.70 * lb;
            (from_linear(sim_r), from_linear(sim_g), from_linear(sim_b))
        }
        ColorblindMode::TritanopiaSim => {
            // Machado/Brettel LMS Tritanopia simulation matrix
            let sim_r = 0.95 * lr + 0.05 * lg;
            let sim_g = 0.43333 * lg + 0.56667 * lb;
            let sim_b = 0.475 * lg + 0.525 * lb;
            (from_linear(sim_r), from_linear(sim_g), from_linear(sim_b))
        }
        ColorblindMode::Protanopia => {
            // Daltonized Protanopia: shift lost red energy into green and blue channels
            let sim_r = 0.56667 * lr + 0.43333 * lg;
            let sim_g = 0.55833 * lr + 0.44167 * lg;
            let sim_b = 0.24167 * lg + 0.75833 * lb;
            let err_r = lr - sim_r;
            let err_g = lg - sim_g;
            let err_b = lb - sim_b;
            let out_r = lr;
            let out_g = lg + 0.7 * err_r + 1.0 * err_g;
            let out_b = lb + 0.7 * err_r + 1.0 * err_b;
            (from_linear(out_r), from_linear(out_g), from_linear(out_b))
        }
        ColorblindMode::Deuteranopia => {
            // Daltonized Deuteranopia: shift lost green energy into red and blue channels
            let sim_r = 0.625 * lr + 0.375 * lg;
            let sim_g = 0.70 * lr + 0.30 * lg;
            let sim_b = 0.30 * lg + 0.70 * lb;
            let err_r = lr - sim_r;
            let err_g = lg - sim_g;
            let err_b = lb - sim_b;
            let out_r = lr + 0.6 * err_g + 0.3 * err_r;
            let out_g = lg;
            let out_b = lb + 0.6 * err_g + 0.3 * err_b;
            (from_linear(out_r), from_linear(out_g), from_linear(out_b))
        }
        ColorblindMode::Tritanopia => {
            // Daltonized Tritanopia: shift lost blue energy into red and green channels
            let sim_r = 0.95 * lr + 0.05 * lg;
            let sim_g = 0.43333 * lg + 0.56667 * lb;
            let sim_b = 0.475 * lg + 0.525 * lb;
            let err_r = lr - sim_r;
            let err_g = lg - sim_g;
            let err_b = lb - sim_b;
            let out_r = lr + 0.6 * err_b + 0.2 * err_r;
            let out_g = lg + 0.4 * err_b + 0.2 * err_g;
            let out_b = lb;
            (from_linear(out_r), from_linear(out_g), from_linear(out_b))
        }
    }
}

/// Discovered terminal color scheme and background metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalTheme {
    /// Terminal background RGB.
    pub bg: (u8, u8, u8),
    /// Terminal foreground RGB.
    pub fg: (u8, u8, u8),
    /// Whether the background is considered light (luminance >= 128).
    pub is_light: bool,
    /// Background luminance (0 to 255).
    pub luminance: u8,
    /// Identified color scheme name or configuration source.
    pub name: String,
    /// Active background contrast mode.
    #[serde(default)]
    pub contrast_mode: ContrastMode,
}

impl Default for TerminalTheme {
    fn default() -> Self {
        Self {
            bg: (12, 12, 12),    // Standard terminal dark #0c0c0c
            fg: (204, 204, 204), // Standard light gray #cccccc
            is_light: false,
            luminance: 12,
            name: "Default Dark".to_string(),
            contrast_mode: ContrastMode::Standard,
        }
    }
}

impl TerminalTheme {
    /// Create a new theme record from background and foreground RGB values.
    #[must_use]
    pub fn new(bg: (u8, u8, u8), fg: (u8, u8, u8), name: impl Into<String>) -> Self {
        let lum = calculate_luminance(bg.0, bg.1, bg.2);
        Self {
            bg,
            fg,
            is_light: lum >= 128,
            luminance: lum,
            name: name.into(),
            contrast_mode: ContrastMode::Standard,
        }
    }

    /// Set background contrast mode.
    #[must_use]
    pub fn with_contrast_mode(mut self, mode: ContrastMode) -> Self {
        self.contrast_mode = mode;
        self
    }
}

/// Boost chromatic saturation of an RGB color by a multiplier factor (1.0 = unchanged).
#[must_use]
pub fn boost_saturation(r: u8, g: u8, b: u8, factor: f32) -> (u8, u8, u8) {
    if (factor - 1.0).abs() < 0.001 {
        return (r, g, b);
    }
    let gray = 0.299 * (r as f32) + 0.587 * (g as f32) + 0.114 * (b as f32);
    let r_out = gray + ((r as f32) - gray) * factor;
    let g_out = gray + ((g as f32) - gray) * factor;
    let b_out = gray + ((b as f32) - gray) * factor;
    (
        r_out.clamp(0.0, 255.0).round() as u8,
        g_out.clamp(0.0, 255.0).round() as u8,
        b_out.clamp(0.0, 255.0).round() as u8,
    )
}

/// Elevate minimum perceived luminance floor of an RGB color.
#[must_use]
pub fn elevate_luminance(r: u8, g: u8, b: u8, min_lum: f32) -> (u8, u8, u8) {
    let lum = 0.299 * (r as f32) + 0.587 * (g as f32) + 0.114 * (b as f32);
    if lum < min_lum {
        let boost = min_lum - lum;
        (
            ((r as f32) + boost).clamp(0.0, 255.0).round() as u8,
            ((g as f32) + boost).clamp(0.0, 255.0).round() as u8,
            ((b as f32) + boost).clamp(0.0, 255.0).round() as u8,
        )
    } else {
        (r, g, b)
    }
}

/// Enforce a minimum OKLab perceptual lightness floor (L >= min_lightness, e.g. 0.40)
/// on dark terminal themes so dark navy and deep blue scenery elements never wash out against dark backgrounds (VIS-003).
#[must_use]
pub fn elevate_oklab_lightness(r: u8, g: u8, b: u8, min_l: f32) -> (u8, u8, u8) {
    let r_lin = (r as f32 / 255.0).powf(2.2);
    let g_lin = (g as f32 / 255.0).powf(2.2);
    let b_lin = (b as f32 / 255.0).powf(2.2);

    let l = 0.4122214708 * r_lin + 0.5363325363 * g_lin + 0.0514459929 * b_lin;
    let m = 0.2119034982 * r_lin + 0.6806995451 * g_lin + 0.1073969566 * b_lin;
    let s = 0.0883024619 * r_lin + 0.2817188376 * g_lin + 0.6299787005 * b_lin;

    let l_ = l.cbrt();
    let m_ = m.cbrt();
    let s_ = s.cbrt();

    let cur_l = 0.2104542553 * l_ + 0.7936177850 * m_ - 0.0040720468 * s_;

    if cur_l < min_l && cur_l > 0.0001 {
        let scale = (min_l / cur_l).clamp(1.0, 4.0);
        let target_l_ = l_ * scale;
        let target_m_ = m_ * scale;
        let target_s_ = s_ * scale;

        let target_l = target_l_ * target_l_ * target_l_;
        let target_m = target_m_ * target_m_ * target_m_;
        let target_s = target_s_ * target_s_ * target_s_;

        let r_out = 4.0767439362 * target_l - 3.3077115913 * target_m + 0.2309699292 * target_s;
        let g_out = -1.2684380046 * target_l + 2.6097574011 * target_m - 0.3413193965 * target_s;
        let b_out = -0.0041960863 * target_l - 0.7034186147 * target_m + 1.7076147010 * target_s;

        (
            (r_out.max(0.0).powf(1.0 / 2.2) * 255.0)
                .clamp(0.0, 255.0)
                .round() as u8,
            (g_out.max(0.0).powf(1.0 / 2.2) * 255.0)
                .clamp(0.0, 255.0)
                .round() as u8,
            (b_out.max(0.0).powf(1.0 / 2.2) * 255.0)
                .clamp(0.0, 255.0)
                .round() as u8,
        )
    } else if cur_l <= 0.0001 {
        let val = (min_l.powf(2.2) * 255.0).clamp(0.0, 255.0).round() as u8;
        (val, val, val)
    } else {
        (r, g, b)
    }
}

/// Calculate perceived luminance (0-255) using standard Rec. 601 coefficients.
#[must_use]
pub fn calculate_luminance(r: u8, g: u8, b: u8) -> u8 {
    let lum = 0.299 * (r as f32) + 0.587 * (g as f32) + 0.114 * (b as f32);
    lum.round().clamp(0.0, 255.0) as u8
}

/// Parse a hex color string like `"#1E1E2E"`, `"1E1E2E"`, `"#fff"`, or `"fff"`.
#[must_use]
pub fn parse_hex_color(s: &str) -> Option<(u8, u8, u8)> {
    let s = s.trim().trim_start_matches('#');
    // The slicing below is byte-indexed: reject anything non-ASCII or
    // non-hex up front so a multi-byte char can never cause a
    // non-char-boundary panic (CWE-20, W-04).
    if !s.is_ascii() || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match s.len() {
        6 => {
            let r = u8::from_str_radix(&s[0..2], 16).ok()?;
            let g = u8::from_str_radix(&s[2..4], 16).ok()?;
            let b = u8::from_str_radix(&s[4..6], 16).ok()?;
            Some((r, g, b))
        }
        3 => {
            let r = u8::from_str_radix(&s[0..1], 16).ok()?;
            let g = u8::from_str_radix(&s[1..2], 16).ok()?;
            let b = u8::from_str_radix(&s[2..3], 16).ok()?;
            Some((r * 17, g * 17, b * 17))
        }
        8 => {
            // ARGB or RGBA hex (e.g. Windows Terminal #FF1E1E2E)
            let r = u8::from_str_radix(&s[2..4], 16).ok()?;
            let g = u8::from_str_radix(&s[4..6], 16).ok()?;
            let b = u8::from_str_radix(&s[6..8], 16).ok()?;
            Some((r, g, b))
        }
        _ => None,
    }
}

static CACHED_THEME: std::sync::OnceLock<TerminalTheme> = std::sync::OnceLock::new();
static ACTIVE_CONTRAST_MODE: std::sync::RwLock<Option<ContrastMode>> = std::sync::RwLock::new(None);
static ACTIVE_COLORBLIND_MODE: std::sync::RwLock<Option<ColorblindMode>> =
    std::sync::RwLock::new(None);

/// Set the globally active background contrast mode override.
pub fn set_active_contrast_mode(mode: ContrastMode) {
    if let Ok(mut lock) = ACTIVE_CONTRAST_MODE.write() {
        *lock = Some(mode);
    }
}

/// Retrieve the globally active background contrast mode override, if set.
#[must_use]
pub fn get_active_contrast_mode() -> Option<ContrastMode> {
    ACTIVE_CONTRAST_MODE.read().ok().and_then(|lock| *lock)
}

/// Set the globally active color vision deficiency (colorblind) mode override.
pub fn set_active_colorblind_mode(mode: ColorblindMode) {
    if let Ok(mut lock) = ACTIVE_COLORBLIND_MODE.write() {
        *lock = Some(mode);
    }
}

/// Retrieve the globally active color vision deficiency (colorblind) mode override, if set.
#[must_use]
pub fn get_active_colorblind_mode() -> Option<ColorblindMode> {
    ACTIVE_COLORBLIND_MODE.read().ok().and_then(|lock| *lock)
}

/// Detect the active terminal's theme by cascading across environment overrides,
/// terminal config files, `COLORFGBG`, and OS appearance preferences.
///
/// Cached on first access via `OnceLock` so hot rendering loops remain zero-allocation.
#[must_use]
pub fn detect_terminal_theme() -> TerminalTheme {
    let mut theme = CACHED_THEME
        .get_or_init(detect_terminal_theme_fresh)
        .clone();
    if let Some(cm) = get_active_contrast_mode() {
        theme.contrast_mode = cm;
    } else if let Ok(val) = std::env::var("FORGUM_CONTRAST_MODE") {
        theme.contrast_mode = ContrastMode::from_str_loose(&val);
    }
    theme
}

/// Force a fresh probe of terminal theme without consulting the cache.
#[must_use]
pub fn detect_terminal_theme_fresh() -> TerminalTheme {
    // 1. Explicit environment override
    if let Ok(val) = std::env::var("FORGUM_TERMINAL_BG") {
        if let Some(rgb) = parse_hex_color(&val) {
            let fg = if calculate_luminance(rgb.0, rgb.1, rgb.2) >= 128 {
                (20, 20, 20)
            } else {
                (230, 230, 230)
            };
            return TerminalTheme::new(rgb, fg, "Environment Override (FORGUM_TERMINAL_BG)");
        }
    }

    // 2. Terminal emulator configuration files
    if let Some(theme) = probe_terminal_config_files() {
        return theme;
    }

    // 3. COLORFGBG environment variable (e.g. "15;0" or "0;15")
    if let Ok(val) = std::env::var("COLORFGBG") {
        if let Some(theme) = parse_colorfgbg(&val) {
            return theme;
        }
    }

    // 4. Operating System Light/Dark mode
    if let Some(is_light) = detect_os_light_mode() {
        if is_light {
            return TerminalTheme::new(
                (255, 255, 255),
                (30, 30, 30),
                "OS Light Theme (System Default)",
            );
        } else {
            return TerminalTheme::new(
                (12, 12, 12),
                (220, 220, 220),
                "OS Dark Theme (System Default)",
            );
        }
    }

    // 5. Canonical fallback
    TerminalTheme::default()
}

/// Inspect the configuration files of common terminal emulators.
fn probe_terminal_config_files() -> Option<TerminalTheme> {
    // Windows Terminal
    if let Some(theme) = probe_windows_terminal_settings() {
        return Some(theme);
    }

    // WezTerm
    if let Some(theme) = probe_wezterm_config() {
        return Some(theme);
    }

    // Alacritty
    if let Some(theme) = probe_alacritty_config() {
        return Some(theme);
    }

    // Kitty
    if let Some(theme) = probe_kitty_config() {
        return Some(theme);
    }

    // Ghostty
    if let Some(theme) = probe_ghostty_config() {
        return Some(theme);
    }

    // Foot
    if let Some(theme) = probe_foot_config() {
        return Some(theme);
    }

    None
}

/// Parse Windows Terminal `settings.json` to extract active color scheme colors.
fn probe_windows_terminal_settings() -> Option<TerminalTheme> {
    let local_app_data = std::env::var_os("LOCALAPPDATA")?;
    let local_path = PathBuf::from(local_app_data);

    let candidate_paths = [
        local_path
            .join(r"Packages\Microsoft.WindowsTerminal_8wekyb3d8bbwe\LocalState\settings.json"),
        local_path.join(
            r"Packages\Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe\LocalState\settings.json",
        ),
        local_path.join(r"Microsoft\Windows Terminal\settings.json"),
    ];

    for path in &candidate_paths {
        if !path.exists() {
            continue;
        }
        if let Ok(content) = std::fs::read_to_string(path) {
            if let Some(theme) = parse_windows_terminal_json(&content) {
                return Some(theme);
            }
        }
    }

    None
}

/// Lenient parser for Windows Terminal `settings.json` extracting background and scheme name.
fn parse_windows_terminal_json(json_text: &str) -> Option<TerminalTheme> {
    // Attempt standard JSON parse first
    let val: serde_json::Value = serde_json::from_str(json_text).ok()?;

    // Active profile target or defaults scheme
    let active_profile_id = std::env::var("WT_PROFILE_ID").ok();

    let mut target_scheme_name: Option<String> = None;

    if let Some(ref prof_id) = active_profile_id {
        if let Some(profiles) = val
            .get("profiles")
            .and_then(|p| p.get("list"))
            .and_then(|l| l.as_array())
        {
            for prof in profiles {
                if prof.get("guid").and_then(|g| g.as_str()) == Some(prof_id)
                    || prof.get("name").and_then(|n| n.as_str()) == Some(prof_id)
                {
                    if let Some(s) = prof.get("colorScheme").and_then(|c| c.as_str()) {
                        target_scheme_name = Some(s.to_string());
                        break;
                    }
                }
            }
        }
    }

    if target_scheme_name.is_none() {
        if let Some(s) = val
            .get("profiles")
            .and_then(|p| p.get("defaults"))
            .and_then(|d| d.get("colorScheme"))
            .and_then(|c| c.as_str())
        {
            target_scheme_name = Some(s.to_string());
        }
    }

    let scheme_name = target_scheme_name.unwrap_or_else(|| "Campbell".to_string());

    // Search custom schemes array in settings.json
    if let Some(schemes) = val.get("schemes").and_then(|s| s.as_array()) {
        for scheme in schemes {
            if scheme.get("name").and_then(|n| n.as_str()) == Some(&scheme_name) {
                let bg_hex = scheme.get("background").and_then(|b| b.as_str())?;
                let fg_hex = scheme
                    .get("foreground")
                    .and_then(|f| f.as_str())
                    .unwrap_or("#CCCCCC");

                let bg = parse_hex_color(bg_hex)?;
                let fg = parse_hex_color(fg_hex).unwrap_or((204, 204, 204));
                return Some(TerminalTheme::new(
                    bg,
                    fg,
                    format!("Windows Terminal ({scheme_name})"),
                ));
            }
        }
    }

    // Match built-in Windows Terminal standard palettes
    match scheme_name.as_str() {
        "Campbell" => Some(TerminalTheme::new(
            (12, 12, 12),
            (204, 204, 204),
            "Windows Terminal (Campbell)",
        )),
        "Campbell Powershell" => Some(TerminalTheme::new(
            (1, 36, 86),
            (204, 204, 204),
            "Windows Terminal (Campbell Powershell)",
        )),
        "One Half Dark" => Some(TerminalTheme::new(
            (40, 44, 52),
            (220, 223, 228),
            "Windows Terminal (One Half Dark)",
        )),
        "One Half Light" => Some(TerminalTheme::new(
            (250, 250, 250),
            (56, 58, 66),
            "Windows Terminal (One Half Light)",
        )),
        "Solarized Dark" => Some(TerminalTheme::new(
            (0, 43, 54),
            (131, 148, 150),
            "Windows Terminal (Solarized Dark)",
        )),
        "Solarized Light" => Some(TerminalTheme::new(
            (253, 246, 227),
            (101, 123, 131),
            "Windows Terminal (Solarized Light)",
        )),
        "Tango Dark" => Some(TerminalTheme::new(
            (0, 0, 0),
            (211, 215, 207),
            "Windows Terminal (Tango Dark)",
        )),
        "Tango Light" => Some(TerminalTheme::new(
            (255, 255, 255),
            (85, 87, 83),
            "Windows Terminal (Tango Light)",
        )),
        "Vintage" => Some(TerminalTheme::new(
            (0, 0, 0),
            (192, 192, 192),
            "Windows Terminal (Vintage)",
        )),
        _ => None,
    }
}

/// Inspect WezTerm configuration (`wezterm.lua`).
fn probe_wezterm_config() -> Option<TerminalTheme> {
    let mut candidates = Vec::new();
    if let Some(home) = home_dir() {
        candidates.push(home.join(".config").join("wezterm").join("wezterm.lua"));
        candidates.push(home.join(".wezterm.lua"));
    }

    for path in candidates {
        if !path.exists() {
            continue;
        }
        if let Ok(content) = std::fs::read_to_string(&path) {
            // Check for explicit background hex
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.contains("background") && trimmed.contains('#') {
                    if let Some(hex) = extract_hex_from_line(trimmed) {
                        return Some(TerminalTheme::new(
                            hex,
                            (220, 220, 220),
                            "WezTerm (Custom Background)",
                        ));
                    }
                }
            }
        }
    }
    None
}

/// Inspect Alacritty configuration (`alacritty.toml` or `alacritty.yml`).
fn probe_alacritty_config() -> Option<TerminalTheme> {
    let mut candidates = Vec::new();
    if let Some(home) = home_dir() {
        candidates.push(
            home.join(".config")
                .join("alacritty")
                .join("alacritty.toml"),
        );
        candidates.push(home.join(".config").join("alacritty").join("alacritty.yml"));
        candidates.push(home.join(".alacritty.toml"));
    }
    if let Ok(app_data) = std::env::var("APPDATA") {
        candidates.push(
            PathBuf::from(app_data)
                .join("alacritty")
                .join("alacritty.toml"),
        );
    }

    for path in candidates {
        if !path.exists() {
            continue;
        }
        if let Ok(content) = std::fs::read_to_string(&path) {
            for line in content.lines() {
                let trimmed = line.trim();
                if (trimmed.starts_with("background =") || trimmed.starts_with("background:"))
                    && trimmed.contains('#')
                {
                    if let Some(hex) = extract_hex_from_line(trimmed) {
                        return Some(TerminalTheme::new(
                            hex,
                            (220, 220, 220),
                            "Alacritty (Configured Background)",
                        ));
                    }
                }
            }
        }
    }
    None
}

/// Inspect Kitty configuration (`kitty.conf` / `current-theme.conf`).
fn probe_kitty_config() -> Option<TerminalTheme> {
    let mut candidates = Vec::new();
    if let Some(home) = home_dir() {
        candidates.push(
            home.join(".config")
                .join("kitty")
                .join("current-theme.conf"),
        );
        candidates.push(home.join(".config").join("kitty").join("kitty.conf"));
    }

    for path in candidates {
        if !path.exists() {
            continue;
        }
        if let Ok(content) = std::fs::read_to_string(&path) {
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with("background") && trimmed.contains('#') {
                    if let Some(hex) = extract_hex_from_line(trimmed) {
                        return Some(TerminalTheme::new(
                            hex,
                            (220, 220, 220),
                            "Kitty (Configured Background)",
                        ));
                    }
                }
            }
        }
    }
    None
}

/// Inspect Ghostty configuration.
fn probe_ghostty_config() -> Option<TerminalTheme> {
    let mut candidates = Vec::new();
    if let Some(home) = home_dir() {
        candidates.push(home.join(".config").join("ghostty").join("config"));
    }
    if let Ok(app_data) = std::env::var("APPDATA") {
        candidates.push(PathBuf::from(app_data).join("ghostty").join("config"));
    }

    for path in candidates {
        if !path.exists() {
            continue;
        }
        if let Ok(content) = std::fs::read_to_string(&path) {
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with("background =") && trimmed.contains('#') {
                    if let Some(hex) = extract_hex_from_line(trimmed) {
                        return Some(TerminalTheme::new(
                            hex,
                            (220, 220, 220),
                            "Ghostty (Configured Background)",
                        ));
                    }
                }
            }
        }
    }
    None
}

/// Inspect Foot configuration (`foot.ini`).
fn probe_foot_config() -> Option<TerminalTheme> {
    if let Some(home) = home_dir() {
        let path = home.join(".config").join("foot").join("foot.ini");
        if path.exists() {
            if let Ok(content) = std::fs::read_to_string(&path) {
                let mut in_colors = false;
                for line in content.lines() {
                    let trimmed = line.trim();
                    if trimmed.starts_with('[') && trimmed.ends_with(']') {
                        in_colors = trimmed.eq_ignore_ascii_case("[colors]");
                        continue;
                    }
                    if in_colors && trimmed.starts_with("background=") {
                        let val = trimmed.trim_start_matches("background=").trim();
                        if let Some(hex) = parse_hex_color(val) {
                            return Some(TerminalTheme::new(
                                hex,
                                (220, 220, 220),
                                "Foot (Configured Background)",
                            ));
                        }
                    }
                }
            }
        }
    }
    None
}

/// Parse COLORFGBG environment variable (e.g. "15;0" or "0;15").
fn parse_colorfgbg(val: &str) -> Option<TerminalTheme> {
    let parts: Vec<&str> = val.split(';').map(|s| s.trim()).collect();
    if parts.len() >= 2 {
        let bg_idx: u32 = parts[parts.len() - 1].parse().ok()?;
        // Index 0-6, 8 = dark; Index 7, 15 = light
        let is_light = bg_idx == 7 || bg_idx == 15;
        if is_light {
            return Some(TerminalTheme::new(
                (255, 255, 255),
                (30, 30, 30),
                "COLORFGBG (Light)",
            ));
        } else {
            return Some(TerminalTheme::new(
                (16, 16, 16),
                (220, 220, 220),
                "COLORFGBG (Dark)",
            ));
        }
    }
    None
}

/// Detect OS Light/Dark mode preference without external command overhead.
fn detect_os_light_mode() -> Option<bool> {
    #[cfg(windows)]
    {
        // Query registry: HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme
        // 1 = Light mode, 0 = Dark mode
        if let Ok(status) = std::process::Command::new("reg")
            .args([
                "query",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
                "/v",
                "AppsUseLightTheme",
            ])
            .output()
        {
            let out = String::from_utf8_lossy(&status.stdout);
            for line in out.lines() {
                if line.contains("AppsUseLightTheme") {
                    if line.contains("0x1") {
                        return Some(true);
                    } else if line.contains("0x0") {
                        return Some(false);
                    }
                }
            }
        }
        None
    }

    #[cfg(target_os = "macos")]
    {
        if let Ok(status) = std::process::Command::new("defaults")
            .args(["read", "-g", "AppleInterfaceStyle"])
            .output()
        {
            let out = String::from_utf8_lossy(&status.stdout);
            if out.trim().eq_ignore_ascii_case("dark") {
                return Some(false);
            }
        }
        Some(true)
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    {
        None
    }
}

/// Helper to extract `#RRGGBB` or `#RGB` from a string line.
fn extract_hex_from_line(line: &str) -> Option<(u8, u8, u8)> {
    if let Some(pos) = line.find('#') {
        let candidate: String = line[pos..]
            .chars()
            .take_while(|c| c.is_ascii_hexdigit() || *c == '#')
            .collect();
        parse_hex_color(&candidate)
    } else {
        None
    }
}

/// Helper to get user home directory across platforms.
fn home_dir() -> Option<PathBuf> {
    if let Some(h) = std::env::var_os("USERPROFILE") {
        return Some(PathBuf::from(h));
    }
    if let Some(h) = std::env::var_os("HOME") {
        return Some(PathBuf::from(h));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_calculate_luminance() {
        assert_eq!(calculate_luminance(0, 0, 0), 0);
        assert_eq!(calculate_luminance(255, 255, 255), 255);
        // Pure green has highest weight (0.587 * 255 ~ 150)
        assert!(calculate_luminance(0, 255, 0) > calculate_luminance(255, 0, 0));
        assert!(calculate_luminance(255, 0, 0) > calculate_luminance(0, 0, 255));
    }

    #[test]
    fn test_parse_hex_color() {
        assert_eq!(parse_hex_color("#1E1E2E"), Some((30, 30, 46)));
        assert_eq!(parse_hex_color("ffffff"), Some((255, 255, 255)));
        assert_eq!(parse_hex_color("#000"), Some((0, 0, 0)));
        assert_eq!(parse_hex_color("#fff"), Some((255, 255, 255)));
        assert_eq!(parse_hex_color("#FF1E1E2E"), Some((30, 30, 46)));
        assert_eq!(parse_hex_color("invalid"), None);
        // W-04: byte-length 3/6/8 non-ASCII inputs must return None, never
        // panic on a non-char-boundary byte slice.
        assert_eq!(parse_hex_color("€"), None); // 3 bytes
        assert_eq!(parse_hex_color("aé€"), None); // 6 bytes
        assert_eq!(parse_hex_color("😀😀"), None); // 8 bytes
    }

    #[test]
    fn test_parse_colorfgbg() {
        let dark = parse_colorfgbg("15;0").expect("dark");
        assert!(!dark.is_light);
        let light = parse_colorfgbg("0;15").expect("light");
        assert!(light.is_light);
    }

    #[test]
    fn test_detect_terminal_theme_returns_valid_struct() {
        let theme = detect_terminal_theme();
        assert!(!theme.name.is_empty());
        if theme.is_light {
            assert!(theme.luminance >= 128);
        } else {
            assert!(theme.luminance < 128);
        }
    }

    #[test]
    fn test_contrast_mode_variants_and_parsing() {
        assert_eq!(
            ContrastMode::from_str_loose("standard"),
            ContrastMode::Standard
        );
        assert_eq!(
            ContrastMode::from_str_loose("acrylic_glass"),
            ContrastMode::AcrylicGlass
        );
        assert_eq!(
            ContrastMode::from_str_loose("acrylic"),
            ContrastMode::AcrylicGlass
        );
        assert_eq!(
            ContrastMode::from_str_loose("transparency"),
            ContrastMode::AcrylicGlass
        );
        assert_eq!(
            ContrastMode::from_str_loose("high_contrast"),
            ContrastMode::HighContrast
        );
        assert_eq!(
            ContrastMode::from_str_loose("vibrant"),
            ContrastMode::Vibrant
        );

        for mode in ContrastMode::ALL {
            assert!(!mode.as_str().is_empty());
            assert!(!mode.display_name().is_empty());
            assert!(!mode.description().is_empty());
        }
    }

    #[test]
    fn test_boost_saturation() {
        let original = (100, 150, 200);
        let boosted = boost_saturation(original.0, original.1, original.2, 1.5);
        // Distances from gray should increase
        let gray = (0.299 * 100.0 + 0.587 * 150.0 + 0.114 * 200.0) as i32;
        let orig_dist = (original.2 as i32 - gray).abs();
        let boost_dist = (boosted.2 as i32 - gray).abs();
        assert!(boost_dist >= orig_dist);

        // Saturation factor 1.0 is identity
        assert_eq!(boost_saturation(100, 150, 200, 1.0), (100, 150, 200));
    }

    #[test]
    fn test_elevate_luminance() {
        let dark_color = (20, 30, 20); // lum ~ 25
        let elevated = elevate_luminance(dark_color.0, dark_color.1, dark_color.2, 120.0);
        let lum = calculate_luminance(elevated.0, elevated.1, elevated.2);
        assert!(lum >= 118, "Expected lum >= 118, got {}", lum);

        let bright_color = (200, 220, 210);
        assert_eq!(
            elevate_luminance(bright_color.0, bright_color.1, bright_color.2, 120.0),
            bright_color
        );
    }

    #[test]
    fn test_acrylic_glass_luminance_elevation_and_bold() {
        assert!(ContrastMode::AcrylicGlass.requires_bold());
        assert!(ContrastMode::HighContrast.requires_bold());
        assert!(!ContrastMode::Standard.requires_bold());
        assert!(!ContrastMode::Vibrant.requires_bold());

        let faint_color = (30, 40, 30);
        let adjusted =
            ContrastMode::AcrylicGlass.adjust_rgb(faint_color.0, faint_color.1, faint_color.2);
        let lum = calculate_luminance(adjusted.0, adjusted.1, adjusted.2);
        assert!(
            lum >= 118,
            "Acrylic glass must elevate minimum luminance floor: got {}",
            lum
        );
    }

    #[test]
    fn test_terminal_theme_with_contrast_mode() {
        let theme = TerminalTheme::default().with_contrast_mode(ContrastMode::AcrylicGlass);
        assert_eq!(theme.contrast_mode, ContrastMode::AcrylicGlass);
    }
}
