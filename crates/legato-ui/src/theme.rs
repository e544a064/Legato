use crate::paint::{Color, TextStyle};

pub const SIDEBAR_WIDTH: f32 = 236.0;
pub const BOTTOM_HEIGHT: f32 = 116.0;
pub const MOBILE_NAV_HEIGHT: f32 = 64.0;
pub const MOBILE_PLAYER_HEIGHT: f32 = 118.0;
pub const MIN_WINDOW_WIDTH: f64 = 940.0;
pub const MIN_WINDOW_HEIGHT: f64 = 620.0;
pub const DEFAULT_WINDOW_WIDTH: f64 = 1180.0;
pub const DEFAULT_WINDOW_HEIGHT: f64 = 760.0;

pub const BG: Color = Color::hex(0x1c1c1f);
pub const SIDEBAR_BG: Color = Color::hex(0x252529);
pub const BOTTOM_BG: Color = Color::hex(0x18181b);
pub const ELEVATED: Color = Color::hex(0x2c2c31);
pub const INPUT_BG: Color = Color::hex(0x232327);
pub const BORDER: Color = Color::hex(0x36363c);
pub const BORDER_SOFT: Color = Color::hex(0x2c2c31);
pub const TEXT: Color = Color::hex(0xf2eee6);
pub const TEXT_SECONDARY: Color = Color::hex(0xb9b4ac);
pub const TEXT_MUTED: Color = Color::hex(0x97938c);
pub const TEXT_FAINT: Color = Color::hex(0x7b7873);
pub const ACCENT: Color = Color::hex(0xe3b15f);
pub const ACCENT_BRIGHT: Color = Color::hex(0xf5c977);
pub const ACCENT_DARK: Color = Color::hex(0x1f1a10);
pub const ACCENT_SOFT: Color = Color::alpha(0xe3b15f, 0.14);
pub const HOVER: Color = Color::alpha(0xffffff, 0.055);
pub const HOVER_STRONG: Color = Color::alpha(0xffffff, 0.09);
pub const DANGER: Color = Color::hex(0xe07d6d);
pub const DANGER_SOFT: Color = Color::alpha(0xe07d6d, 0.12);
pub const SUCCESS: Color = Color::hex(0x86c392);
pub const SUCCESS_SOFT: Color = Color::alpha(0x86c392, 0.12);
pub const INFO_SOFT: Color = Color::alpha(0xe3b15f, 0.12);

pub fn w400() -> u16 {
	400
}

pub fn w500() -> u16 {
	500
}

pub fn w600() -> u16 {
	600
}

pub fn w700() -> u16 {
	700
}

pub fn style(size: f32, weight: u16, color: Color) -> TextStyle {
	TextStyle { size, weight, color }
}
