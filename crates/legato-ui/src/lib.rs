#![allow(unused_parens)]

mod icons;
mod paint;
mod theme;
mod ui;

pub use theme::{DEFAULT_WINDOW_HEIGHT, DEFAULT_WINDOW_WIDTH, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
pub use ui::{
	CursorKind,
	KeyInput,
	PlatformRequest,
	TouchPhase,
	Ui,
	UiInput,
	UiInsets,
	UiLayout,
	UiMouseButton,
	UiScreen,
	TextFieldInfo,
};

pub const WINDOW_TITLE: &str = "Legato";
