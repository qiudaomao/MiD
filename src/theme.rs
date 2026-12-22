#[cfg(feature = "gui")]
use gpui::{BoxShadow, Hsla, Rgba, hsla, point, px, rgb, rgba};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemePref {
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "light")]
    Light,
    #[serde(rename = "dark")]
    Dark,
}

impl ThemePref {
    pub fn resolve_dark(self, system_dark: bool) -> bool {
        match self {
            Self::System => system_dark,
            Self::Light => false,
            Self::Dark => true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

#[cfg(feature = "gui")]
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub mode: ThemeMode,
    // Frosted macOS vibrancy shell tokens (rendered over NSVisualEffectView blur)
    pub bg_vibrancy: Rgba,
    pub bg_glass_control: Rgba,
    pub bg_glass_hover: Rgba,
    pub bg_glass_selected: Rgba,
    pub border_glass: Rgba,
    pub tab_track_bg: Rgba,
    pub tab_active_bg: Rgba,
    // Lifted right-hand content card & interior surfaces
    pub bg_canvas: Rgba,
    pub bg_sidebar: Rgba,
    pub bg_elevated: Rgba,
    pub bg_hover: Rgba,
    pub bg_selected: Rgba,
    pub bg_code: Rgba,
    pub bg_input: Rgba,
    pub border_subtle: Rgba,
    pub border_strong: Rgba,
    pub card_border: Rgba,
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub text_muted: Rgba,
    pub accent_primary: Rgba,
    pub accent_soft: Rgba,
    pub tag_emergency: Rgba,
    pub tag_important: Rgba,
    pub tag_hard: Rgba,
    pub tag_easy: Rgba,
    pub success: Rgba,
    pub vim_normal: Rgba,
    pub vim_insert: Rgba,
    pub vim_visual: Rgba,
    pub vim_command: Rgba,
    // Syntax & highlight tokens
    pub syntax_heading: Rgba,
    pub syntax_code: Rgba,
    pub syntax_quote: Rgba,
    pub syntax_meta: Rgba,
    pub syntax_link: Rgba,
    pub match_highlight_bg: Rgba,
    pub match_highlight_fg: Rgba,
    pub selection_bg: Rgba,
}

#[cfg(feature = "gui")]
impl Theme {
    pub fn dark() -> Self {
        let bg_vibrancy = if cfg!(target_os = "macos") {
            // Pure clear over native NSVisualEffectView(Sidebar) -> exact premultiplied alpha, zero halo!
            rgba(0x00000000)
        } else {
            rgb(0x11141b)
        };
        Self {
            mode: ThemeMode::Dark,
            bg_vibrancy,
            // Crisp opaque controls over the frosted vibrancy surface (zero Metal alpha-fringing)
            bg_glass_control: rgb(0x222734),
            bg_glass_hover: rgba(0xffffff14),
            bg_glass_selected: rgb(0x253856),
            border_glass: rgba(0xffffff18),
            // Big pill tab trough & elevated focused tab pill (high contrast, zero halo)
            tab_track_bg: rgb(0x181c26),
            tab_active_bg: rgb(0x2b3346),
            // Crisp lifted card surface
            bg_canvas: rgb(0x161922),
            bg_sidebar: rgb(0x1a1e28),
            bg_elevated: rgb(0x1f2430),
            bg_hover: rgb(0x272d3c),
            bg_selected: rgb(0x243652),
            bg_code: rgb(0x11141c),
            bg_input: rgb(0x11141b),
            border_subtle: rgb(0x262c3a),
            border_strong: rgb(0x394256),
            card_border: rgba(0xffffff18),
            text_primary: rgb(0xedf2f8),
            text_secondary: rgb(0xb7c1d4),
            text_muted: rgb(0x7c879e),
            accent_primary: rgb(0x63a1ff),
            accent_soft: rgba(0x63a1ff28),
            tag_emergency: rgb(0xf66272),
            tag_important: rgb(0xf7ab2d),
            tag_hard: rgb(0xab8ffb),
            tag_easy: rgb(0x36d69c),
            success: rgb(0x36d69c),
            vim_normal: rgb(0x63a1ff),
            vim_insert: rgb(0x36d69c),
            vim_visual: rgb(0xab8ffb),
            vim_command: rgb(0xf7ab2d),
            syntax_heading: rgb(0x79b4ff),
            syntax_code: rgb(0x8be9c2),
            syntax_quote: rgb(0x9aa6bc),
            syntax_meta: rgb(0xc4a7ff),
            syntax_link: rgb(0x63a1ff),
            match_highlight_bg: rgba(0xf7ab2d44),
            match_highlight_fg: rgb(0xffd275),
            selection_bg: rgba(0x5e9cff55),
        }
    }

    pub fn light() -> Self {
        let bg_vibrancy = if cfg!(target_os = "macos") {
            // Pure clear over native NSVisualEffectView(Sidebar) -> exact premultiplied alpha, zero halo!
            rgba(0x00000000)
        } else {
            rgb(0xeef1f6)
        };
        Self {
            mode: ThemeMode::Light,
            bg_vibrancy,
            // Crisp opaque elevated controls over the frosted vibrancy surface (zero Metal alpha-fringing)
            bg_glass_control: rgb(0xffffff),
            bg_glass_hover: rgba(0x0f172a10),
            bg_glass_selected: rgb(0xdbeafe),
            border_glass: rgba(0x0f172a18),
            // Big pill tab trough & elevated focused tab pill (high contrast, zero halo)
            tab_track_bg: rgb(0xe4e8f1),
            tab_active_bg: rgb(0xffffff),
            // Pure elevated lifted sheet
            bg_canvas: rgb(0xffffff),
            bg_sidebar: rgb(0xf7f8fb),
            bg_elevated: rgb(0xf8f9fc),
            bg_hover: rgb(0xe9edf4),
            bg_selected: rgb(0xdbeafe),
            bg_code: rgb(0xf3f5f9),
            bg_input: rgb(0xffffff),
            border_subtle: rgb(0xe7ebf2),
            border_strong: rgb(0xcbd3e1),
            card_border: rgba(0x0f172a16),
            text_primary: rgb(0x0f172a),
            text_secondary: rgb(0x334155),
            text_muted: rgb(0x64748b),
            accent_primary: rgb(0x2563eb),
            accent_soft: rgba(0x2563eb1a),
            tag_emergency: rgb(0xdc2626),
            tag_important: rgb(0xd97706),
            tag_hard: rgb(0x7c3aed),
            tag_easy: rgb(0x059669),
            success: rgb(0x059669),
            vim_normal: rgb(0x2563eb),
            vim_insert: rgb(0x059669),
            vim_visual: rgb(0x7c3aed),
            vim_command: rgb(0xd97706),
            syntax_heading: rgb(0x1d4ed8),
            syntax_code: rgb(0x047857),
            syntax_quote: rgb(0x64748b),
            syntax_meta: rgb(0x6d28d9),
            syntax_link: rgb(0x2563eb),
            match_highlight_bg: rgba(0xf59e0b38),
            match_highlight_fg: rgb(0x92400e),
            selection_bg: rgba(0x2563eb3a),
        }
    }

    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self::dark(),
            ThemeMode::Light => Self::light(),
        }
    }

    /// Multi-layer macOS drop shadow for the Retty-style lifted right content card.
    pub fn card_shadow(&self) -> Vec<BoxShadow> {
        if self.mode == ThemeMode::Dark {
            vec![
                BoxShadow {
                    color: hsla(0.0, 0.0, 0.0, 0.34),
                    offset: point(px(0.0), px(2.0)),
                    blur_radius: px(8.0),
                    spread_radius: px(0.0),
                },
                BoxShadow {
                    color: hsla(0.0, 0.0, 0.0, 0.26),
                    offset: point(px(0.0), px(10.0)),
                    blur_radius: px(24.0),
                    spread_radius: px(-4.0),
                },
            ]
        } else {
            vec![
                BoxShadow {
                    color: hsla(220.0 / 360.0, 0.35, 0.12, 0.06),
                    offset: point(px(0.0), px(1.0)),
                    blur_radius: px(4.0),
                    spread_radius: px(0.0),
                },
                BoxShadow {
                    color: hsla(220.0 / 360.0, 0.35, 0.12, 0.09),
                    offset: point(px(0.0), px(8.0)),
                    blur_radius: px(22.0),
                    spread_radius: px(-3.0),
                },
            ]
        }
    }

    pub fn tag_color(&self, tag: &str) -> Rgba {
        match tag.to_lowercase().as_str() {
            "emergency" | "urgent" | "p0" => self.tag_emergency,
            "important" | "high" | "p1" => self.tag_important,
            "hard" | "complex" => self.tag_hard,
            "easy" | "quick" | "low" => self.tag_easy,
            _ => self.accent_primary,
        }
    }

    pub fn soft_bg(&self, c: Rgba) -> Hsla {
        let mut h: Hsla = c.into();
        h.a = if self.mode == ThemeMode::Dark { 0.18 } else { 0.13 };
        h
    }
}
