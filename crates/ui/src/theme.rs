//! The design tokens of the stacktite Paper file, as Rust constants, and the
//! fonts they name.
//!
//! Views take every colour, size, space and radius from here, never from a
//! literal, so the app stays in step with the design. There is one constant
//! per Paper token, named after it mechanically: `--color-ink-2` becomes
//! [`COLOR_INK_2`] and `--spacing-0_5` becomes [`SPACING_0_5`]. The tokens
//! were read with the Paper MCP tools, and `assets/paper-tokens.css` keeps that
//! export; the tests check every token there has a constant here with the same
//! name and value, and that every constant here is a token there.
//!
//! The design is dark only, so there is one set of tokens and no light mode.
//!
//! Inter and JetBrains Mono are embedded in the binary, so text renders in the
//! design's faces offline and on a machine that has neither installed. Call
//! [`load_fonts`] once at start-up, before any window opens.
//!
//! This module holds values only. It must not hold views, layout or state.

use std::borrow::Cow;
use std::sync::Arc;

use gpui::{App, FontFeatures, FontWeight, Pixels, Rgba, px};

/// Builds an [`Rgba`] from `0xRRGGBBAA`, in a `const` context.
const fn hex(rgba: u32) -> Rgba {
    Rgba {
        r: ((rgba >> 24) & 0xFF) as f32 / 255.0,
        g: ((rgba >> 16) & 0xFF) as f32 / 255.0,
        b: ((rgba >> 8) & 0xFF) as f32 / 255.0,
        a: (rgba & 0xFF) as f32 / 255.0,
    }
}

/// Passes a value through unchanged, for tokens whose Rust type is the plain number or string.
const fn same<T: Copy>(value: T) -> T {
    value
}

/// Declares one constant per token, each documented with its Paper name. Under
/// test it also lists them, with their raw values, for the check against the
/// Paper export.
macro_rules! tokens {
    ($list:ident: $ty:ty = $make:ident($raw:ty); $($name:ident = $css:literal, $value:expr;)*) => {
        $(
            #[doc = concat!("Paper token `--", $css, "`.")]
            pub const $name: $ty = $make($value);
        )*

        #[cfg(test)]
        fn $list() -> Vec<tests::Token> {
            vec![$(tests::Token::new(stringify!($name), $css, { let raw: $raw = $value; raw })),*]
        }
    };
}

// Colours, as `0xRRGGBBAA`. Text sits at 4.5:1 or better against
// surface-hover, the lightest place it appears; indicators at 3:1 or better.
tokens! { colour_tokens: Rgba = hex(u32);
    COLOR_GROUND = "color-ground", 0x020203FF;
    COLOR_SIDEBAR = "color-sidebar", 0x080A0CFF;
    COLOR_SURFACE = "color-surface", 0x121519FF;
    COLOR_SURFACE_HOVER = "color-surface-hover", 0x181B20FF;
    COLOR_SHEET_FOOTER = "color-sheet-footer", 0x111418FF;
    COLOR_WELL = "color-well", 0x262A31FF;
    COLOR_HAIRLINE = "color-hairline", 0x1E2227FF;
    COLOR_HAIRLINE_SOFT = "color-hairline-soft", 0x17191EFF;
    COLOR_HAIRLINE_STRONG = "color-hairline-strong", 0x2A2E35FF;
    COLOR_HIGHLIGHT = "color-highlight", 0xFFFFFF0F;
    COLOR_SCRIM = "color-scrim", 0x020203A8;
    COLOR_TRACK = "color-track", 0x22262CFF;
    COLOR_WINDOW_CONTROL = "color-window-control", 0x33373EFF;
    COLOR_INK = "color-ink", 0xECEFF3FF;
    COLOR_INK_2 = "color-ink-2", 0xC3C9D1FF;
    COLOR_MUTED = "color-muted", 0x8A939DFF;
    COLOR_FAINT = "color-faint", 0x7C8590FF;
    COLOR_INDICATOR = "color-indicator", 0x666E79FF;
    COLOR_ACCENT = "color-accent", 0x2F6BE6FF;
    COLOR_ACCENT_HOVER = "color-accent-hover", 0x2862DAFF;
    COLOR_ACCENT_PRESSED = "color-accent-pressed", 0x2357C4FF;
    COLOR_ACCENT_TEXT = "color-accent-text", 0x6EA2FFFF;
    COLOR_ACCENT_SOFT = "color-accent-soft", 0x2F6BE638;
    COLOR_ACCENT_TINT = "color-accent-tint", 0x2F6BE61F;
    COLOR_ON_ACCENT = "color-on-accent", 0xFFFFFFFF;
    COLOR_ON_ACCENT_KEY = "color-on-accent-key", 0xFFFFFF29;
    COLOR_ATTENTION = "color-attention", 0xF2B04AFF;
    COLOR_BROKEN = "color-broken", 0xF2645AFF;
    COLOR_BROKEN_TINT = "color-broken-tint", 0xF2645A1F;
    COLOR_ON_BROKEN = "color-on-broken", 0x020203FF;
    COLOR_CAT_1 = "color-cat-1", 0x8FA7C9FF;
    COLOR_CAT_2 = "color-cat-2", 0x9DBF9EFF;
    COLOR_CAT_3 = "color-cat-3", 0xC9A98FFF;
    COLOR_CAT_4 = "color-cat-4", 0xC98FA4FF;
    COLOR_CAT_5 = "color-cat-5", 0xC9C08FFF;
    COLOR_CAT_6 = "color-cat-6", 0xC2867AFF;
    COLOR_CAT_7 = "color-cat-7", 0x8FC4C4FF;
    COLOR_CAT_8 = "color-cat-8", 0xB5BBC2FF;
    COLOR_PENCE = "color-pence", 0x5C646EFF;
    COLOR_BROKEN_HOVER = "color-broken-hover", 0xE5594FFF;
    COLOR_BROKEN_PRESSED = "color-broken-pressed", 0xD24F46FF;
    COLOR_BROKEN_EDGE = "color-broken-edge", 0xF2645A59;
}

// Font families. Inter for everything but the wordmark, amounts in the Ledger
// and code a user copies, which are in JetBrains Mono.
tokens! { family_tokens: &str = same(&'static str);
    FONT_SANS = "font-sans", "Inter";
    FONT_MONO = "font-mono", "JetBrains Mono";
}

// Font weights. Inter and JetBrains Mono are each used at these two weights only.
tokens! { weight_tokens: FontWeight = FontWeight(f32);
    FONT_WEIGHT_REGULAR = "font-weight-regular", 400.0;
    FONT_WEIGHT_MEDIUM = "font-weight-medium", 500.0;
}

// Type scale: font sizes.
tokens! { text_tokens: Pixels = px(f32);
    TEXT_KEY_CAP = "text-key-cap", 11.0;
    TEXT_META = "text-meta", 12.0;
    TEXT_LABEL = "text-label", 13.0;
    TEXT_BODY = "text-body", 14.0;
    TEXT_TITLE = "text-title", 16.0;
    TEXT_WORDMARK = "text-wordmark", 18.0;
    TEXT_FIGURE = "text-figure", 20.0;
    TEXT_KEY = "text-key", 24.0;
    TEXT_DISPLAY = "text-display", 36.0;
    TEXT_DISPLAY_LG = "text-display-lg", 44.0;
    TEXT_HERO = "text-hero", 84.0;
    TEXT_CODE = "text-code", 12.0;
}

// Letter spacing, in ems of the font size. GPUI 0.3 cannot apply letter
// spacing yet, so these wait until it can.
tokens! { tracking_tokens: f32 = same(f32);
    TRACKING_HERO = "tracking-hero", -0.045;
    TRACKING_DISPLAY = "tracking-display", -0.025;
    TRACKING_WORDMARK = "tracking-wordmark", 0.08;
    TRACKING_TITLE = "tracking-title", -0.01;
    TRACKING_KEY = "tracking-key", 0.04;
}

// Line heights.
tokens! { leading_tokens: Pixels = px(f32);
    LEADING_KEY_CAP = "leading-key-cap", 14.0;
    LEADING_LABEL = "leading-label", 16.0;
    LEADING_BODY = "leading-body", 18.0;
    LEADING_TITLE = "leading-title", 20.0;
    LEADING_WORDMARK = "leading-wordmark", 22.0;
    LEADING_FIGURE = "leading-figure", 24.0;
    LEADING_KEY = "leading-key", 30.0;
    LEADING_HERO = "leading-hero", 84.0;
    LEADING_CODE = "leading-code", 18.0;
    LEADING_DISPLAY = "leading-display", 44.0;
    LEADING_DISPLAY_LG = "leading-display-lg", 52.0;
}

// Opacities, from 0.0 to 1.0.
tokens! { opacity_tokens: f32 = same(f32);
    OPACITY_DISABLED = "opacity-disabled", 0.4;
}

// Window widths.
tokens! { breakpoint_tokens: Pixels = px(f32);
    BREAKPOINT_MIN_WINDOW = "breakpoint-min-window", 960.0;
    BREAKPOINT_DESKTOP = "breakpoint-desktop", 1440.0;
}

// Column, panel and control widths.
tokens! { container_tokens: Pixels = px(f32);
    CONTAINER_COLUMN_DATE = "container-column-date", 52.0;
    CONTAINER_COLUMN_DELTA = "container-column-delta", 64.0;
    CONTAINER_COLUMN_FIGURE = "container-column-figure", 80.0;
    CONTAINER_COLUMN_AMOUNT = "container-column-amount", 110.0;
    CONTAINER_COLUMN_NAME = "container-column-name", 112.0;
    CONTAINER_COLUMN_ACCOUNT = "container-column-account", 140.0;
    CONTAINER_COLUMN_CATEGORY = "container-column-category", 200.0;
    CONTAINER_SIDEBAR = "container-sidebar", 224.0;
    CONTAINER_POPOVER = "container-popover", 272.0;
    CONTAINER_FIELD = "container-field", 280.0;
    CONTAINER_SHEET = "container-sheet", 860.0;
    CONTAINER_COLUMN = "container-column", 880.0;
    CONTAINER_FIELD_SHORT = "container-field-short", 240.0;
    CONTAINER_LIST = "container-list", 576.0;
    CONTAINER_DIALOG_NARROW = "container-dialog-narrow", 600.0;
    CONTAINER_DIALOG = "container-dialog", 760.0;
}

// Spacing on a 4px base with half steps for controls, then named sizes for
// particular parts (icons, rows, controls).
tokens! { spacing_tokens: Pixels = px(f32);
    SPACING_0_5 = "spacing-0_5", 2.0;
    SPACING_1 = "spacing-1", 4.0;
    SPACING_1_5 = "spacing-1_5", 6.0;
    SPACING_2 = "spacing-2", 8.0;
    SPACING_2_5 = "spacing-2_5", 10.0;
    SPACING_3 = "spacing-3", 12.0;
    SPACING_3_5 = "spacing-3_5", 14.0;
    SPACING_4 = "spacing-4", 16.0;
    SPACING_5 = "spacing-5", 20.0;
    SPACING_6 = "spacing-6", 24.0;
    SPACING_8 = "spacing-8", 32.0;
    SPACING_12 = "spacing-12", 48.0;
    SPACING_16 = "spacing-16", 64.0;
    SPACING_SWATCH = "spacing-swatch", 8.0;
    SPACING_METER = "spacing-meter", 12.0;
    SPACING_ICON = "spacing-icon", 16.0;
    SPACING_KEY_CAP = "spacing-key-cap", 18.0;
    SPACING_TICK = "spacing-tick", 20.0;
    SPACING_CELL_EDITOR = "spacing-cell-editor", 26.0;
    SPACING_ICON_BUTTON = "spacing-icon-button", 28.0;
    SPACING_CONTROL = "spacing-control", 30.0;
    SPACING_ROW = "spacing-row", 32.0;
    SPACING_ROW_CATEGORY = "spacing-row-category", 36.0;
    SPACING_CONTROL_LG = "spacing-control-lg", 36.0;
    SPACING_ROW_CHECKLIST = "spacing-row-checklist", 44.0;
    SPACING_TITLE_AREA = "spacing-title-area", 52.0;
    SPACING_REVIEW_ROW = "spacing-review-row", 52.0;
}

// Corner radii. Hairlines, not shadows, separate things.
tokens! { radius_tokens: Pixels = px(f32);
    RADIUS_SWATCH = "radius-swatch", 2.0;
    RADIUS_SM = "radius-sm", 4.0;
    RADIUS_MD = "radius-md", 6.0;
    RADIUS_LG = "radius-lg", 8.0;
    RADIUS_WINDOW = "radius-window", 12.0;
    RADIUS_FULL = "radius-full", 999.0;
}

/// Font features for all text: tabular numerals (`tnum`).
///
/// The design sets every figure in tabular numerals, so amounts line up in
/// columns. Set this once on the root view and every text element inherits it.
pub fn font_features() -> FontFeatures {
    FontFeatures(Arc::new(vec![("tnum".into(), 1)]))
}

/// The embedded font files: Inter and JetBrains Mono, each at 400 and 500,
/// the only faces and weights the design uses. JetBrains Mono's 500 sets
/// money in apart from money out in the Ledger.
///
/// Their SIL Open Font License texts sit beside them in `assets/fonts/`.
pub fn fonts() -> Vec<Cow<'static, [u8]>> {
    vec![
        Cow::Borrowed(include_bytes!("../assets/fonts/inter/Inter-Regular.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/inter/Inter-Medium.ttf").as_slice()),
        Cow::Borrowed(
            include_bytes!("../assets/fonts/jetbrains-mono/JetBrainsMono-Regular.ttf").as_slice(),
        ),
        Cow::Borrowed(
            include_bytes!("../assets/fonts/jetbrains-mono/JetBrainsMono-Medium.ttf").as_slice(),
        ),
    ]
}

/// Registers the embedded fonts with the app's text system, so [`FONT_SANS`]
/// and [`FONT_MONO`] resolve whether or not the machine has them installed.
///
/// Call it once at start-up, before any window opens. It fails only if a font
/// file cannot be parsed, which the tests rule out.
pub fn load_fonts(cx: &App) -> gpui::Result<()> {
    cx.text_system().add_fonts(fonts())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    /// The Paper export these constants must match.
    const PAPER_TOKENS: &str = include_str!("../assets/paper-tokens.css");

    /// A token's raw value, in the form shared by the Rust declarations and the CSS export.
    #[derive(Debug, PartialEq)]
    pub(super) enum Value {
        Colour(u32),
        Number(f32),
        Text(&'static str),
    }

    impl From<u32> for Value {
        fn from(rgba: u32) -> Self {
            Value::Colour(rgba)
        }
    }

    impl From<f32> for Value {
        fn from(number: f32) -> Self {
            Value::Number(number)
        }
    }

    impl From<&'static str> for Value {
        fn from(text: &'static str) -> Self {
            Value::Text(text)
        }
    }

    /// One declared constant: its Rust name, the Paper name it documents, and its raw value.
    pub(super) struct Token {
        rust: &'static str,
        css: &'static str,
        value: Value,
    }

    impl Token {
        pub(super) fn new(rust: &'static str, css: &'static str, value: impl Into<Value>) -> Self {
            Token {
                rust,
                css,
                value: value.into(),
            }
        }
    }

    fn declared() -> Vec<Token> {
        [
            colour_tokens(),
            family_tokens(),
            weight_tokens(),
            text_tokens(),
            tracking_tokens(),
            leading_tokens(),
            opacity_tokens(),
            breakpoint_tokens(),
            container_tokens(),
            spacing_tokens(),
            radius_tokens(),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// Reads `--name: value;` pairs from the Paper export, in order.
    fn exported() -> Vec<(&'static str, &'static str)> {
        let body = PAPER_TOKENS
            .split_once(":root {")
            .expect("the export has a :root block")
            .1;
        body.lines()
            .filter_map(|line| line.trim().strip_prefix("--"))
            .map(|line| {
                let (name, value) = line.split_once(':').expect("a token line has a colon");
                let value = value
                    .trim()
                    .strip_suffix(';')
                    .expect("a token line ends in ;");
                (name, value)
            })
            .collect()
    }

    /// Parses a CSS token value into the raw form the Rust declarations use.
    /// The unit must be the one the token's group uses.
    fn parse(name: &str, value: &'static str) -> Value {
        let group = name.split('-').next().unwrap();
        let number = |text: &str| -> f32 {
            text.parse()
                .unwrap_or_else(|_| panic!("--{name}: {value} is not a number"))
        };
        match group {
            "color" => Value::Colour(parse_colour(value)),
            "font" if name.starts_with("font-weight-") => Value::Number(number(value)),
            "font" => Value::Text(value.trim_matches('"')),
            "tracking" => {
                Value::Number(number(value.strip_suffix("em").expect("tracking is in em")))
            }
            "opacity" => {
                Value::Number(number(value.strip_suffix('%').expect("opacity is in %")) / 100.0)
            }
            "text" | "leading" | "breakpoint" | "container" | "spacing" | "radius" => {
                Value::Number(number(value.strip_suffix("px").expect("sizes are in px")))
            }
            _ => panic!("--{name} is in a token group the theme does not know"),
        }
    }

    /// Parses `#RRGGBB`, `#RRGGBBAA` or `rgb(R G B / A%)` into `0xRRGGBBAA`.
    fn parse_colour(value: &str) -> u32 {
        if let Some(hex) = value.strip_prefix('#') {
            let rgba = u32::from_str_radix(hex, 16).expect("a hex colour");
            return match hex.len() {
                6 => (rgba << 8) | 0xFF,
                8 => rgba,
                _ => panic!("{value} is not #RRGGBB or #RRGGBBAA"),
            };
        }
        let inner = value
            .strip_prefix("rgb(")
            .and_then(|rest| rest.strip_suffix(')'))
            .unwrap_or_else(|| panic!("{value} is not a colour the theme can read"));
        let (rgb, alpha) = inner.split_once('/').expect("rgb() with an alpha");
        let channels: Vec<u32> = rgb
            .split_whitespace()
            .map(|c| c.parse().expect("a 0-255 channel"))
            .collect();
        let percent: f32 = alpha
            .trim()
            .strip_suffix('%')
            .expect("alpha as a percentage")
            .parse()
            .expect("a number");
        let alpha = (percent / 100.0 * 255.0).round() as u32;
        (channels[0] << 24) | (channels[1] << 16) | (channels[2] << 8) | alpha
    }

    #[test]
    fn every_paper_token_has_a_constant_with_its_name_and_value() {
        let declared = declared();
        for (name, value) in exported() {
            let token = declared
                .iter()
                .find(|token| token.css == name)
                .unwrap_or_else(|| panic!("--{name} has no constant in theme.rs"));
            assert_eq!(
                token.value,
                parse(name, value),
                "--{name} differs from Paper"
            );
        }
    }

    #[test]
    fn every_constant_is_a_paper_token_declared_once() {
        let exported: Vec<&str> = exported().into_iter().map(|(name, _)| name).collect();
        let mut seen = BTreeSet::new();
        for token in declared() {
            assert!(
                exported.contains(&token.css),
                "{} documents --{}, which the Paper export does not have",
                token.rust,
                token.css
            );
            assert!(seen.insert(token.css), "--{} is declared twice", token.css);
        }
    }

    #[test]
    fn constants_are_named_after_their_paper_tokens() {
        for token in declared() {
            let expected = token.css.to_uppercase().replace('-', "_");
            assert_eq!(token.rust, expected, "--{} should be {expected}", token.css);
        }
    }

    #[test]
    fn hex_colours_keep_their_alpha() {
        assert_eq!(COLOR_GROUND.a, 1.0);
        assert_eq!(COLOR_HIGHLIGHT.r, 1.0);
        assert_eq!(COLOR_HIGHLIGHT.a, 15.0 / 255.0);
        assert_eq!(COLOR_SCRIM.a, 0xA8 as f32 / 255.0);
        assert_eq!(COLOR_GROUND.b, 3.0 / 255.0);
    }

    #[test]
    fn reads_every_css_colour_form_in_the_export() {
        assert_eq!(parse_colour("#020203"), 0x020203FF);
        assert_eq!(parse_colour("#2F6BE638"), 0x2F6BE638);
        assert_eq!(parse_colour("rgb(255 255 255 / 6%)"), 0xFFFFFF0F);
    }

    /// Registers the embedded fonts with this platform's real text system and
    /// checks both families are then available. On a machine without either
    /// font installed this proves they come from the binary.
    #[test]
    fn embedded_fonts_provide_both_families() {
        let text_system = gpui_platform::current_platform(true).text_system();
        text_system
            .add_fonts(fonts())
            .expect("the embedded fonts parse");
        let names = text_system.all_font_names();
        for family in [FONT_SANS, FONT_MONO] {
            assert!(
                names.iter().any(|name| name == family),
                "{family} is not available after loading the embedded fonts"
            );
        }
    }
}
