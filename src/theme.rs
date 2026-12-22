use gpui::{Hsla, Rgba, rgb, rgba};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub mode: ThemeMode,
    pub bg_canvas: Rgba,
    pub bg_sidebar: Rgba,
    pub bg_rail: Rgba,
    pub bg_elevated: Rgba,
    pub bg_hover: Rgba,
    pub bg_selected: Rgba,
    pub bg_code: Rgba,
    pub bg_input: Rgba,
    pub border_subtle: Rgba,
    pub border_strong: Rgba,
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
}

impl Theme {
    pub fn dark() -> Self {
        Self {
            mode: ThemeMode::Dark,
            bg_canvas: rgb(0x111318),
            bg_sidebar: rgb(0x161920),
            bg_rail: rgb(0x0d0f14),
            bg_elevated: rgb(0x1c2029),
            bg_hover: rgb(0x242a36),
            bg_selected: rgb(0x22324d),
            bg_code: rgb(0x171b24),
            bg_input: rgb(0x0e1015),
            border_subtle: rgb(0x242935),
            border_strong: rgb(0x363e50),
            text_primary: rgb(0xeaf0f7),
            text_secondary: rgb(0xb5bfd0),
            text_muted: rgb(0x788399),
            accent_primary: rgb(0x63a1ff),
            accent_soft: rgba(0x63a1ff26),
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
        }
    }

    pub fn light() -> Self {
        Self {
            mode: ThemeMode::Light,
            bg_canvas: rgb(0xffffff),
            bg_sidebar: rgb(0xf5f6f9),
            bg_rail: rgb(0xebeef4),
            bg_elevated: rgb(0xfafbfc),
            bg_hover: rgb(0xe6eaf1),
            bg_selected: rgb(0xdbeafe),
            bg_code: rgb(0xf1f3f7),
            bg_input: rgb(0xffffff),
            border_subtle: rgb(0xe2e6ee),
            border_strong: rgb(0xc5cedc),
            text_primary: rgb(0x0f172a),
            text_secondary: rgb(0x334155),
            text_muted: rgb(0x64748b),
            accent_primary: rgb(0x2563eb),
            accent_soft: rgba(0x2563eb1c),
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
        }
    }

    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self::dark(),
            ThemeMode::Light => Self::light(),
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
        h.a = if self.mode == ThemeMode::Dark { 0.17 } else { 0.13 };
        h
    }
}
