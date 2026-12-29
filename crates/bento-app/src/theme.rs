//! The design tokens: colors, type, radii, shadows and motion, in dark and light. A screen names one of these, and
//! never writes a color itself. Every text keeps a contrast of 4.5:1 with the surfaces it is written on. Where they come from is in `docs/design/linear-style.md`.

use rune::{Color, El, Shadow, TextStyle};
use rune_kit::syntax::{Syntax, SyntaxTheme};
use rune_kit::{Kit, MenuMetrics, PaletteFocus, PaletteSeed, PopupRowMetrics};

const FEATURES: &str = "'cv01' 1, 'ss03' 1";

const fn style(size: f32, weight: f32, line_height: f32, spacing: f32) -> TextStyle {
    TextStyle::new(size, weight).lh(line_height).tracking(size * spacing).features(FEATURES)
}

/// 13px, the size of the interface.
pub const UI: TextStyle = style(13.0, 450.0, 19.5, -0.01);
pub const UI_MEDIUM: TextStyle = style(13.0, 500.0, 19.5, -0.01);
pub const UI_SEMIBOLD: TextStyle = style(13.0, 600.0, 19.5, -0.01);
pub const MINI: TextStyle = style(12.0, 450.0, 18.0, -0.01);
pub const MINI_MEDIUM: TextStyle = style(12.0, 500.0, 18.0, -0.01);
pub const BODY: TextStyle = style(14.0, 450.0, 22.0, -0.01);
pub const SECTION: TextStyle = style(15.0, 500.0, 22.5, -0.011);
/// What is typed in the command palette.
pub const PROMPT: TextStyle = style(15.0, 450.0, 22.5, -0.011);
pub const LARGE: TextStyle = style(18.0, 500.0, 27.0, -0.012);
pub const TITLE: TextStyle = style(24.0, 500.0, 28.8, -0.012);
pub const CODE: TextStyle = TextStyle::new(11.0, 450.0).lh(19.5).mono();

/// Under this width the sidebar narrows and the settings rows stack.
pub const NARROW: f32 = 760.0;
/// A phone: the sidebar opens over the page.
pub const COMPACT: f32 = 600.0;
pub const HAIRLINE: f32 = 0.5;

/// How round a box is, by what it is. A circle or a pill is half its height instead.
pub mod radius {
    /// Checkboxes, keys, the mark of a team.
    pub const SMALL: f32 = 4.0;
    /// Buttons, fields, lines of a menu or of the sidebar.
    pub const CONTROL: f32 = 6.0;
    /// Menus, and what floats over a page without covering it.
    pub const FLOATING: f32 = 8.0;
    /// The frames around rows of settings and lists.
    pub const CARD: f32 = 10.0;
    pub const DIALOG: f32 = 12.0;
    /// The 44px fields and buttons of the login screen.
    pub const PILL: f32 = 22.0;
}

/// Seconds a menu or a dialog takes to come and to go.
pub const APPEAR: f32 = 0.08;
pub const DISAPPEAR: f32 = 0.06;

/// What the colors of states and priorities say, the same in both themes. As 0xrrggbb, like those of the API.
pub mod hue {
    /// Not started, given up, or nobody.
    pub const IDLE: u32 = 0x95a2b3;
    pub const STARTED: u32 = 0xf2c94c;
    pub const PAUSED: u32 = 0xf2994a;
    pub const DONE: u32 = 0x5e6ad2;
    /// The priorities: pastel, then a bright red that stays above them.
    pub const LOW: u32 = 0xf5dc82;
    pub const MEDIUM: u32 = 0xf7b27a;
    pub const HIGH: u32 = 0xf28b8b;
    pub const URGENT: u32 = 0xf03a3a;
    /// The second line of a chart.
    pub const SECOND: u32 = 0x26b5ce;
}

pub struct Theme {
    pub dark: bool,
    pub chrome: Color,
    pub base: Color,
    /// The frames around settings, figures and comments: lighter than the page in dark, white in light.
    pub card: Color,
    pub sub: Color,
    pub raised: Color,
    pub raised_hover: Color,
    pub translucent: Color,
    pub translucent_strong: Color,
    pub overlay: Color,
    pub control: Color,
    pub control_hover: Color,
    pub tertiary_hover: Color,
    pub tertiary_selected: Color,
    pub border: Color,
    pub border_solid: Color,
    pub border_solid_hover: Color,
    /// The frame of a form field: 3:1 with the surfaces fields sit on, where cards keep the soft border.
    pub field_border: Color,
    pub field_border_hover: Color,
    pub title: Color,
    pub text: Color,
    pub text_secondary: Color,
    pub text_tertiary: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub accent_text: Color,
    pub danger: Color,
    pub danger_hover: Color,
    pub danger_text: Color,
    pub danger_tint: Color,
    pub success_tint: Color,
    pub success: Color,
    /// `hue::STARTED` and `hue::PAUSED` as marks and bars: darker in light, to keep 3:1 with the page.
    pub started: Color,
    pub paused: Color,
    button_ring: Color,
    shadow_high: &'static [(f32, f32, u32)],
    shadow_low: &'static [Shadow2],
    pub kit: Kit,
    /// The colors of code, on the page as on an added or a removed line.
    pub syntax: SyntaxTheme,
}

/// Every kind of token that has a color.
const SYNTAX: [Syntax; 17] = {
    use Syntax::*;
    [
        Keyword,
        String,
        Number,
        Comment,
        Type,
        Function,
        Property,
        Punctuation,
        Inserted,
        Deleted,
        Parameter,
        Heading,
        Link,
        Operator,
        Regex,
        Attribute,
        Variable,
    ]
};

/// (y, blur, spread, rgba)
type Shadow2 = (f32, f32, f32, u32);

impl Theme {
    pub fn new(dark: bool) -> Self {
        let rgb = Color::srgb;
        let rgba = Color::srgba;
        let mut theme = if dark {
            Self {
                dark,
                chrome: rgb(0x09090a),
                base: rgb(0x111212),
                card: rgb(0x171719),
                sub: rgb(0x191a1b),
                raised: rgb(0x1d1e1f),
                raised_hover: rgb(0x28292b),
                translucent: rgba(0xffffff0b),
                translucent_strong: rgba(0xffffff14),
                overlay: rgba(0x00000066),
                control: rgb(0x1b1b1c),
                control_hover: rgb(0x242526),
                tertiary_hover: rgb(0x232324),
                tertiary_selected: rgb(0x28292a),
                border: rgb(0x232325),
                border_solid: rgb(0x2c2d2f),
                border_solid_hover: rgb(0x303133),
                field_border: rgb(0x6e6f71),
                field_border_hover: rgb(0x7c7d80),
                title: rgb(0xffffff),
                text: rgb(0xe2e3e5),
                text_secondary: rgb(0x949597),
                text_tertiary: rgb(0x909193),
                accent: rgb(0x5e69d1),
                accent_hover: rgb(0x525dc4),
                accent_text: rgb(0xfefeff),
                danger: rgb(0xcf3a40),
                danger_hover: rgb(0xc62f39),
                danger_text: rgb(0xff8583),
                danger_tint: rgb(0x321617),
                success_tint: rgb(0x122315),
                success: rgb(0x27a644),
                started: rgb(hue::STARTED),
                paused: rgb(hue::PAUSED),
                button_ring: rgba(0xffffff22),
                shadow_high: &[
                    (4.0, 40.0, 0x00000019),
                    (3.0, 20.0, 0x0000001f),
                    (3.0, 12.0, 0x0000001f),
                    (2.0, 8.0, 0x0000001f),
                    (1.0, 1.0, 0x0000001f),
                ],
                shadow_low: &[(0.5, 1.0, 1.0, 0x0000004c)],
                kit: Kit::neutral(dark),
                syntax: SyntaxTheme::neutral(dark),
            }
        } else {
            Self {
                dark,
                chrome: rgb(0xf3f3f4),
                base: rgb(0xfdfdfd),
                card: rgb(0xffffff),
                sub: rgb(0xeeeeef),
                raised: rgb(0xfefeff),
                raised_hover: rgb(0xf0f0f1),
                translucent: rgba(0x00000007),
                translucent_strong: rgba(0x00000016),
                overlay: rgba(0x0000003f),
                control: rgb(0xfefeff),
                control_hover: rgb(0xf3f3f3),
                tertiary_hover: rgb(0xf0f0f1),
                tertiary_selected: rgb(0xececed),
                border: rgb(0xdedede),
                border_solid: rgb(0xe1e1e1),
                border_solid_hover: rgb(0xd6d6d6),
                field_border: rgb(0x808080),
                field_border_hover: rgb(0x707070),
                title: rgb(0x1b1b1b),
                text: rgb(0x2f2f31),
                text_secondary: rgb(0x5b5c5e),
                text_tertiary: rgb(0x5d5e61),
                accent: rgb(0x5e69d1),
                accent_hover: rgb(0x525dc4),
                accent_text: rgb(0xfefeff),
                danger: rgb(0xd9343f),
                danger_hover: rgb(0xc62f39),
                danger_text: rgb(0xb52832),
                danger_tint: rgb(0xfbe9e9),
                success_tint: rgb(0xe6f4e9),
                success: rgb(0x27a644),
                started: rgb(0xa07800),
                paused: rgb(0xc2620f),
                button_ring: rgba(0x00000016),
                shadow_high: &[(9.0, 48.0, 0x00000014), (6.0, 24.0, 0x00000019), (1.0, 1.0, 0x0000000a)],
                shadow_low: &[(3.0, 6.0, -2.0, 0x00000005), (1.0, 1.0, 0.0, 0x0000000a)],
                kit: Kit::neutral(dark),
                syntax: SyntaxTheme::neutral(dark),
            }
        };
        theme.kit = theme.build_kit();
        theme.syntax = theme.build_syntax();
        theme
    }

    /// The menus and selects come from Rune's kit, dressed in our tokens.
    fn build_kit(&self) -> Kit {
        let seed = PaletteSeed { bg: self.base, fg: self.text, accent: self.accent };
        let mut kit = Kit::from_palette_focus(seed, PaletteFocus::Accent);
        kit.c.layer_01 = self.raised;
        kit.c.hover = self.raised_hover;
        kit.c.border_muted = self.border_solid;
        kit.c.text_muted = self.text_secondary;
        kit.c.text_faint = self.text_secondary;
        kit.c.icon_muted = self.text_secondary;
        kit.c.icon_base = self.text_secondary;
        kit.c.knob = self.text_secondary;
        kit.c.knob_on = self.accent_text;
        for style in [&mut kit.ty.ui, &mut kit.ty.ui_medium, &mut kit.ty.ui_compact, &mut kit.ty.small] {
            *style = UI;
        }
        kit.ty.small_medium = UI;
        kit.radius.md = radius::FLOATING;
        kit.radius.sm = radius::CONTROL;
        kit.ring = None;
        kit.elevation.floating = self.high();
        kit.metrics.popup_row = Some(PopupRowMetrics { height: 32.0, radius: radius::CONTROL, selected_fill: None });
        kit.metrics.menu = Some(MenuMetrics {
            padding: 4.0,
            separator_above: 4.0,
            separator_below: 4.0,
            border_width: HAIRLINE,
            border_color: Some(self.border_solid),
            ..MenuMetrics::kit(&kit)
        });
        kit
    }

    /// Rune's, each color brought nearer to the text until it reads on the tint of a changed line.
    fn build_syntax(&self) -> SyntaxTheme {
        let papers = [self.base, self.success_tint, self.danger_tint].map(Color::luminance);
        let reads = |ink: &Color| {
            let ink = ink.luminance();
            papers.iter().all(|&paper| (ink.max(paper) + 0.05) / (ink.min(paper) + 0.05) >= 4.55)
        };
        SYNTAX.into_iter().fold(SyntaxTheme::from_kit(&self.kit), |syntax, kind| {
            let color = syntax.color(kind);
            let ink = (0u8..=10).map(|step| color.mix(self.text, f32::from(step) / 10.0)).find(reads);
            syntax.with(kind, ink.unwrap_or(self.text))
        })
    }

    fn high(&self) -> Vec<Shadow> {
        let shadow =
            |&(y, blur, color): &(f32, f32, u32)| Shadow { y, blur, color: Color::srgba(color), ..Shadow::default() };
        self.shadow_high.iter().map(shadow).collect()
    }

    pub fn raise_high(&self, el: El) -> El {
        self.high().into_iter().fold(el, El::box_shadow)
    }

    pub fn raise_low(&self, el: El) -> El {
        self.shadow_low.iter().fold(el, |el, &(y, blur, spread, color)| {
            el.box_shadow(Shadow { y, blur, spread, color: Color::srgba(color), ..Shadow::default() })
        })
    }

    /// A color someone chose, or one of `hue`, as a mark: drawn nearer to the text until it keeps 3:1 with the
    /// surfaces of the page, which a pale yellow does not in light.
    pub fn ink(&self, color: Color) -> Color {
        let paper = self.sub.luminance();
        let reads = |ink: &Color| {
            let ink = ink.luminance();
            (ink.max(paper) + 0.05) / (ink.min(paper) + 0.05) >= 3.0
        };
        (0u8..10).map(|step| color.mix(self.text, f32::from(step) / 10.0)).find(reads).unwrap_or(self.text)
    }

    /// The light rim of the secondary buttons.
    pub fn button_rim(&self, el: El) -> El {
        el.border(HAIRLINE, self.button_ring)
    }
}

/// A workspace color, by its name in the API. The same in both themes.
pub fn vivid(name: &str) -> Color {
    Color::srgb(match name {
        "blue" => 0x4ea7fc,
        "teal" => 0x00b8cc,
        "green" => 0x27a644,
        "yellow" => 0xf0bf00,
        "orange" => 0xfc7840,
        "red" => 0xeb5757,
        "pink" => 0xf671b4,
        _ => 0x5e6ad2,
    })
}

/// The colors a person without a photo and a team are drawn in: white letters read on each.
const IDENTITIES: [u32; 8] = [0x5e6ad2, 0x2f73c9, 0x0b7c8c, 0x2a7f45, 0xa85a12, 0xc9404c, 0xb5458b, 0x8a55d0];

/// The color of someone or something that chose none, always the same for the same `name`.
pub fn identity(name: &str) -> Color {
    let at = name.bytes().fold(0usize, |sum, byte| sum.wrapping_mul(31).wrapping_add(byte.into()));
    Color::srgb(IDENTITIES.get(at.checked_rem(IDENTITIES.len()).unwrap_or(0)).copied().unwrap_or(hue::DONE))
}

/// What letters are written in on a tile of this color: white, or near black on the light ones.
pub fn letters_on(tile: Color) -> Color {
    if tile.luminance() > 0.19 { Color::srgb(0x111212) } else { Color::WHITE }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG's, for `text` on `fill` painted over `under`: the browser mixes them as sRGB, not as light.
    fn contrast(text: Color, fill: Color, under: Color) -> f32 {
        let encode = |x: f32| if x <= 0.003_130_8 { x * 12.92 } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 };
        let decode = |x: f32| if x <= 0.040_45 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) };
        let mix = |top: f32, bottom: f32| decode(encode(top) * fill.a + encode(bottom) * (1.0 - fill.a));
        let drawn = Color { r: mix(fill.r, under.r), g: mix(fill.g, under.g), b: mix(fill.b, under.b), ..under };
        let (a, b) = (text.luminance(), drawn.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn a_mark_shows_whatever_its_color() {
        for t in [Theme::new(true), Theme::new(false)] {
            let priorities = [hue::LOW, hue::MEDIUM, hue::HIGH, hue::URGENT];
            for hex in [0xffffff, 0x000000, 0xf2c94c, 0xe2e2e2, 0x95a2b3, hue::DONE].into_iter().chain(priorities) {
                let ink = t.ink(Color::srgb(hex));
                for surface in [t.base, t.sub] {
                    let ratio = contrast(ink, Color::srgba(0), surface);
                    assert!(ratio >= 2.99, "{hex:06x} at {ratio:.2} (dark: {})", t.dark);
                }
            }
        }
    }

    #[test]
    fn every_text_reads_on_every_surface() {
        for t in [Theme::new(true), Theme::new(false)] {
            let none = Color::srgba(0);
            let mut pairs = vec![
                ("button", t.accent_text, t.accent, t.base),
                ("button under the pointer", t.accent_text, t.accent_hover, t.base),
                ("danger", Color::WHITE, t.danger, t.base),
                ("danger under the pointer", Color::WHITE, t.danger_hover, t.base),
                ("error", t.danger_text, t.danger_tint, t.base),
                ("success", t.text, t.success_tint, t.base),
                ("removed line", t.text, t.danger_tint, t.base),
                ("number of an added line", t.text_secondary, t.success_tint, t.base),
                ("number of a removed line", t.text_secondary, t.danger_tint, t.base),
            ];
            for kind in SYNTAX {
                for paper in [t.base, t.success_tint, t.danger_tint] {
                    pairs.push(("code", t.syntax.color(kind), none, paper));
                }
            }
            let texts = [
                ("title", t.title),
                ("text", t.text),
                ("secondary", t.text_secondary),
                ("tertiary", t.text_tertiary),
                ("error", t.danger_text),
            ];
            for (name, text) in texts {
                for surface in [t.chrome, t.base, t.sub, t.raised, t.control] {
                    pairs.push((name, text, none, surface));
                }
                pairs.push((name, text, t.card, t.base));
                pairs.push((name, text, t.translucent_strong, t.base));
                pairs.push((name, text, t.raised_hover, t.raised));
                pairs.push((name, text, t.tertiary_selected, t.base));
                pairs.push((name, text, t.translucent_strong, t.chrome));
            }
            for (name, text, fill, under) in pairs {
                let ratio = contrast(text, fill, under);
                assert!(ratio >= 4.5, "{name}, dark {}: {ratio:.2}:1 on {fill:?} over {under:?}", t.dark);
            }
        }
    }

    #[test]
    fn letters_read_on_every_tile() {
        let none = Color::srgba(0);
        let chosen = bento_api::rules::COLORS.into_iter().map(vivid);
        for tile in IDENTITIES.into_iter().map(Color::srgb).chain(chosen) {
            let ratio = contrast(letters_on(tile), none, tile);
            assert!(ratio >= 4.5, "{ratio:.2}:1 on {tile:?}");
        }
        assert!(IDENTITIES.into_iter().all(|tile| letters_on(Color::srgb(tile)) == Color::WHITE));
        assert_eq!(identity("ENG"), identity("ENG"));
    }

    /// WCAG 1.4.11: the frame of a field and the marks of a state keep 3:1 with what they are drawn on.
    #[test]
    fn every_field_and_mark_shows_on_its_surface() {
        for t in [Theme::new(true), Theme::new(false)] {
            let none = Color::srgba(0);
            let mut pairs = Vec::new();
            for (name, ink) in [("field", t.field_border), ("field under the pointer", t.field_border_hover)] {
                for surface in [t.base, t.raised, t.control] {
                    pairs.push((name, ink, none, surface));
                }
            }
            for (name, ink) in [("started", t.started), ("paused", t.paused), ("done", Color::srgb(hue::DONE))] {
                pairs.push((name, ink, none, t.base));
                // The track of a progress bar.
                pairs.push((name, ink, t.translucent_strong, t.base));
            }
            for (name, ink, fill, under) in pairs {
                let ratio = contrast(ink, fill, under);
                assert!(ratio >= 3.0, "{name}, dark {}: {ratio:.2}:1 on {fill:?} over {under:?}", t.dark);
            }
        }
    }
}
