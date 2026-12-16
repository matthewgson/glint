//! Terminal-style theming. By default Glint borrows the look of your
//! terminal: it reads Ghostty's config (`theme`, `background`, `foreground`,
//! `palette`, `font-family`, `background-opacity`, `background-blur`) and
//! resolves the named theme from Ghostty's theme folders.

use std::path::{Path, PathBuf};

use crate::paths;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn parse(s: &str) -> Option<Rgb> {
        let h = s.trim().trim_start_matches('#');
        if h.len() != 6 {
            return None;
        }
        let v = u32::from_str_radix(h, 16).ok()?;
        Some(Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
    }

    /// Relative luminance in 0..=1 (sRGB approximation; good enough to pick dark/light).
    pub fn luminance(self) -> f64 {
        (0.2126 * self.0 as f64 + 0.7152 * self.1 as f64 + 0.0722 * self.2 as f64) / 255.0
    }

    /// Linear blend: `t = 0` → self, `t = 1` → other.
    pub fn mix(self, other: Rgb, t: f64) -> Rgb {
        let m = |a: u8, b: u8| (a as f64 + (b as f64 - a as f64) * t).round() as u8;
        Rgb(m(self.0, other.0), m(self.1, other.1), m(self.2, other.2))
    }
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub name: String,
    pub background: Rgb,
    pub foreground: Rgb,
    /// ANSI palette 0–15.
    pub palette: [Rgb; 16],
    pub selection_background: Option<Rgb>,
    pub cursor: Option<Rgb>,
    /// 0..=1, from `background-opacity`.
    pub opacity: f64,
    pub blur: bool,
    /// Ordered font preferences (Ghostty allows repeating `font-family`).
    pub font_families: Vec<String>,
    pub font_size: Option<f64>,
}

impl Theme {
    pub fn is_dark(&self) -> bool {
        self.background.luminance() < 0.5
    }
    /// Dimmed text (comments, paths): foreground mixed toward background.
    pub fn dim(&self) -> Rgb {
        self.foreground.mix(self.background, 0.45)
    }
    /// Very dim (borders, separators).
    pub fn faint(&self) -> Rgb {
        self.foreground.mix(self.background, 0.82)
    }
    /// Selected-row background: a subtle lift off the background.
    pub fn selection(&self) -> Rgb {
        self.background.mix(self.foreground, 0.12)
    }
    /// Prompt / pointer accent (ANSI blue).
    pub fn accent(&self) -> Rgb {
        self.palette[4]
    }
    /// fzf-style match highlight (ANSI magenta... fzf uses its own; we use bright yellow).
    pub fn highlight(&self) -> Rgb {
        self.palette[11]
    }
    pub fn green(&self) -> Rgb {
        self.palette[2]
    }
    pub fn red(&self) -> Rgb {
        self.palette[1]
    }
    pub fn code(&self) -> Rgb {
        self.palette[3]
    }
}

impl Default for Theme {
    /// Catppuccin Mocha: a popular, well-balanced dark terminal palette.
    fn default() -> Self {
        let p = |s| Rgb::parse(s).unwrap();
        Theme {
            name: "Catppuccin Mocha".into(),
            background: p("#1e1e2e"),
            foreground: p("#cdd6f4"),
            palette: [
                p("#45475a"), p("#f38ba8"), p("#a6e3a1"), p("#f9e2af"), p("#89b4fa"), p("#f5c2e7"), p("#94e2d5"), p("#bac2de"),
                p("#585b70"), p("#f7aec2"), p("#c2ecbf"), p("#fcd682"), p("#aeccfc"), p("#f398da"), p("#b1eae1"), p("#a6adc8"),
            ],
            selection_background: Some(p("#f5e0dc")),
            cursor: Some(p("#f5e0dc")),
            opacity: 0.92,
            blur: true,
            font_families: Vec::new(),
            font_size: None,
        }
    }
}

/// Apply `key = value` lines (Ghostty config or theme file syntax) to `theme`.
/// Returns the `theme = ...` name if one was set.
fn apply(theme: &mut Theme, text: &str) -> Option<String> {
    let mut theme_name = None;
    let mut families_reset = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let (key, value) = (key.trim(), value.trim().trim_matches('"'));
        match key {
            "theme" => theme_name = Some(value.to_string()),
            "background" => theme.background = Rgb::parse(value).unwrap_or(theme.background),
            "foreground" => theme.foreground = Rgb::parse(value).unwrap_or(theme.foreground),
            "selection-background" => theme.selection_background = Rgb::parse(value),
            "cursor-color" => theme.cursor = Rgb::parse(value),
            "background-opacity" => theme.opacity = value.parse().unwrap_or(theme.opacity),
            "background-blur" | "background-blur-radius" => {
                theme.blur = value != "false" && value != "0";
            }
            "font-size" => theme.font_size = value.parse().ok(),
            "font-family" => {
                if !families_reset {
                    theme.font_families.clear();
                    families_reset = true;
                }
                if value.is_empty() {
                    theme.font_families.clear();
                } else {
                    theme.font_families.push(value.to_string());
                }
            }
            "palette" => {
                if let Some((idx, color)) = value.split_once('=') {
                    if let (Ok(i), Some(c)) = (idx.trim().parse::<usize>(), Rgb::parse(color)) {
                        if i < 16 {
                            theme.palette[i] = c;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    theme_name
}

fn ghostty_config_paths() -> Vec<PathBuf> {
    let home = paths::home();
    vec![
        home.join(".config/ghostty/config"),
        home.join("Library/Application Support/com.mitchellh.ghostty/config"),
    ]
}

fn find_theme_file(name: &str) -> Option<PathBuf> {
    let p = Path::new(name);
    if p.is_absolute() {
        return p.is_file().then(|| p.to_path_buf());
    }
    [
        paths::home().join(".config/ghostty/themes"),
        PathBuf::from("/Applications/Ghostty.app/Contents/Resources/ghostty/themes"),
        paths::home().join("Applications/Ghostty.app/Contents/Resources/ghostty/themes"),
    ]
    .into_iter()
    .map(|dir| dir.join(name))
    .find(|f| f.is_file())
}

/// `"light:Foo,dark:Bar"` → the dark (or light) variant; plain names pass through.
fn pick_variant(spec: &str, dark: bool) -> String {
    if !spec.contains(':') {
        return spec.to_string();
    }
    let want = if dark { "dark:" } else { "light:" };
    spec.split(',')
        .map(str::trim)
        .find_map(|part| part.strip_prefix(want))
        .or_else(|| spec.split(',').next().and_then(|p| p.split_once(':')).map(|(_, v)| v))
        .unwrap_or(spec)
        .to_string()
}

/// Load a named Ghostty theme on top of the defaults.
pub fn named(name: &str) -> Option<Theme> {
    let file = find_theme_file(name)?;
    let mut theme = Theme { name: name.to_string(), ..Theme::default() };
    apply(&mut theme, &std::fs::read_to_string(file).ok()?);
    Some(theme)
}

/// Theme from Ghostty's config. `system_dark` picks the variant of a
/// `light:…,dark:…` theme. Falls back to [`Theme::default`].
pub fn from_ghostty(system_dark: bool) -> Theme {
    let Some(text) = ghostty_config_paths().into_iter().find_map(|p| std::fs::read_to_string(p).ok()) else {
        return Theme::default();
    };
    // Theme first, then the config's own overrides (Ghostty's precedence).
    let mut scratch = Theme::default();
    let theme_name = apply(&mut scratch, &text);
    let mut theme = theme_name
        .as_deref()
        .and_then(|n| named(&pick_variant(n, system_dark)))
        .unwrap_or_default();
    apply(&mut theme, &text);
    theme
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ghostty_syntax() {
        let mut t = Theme::default();
        let name = apply(
            &mut t,
            "# comment\ntheme = Nord\nbackground = #000000\npalette = 4=#112233\nfont-family = JetBrainsMono Nerd Font\nfont-family = \"Apple SD Gothic Neo\"\nbackground-opacity = 0.6\nfont-size = 16\n",
        );
        assert_eq!(name.as_deref(), Some("Nord"));
        assert_eq!(t.background, Rgb(0, 0, 0));
        assert_eq!(t.accent(), Rgb(0x11, 0x22, 0x33));
        assert_eq!(t.font_families, vec!["JetBrainsMono Nerd Font", "Apple SD Gothic Neo"]);
        assert_eq!(t.opacity, 0.6);
        assert_eq!(t.font_size, Some(16.0));
        assert!(t.is_dark());
    }

    #[test]
    fn variants() {
        assert_eq!(pick_variant("light:Latte,dark:Mocha", true), "Mocha");
        assert_eq!(pick_variant("light:Latte,dark:Mocha", false), "Latte");
        assert_eq!(pick_variant("Nord", true), "Nord");
    }
}
