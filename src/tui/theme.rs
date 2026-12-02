//! Terminal palette and OSC 10/11 blended color theme support for the TUI.

use ratatui::style::Color;

/// Semantic color palette resolved from terminal foreground/background colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub bg: Color,
    pub surface: Color,
    pub fg: Color,
    pub muted: Color,
    pub accent: Color,
    pub good: Color,
    pub warn: Color,
    pub bad: Color,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            bg: Color::Reset,
            surface: Color::DarkGray,
            fg: Color::Reset,
            muted: Color::Gray,
            accent: Color::Cyan,
            good: Color::Green,
            warn: Color::Yellow,
            bad: Color::Red,
        }
    }
}
