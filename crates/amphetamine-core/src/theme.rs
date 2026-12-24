use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl RgbColor {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub fn from_hex(hex: &str) -> Option<Self> {
        let h = hex.trim().strip_prefix('#')?;
        if h.len() != 6 {
            return None;
        }
        let r = u8::from_str_radix(&h[0..2], 16).ok()?;
        let g = u8::from_str_radix(&h[2..4], 16).ok()?;
        let b = u8::from_str_radix(&h[4..6], 16).ok()?;
        Some(Self { r, g, b })
    }

    pub fn to_u32(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }

    pub fn mix(self, other: Self, factor: f32) -> Self {
        let f = factor.clamp(0.0, 1.0);
        let lerp = |a: u8, b: u8| ((a as f32) * (1.0 - f) + (b as f32) * f).round() as u8;
        Self {
            r: lerp(self.r, other.r),
            g: lerp(self.g, other.g),
            b: lerp(self.b, other.b),
        }
    }

    pub fn relative_luminance(self) -> f64 {
        let lin = |c: u8| {
            let v = c as f64 / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(self.r) + 0.7152 * lin(self.g) + 0.0722 * lin(self.b)
    }

    pub fn contrast_ratio(self, other: Self) -> f64 {
        let l1 = self.relative_luminance();
        let l2 = other.relative_luminance();
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    pub fn ensure_contrast(self, against: Self, target: Self, min_ratio: f64) -> Self {
        if self.contrast_ratio(against) >= min_ratio {
            return self;
        }
        let mut lo = 0.0_f32;
        let mut hi = 1.0_f32;
        for _ in 0..10 {
            let mid = (lo + hi) * 0.5;
            let cand = self.mix(target, mid);
            if cand.contrast_ratio(against) >= min_ratio {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        self.mix(target, hi)
    }
}

#[derive(Debug, Clone)]
pub struct OmarchyTheme {
    pub background: RgbColor,
    pub surface: RgbColor,
    pub surface_elevated: RgbColor,
    pub border: RgbColor,
    pub foreground: RgbColor,
    pub muted: RgbColor,
    pub accent: RgbColor,
    pub accent_foreground: RgbColor,
    pub red: RgbColor,
    pub green: RgbColor,
    pub yellow: RgbColor,
    pub blue: RgbColor,
    pub cyan: RgbColor,
    pub magenta: RgbColor,
    pub light: bool,
}

impl Default for OmarchyTheme {
    fn default() -> Self {
        let bg = RgbColor::new(0x0e, 0x0e, 0x10);
        let fg = RgbColor::new(0xe6, 0xe6, 0xe9);
        let accent = RgbColor::new(0xff, 0xd6, 0x0a);
        let surface = bg.mix(fg, 0.05);
        Self {
            background: bg,
            surface,
            surface_elevated: bg.mix(fg, 0.095),
            border: bg.mix(fg, 0.14),
            foreground: fg,
            muted: bg.mix(fg, 0.62).ensure_contrast(surface, fg, 4.8),
            accent,
            accent_foreground: RgbColor::new(0x00, 0x00, 0x00),
            red: RgbColor::new(0xf7, 0x76, 0x8e),
            green: RgbColor::new(0x9e, 0xce, 0x6a),
            yellow: RgbColor::new(0xe0, 0xaf, 0x68),
            blue: RgbColor::new(0x7a, 0xa2, 0xf7),
            cyan: RgbColor::new(0x7d, 0xcf, 0xff),
            magenta: RgbColor::new(0xbb, 0x9a, 0xf7),
            light: false,
        }
    }
}

impl OmarchyTheme {
    pub fn load_live() -> Self {
        let Some(home) = std::env::var_os("HOME") else {
            return Self::default();
        };
        let path = PathBuf::from(home).join(".local/state/omarchy/current/theme/colors.toml");
        Self::from_colors_toml(&path).unwrap_or_default()
    }

    pub fn load_named(name_or_path: &str) -> Option<Self> {
        let direct = PathBuf::from(name_or_path);
        if direct.is_file() {
            return Self::from_colors_toml(&direct);
        }
        if direct.is_dir() {
            return Self::from_colors_toml(&direct.join("colors.toml"));
        }
        let mut candidates = Vec::new();
        if let Some(home) = std::env::var_os("HOME") {
            let h = PathBuf::from(home);
            candidates.push(
                h.join(".config/omarchy/themes")
                    .join(name_or_path)
                    .join("colors.toml"),
            );
            candidates.push(
                h.join(".local/share/omarchy/themes")
                    .join(name_or_path)
                    .join("colors.toml"),
            );
        }
        candidates.push(
            PathBuf::from("/usr/share/omarchy/themes")
                .join(name_or_path)
                .join("colors.toml"),
        );
        for p in candidates {
            if let Some(t) = Self::from_colors_toml(&p) {
                return Some(t);
            }
        }
        None
    }

    pub fn from_colors_toml(path: &Path) -> Option<Self> {
        let text = fs::read_to_string(path).ok()?;
        let light_marker = path.parent().is_some_and(|p| p.join("light.mode").exists());
        Self::from_colors_str(&text, light_marker)
    }

    pub fn from_colors_str(text: &str, light_marker: bool) -> Option<Self> {
        let mut map: HashMap<String, RgbColor> = HashMap::new();
        let mut mode: Option<String> = None;

        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k_part, v_part)) = line.split_once('=') else {
                continue;
            };
            let key = k_part.trim().to_ascii_lowercase();
            let val_clean = v_part.trim();
            let token = if let Some(rest) = val_clean.strip_prefix('"') {
                rest.split('"').next().unwrap_or("")
            } else if let Some(rest) = val_clean.strip_prefix('\'') {
                rest.split('\'').next().unwrap_or("")
            } else {
                val_clean.split_whitespace().next().unwrap_or("")
            };

            if key == "mode" || key == "theme_type" {
                mode = Some(token.to_ascii_lowercase());
            } else if let Some(rgb) = RgbColor::from_hex(token) {
                map.insert(key, rgb);
            }
        }

        if map.is_empty() {
            return None;
        }

        let pick = |keys: &[&str], fallback: RgbColor| -> RgbColor {
            for k in keys {
                if let Some(&c) = map.get(*k) {
                    return c;
                }
            }
            fallback
        };

        let def = Self::default();
        let raw_bg = pick(&["background", "bg", "color0"], def.background);
        let raw_fg = pick(&["foreground", "fg", "color7"], def.foreground);
        let raw_accent = pick(&["accent", "blue", "color4"], def.accent);
        let raw_red = pick(&["red", "color1"], def.red);
        let raw_green = pick(&["green", "color2"], def.green);
        let raw_yellow = pick(&["yellow", "orange", "color3"], def.yellow);
        let raw_blue = pick(&["blue", "color4"], def.blue);
        let raw_magenta = pick(&["magenta", "purple", "color5"], def.magenta);
        let raw_cyan = pick(&["cyan", "color6"], def.cyan);

        let light = match mode.as_deref() {
            Some("light") => true,
            Some("dark") => false,
            _ => {
                if light_marker {
                    true
                } else {
                    raw_bg.relative_luminance() > 0.35
                }
            }
        };

        let (background, surface, surface_elevated, border) = if light {
            let recessed = map
                .get("dark_background")
                .copied()
                .unwrap_or_else(|| raw_bg.mix(raw_fg, 0.05));
            let canvas_bg = raw_bg.mix(recessed, 0.65);
            let card_surface = raw_bg.mix(RgbColor::new(0xff, 0xff, 0xff), 0.45);
            let elevated = raw_bg.mix(recessed, 0.35);
            let brd = raw_bg.mix(raw_fg, 0.16);
            (canvas_bg, card_surface, elevated, brd)
        } else {
            let canvas_bg = map
                .get("darker_background")
                .copied()
                .map(|d| raw_bg.mix(d, 0.5))
                .unwrap_or(raw_bg);
            let card_surface = map
                .get("lighter_background")
                .copied()
                .map(|l| raw_bg.mix(l, 0.55))
                .unwrap_or_else(|| raw_bg.mix(raw_fg, 0.055));
            let elevated = card_surface.mix(raw_fg, 0.055);
            let brd = raw_bg.mix(raw_fg, 0.14);
            (canvas_bg, card_surface, elevated, brd)
        };

        let foreground = raw_fg.ensure_contrast(
            surface,
            if light {
                RgbColor::new(0x0c, 0x0c, 0x0f)
            } else {
                RgbColor::new(0xf5, 0xf5, 0xf7)
            },
            7.0,
        );

        let muted_seed = if light {
            map.get("light_foreground")
                .copied()
                .unwrap_or_else(|| surface.mix(foreground, 0.62))
        } else {
            surface.mix(foreground, 0.60)
        };
        let muted = muted_seed.ensure_contrast(surface, foreground, 4.6);

        let min_semantic = if light { 4.2 } else { 3.6 };
        let semantic_anchor = if light {
            foreground
        } else {
            RgbColor::new(0xf2, 0xf2, 0xf5)
        };
        let accent = raw_accent.ensure_contrast(surface, semantic_anchor, min_semantic);
        let red = raw_red.ensure_contrast(surface, semantic_anchor, min_semantic);
        let green = raw_green.ensure_contrast(surface, semantic_anchor, min_semantic);
        let yellow = raw_yellow.ensure_contrast(surface, semantic_anchor, min_semantic);
        let blue = raw_blue.ensure_contrast(surface, semantic_anchor, min_semantic);
        let cyan = raw_cyan.ensure_contrast(surface, semantic_anchor, min_semantic);
        let magenta = raw_magenta.ensure_contrast(surface, semantic_anchor, min_semantic);

        let accent_foreground = if accent.relative_luminance() > 0.179 {
            RgbColor::new(0x00, 0x00, 0x00)
        } else {
            RgbColor::new(0xff, 0xff, 0xff)
        };

        Some(Self {
            background,
            surface,
            surface_elevated,
            border,
            foreground,
            muted,
            accent,
            accent_foreground,
            red,
            green,
            yellow,
            blue,
            cyan,
            magenta,
            light,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_and_enforces_contrast() {
        let c = RgbColor::from_hex("#7aa2f7").unwrap();
        assert_eq!(c, RgbColor::new(0x7a, 0xa2, 0xf7));
        assert_eq!(c.to_u32(), 0x7aa2f7);

        let latte = r##"
mode = "light"
accent = "#1e66f5"
background = "#eff1f5"
dark_background = "#e3e4e8"
foreground = "#4c4f69"
light_foreground = "#5c5f77"
red = "#d20f39"
yellow = "#df8e1d"
green = "#40a02b"
cyan = "#179299"
blue = "#1e66f5"
magenta = "#ea76cb"
"##;
        let theme = OmarchyTheme::from_colors_str(latte, false).unwrap();
        assert!(theme.light);
        assert!(theme.muted.contrast_ratio(theme.surface) >= 4.5);
        assert!(theme.foreground.contrast_ratio(theme.surface) >= 7.0);
    }
}
