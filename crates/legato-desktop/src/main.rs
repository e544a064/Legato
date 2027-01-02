#![allow(unused_parens)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(feature = "desktop")]
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use legato_engine::model::AppSnapshot;
use legato_engine::{EngineConfig, EngineHandle};
use legato_ui::{
	CursorKind,
	KeyInput,
	Ui,
	UiInput,
	UiLayout,
	UiMouseButton,
	WINDOW_TITLE,
};
#[cfg(feature = "desktop")]
use legato_ui::PlatformRequest;
#[cfg(not(feature = "portmaster"))]
use legato_ui::{
	DEFAULT_WINDOW_HEIGHT,
	DEFAULT_WINDOW_WIDTH,
	MIN_WINDOW_HEIGHT,
	MIN_WINDOW_WIDTH,
};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{CursorIcon, Icon, Window, WindowId};

#[cfg(feature = "desktop")]
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
#[cfg(feature = "desktop")]
use tray_icon::{
	Icon as TrayIconGlyph,
	MouseButton as TrayMouseButton,
	MouseButtonState as TrayMouseButtonState,
	TrayIcon,
	TrayIconBuilder,
	TrayIconEvent,
};

const WINDOW_ICON_RGBA: &[u8] = include_bytes!("../resources/icon-256.rgba");
const WINDOW_ICON_SIZE: u32 = 256;
#[cfg(feature = "desktop")]
const TRAY_ICON_RGBA: &[u8] = include_bytes!("../resources/icon-tray.rgba");
#[cfg(feature = "desktop")]
const TRAY_ICON_SIZE: u32 = 32;
#[cfg(feature = "desktop")]
const TRAY_SHOW_ID: &str = "legato.show";
#[cfg(feature = "desktop")]
const TRAY_QUIT_ID: &str = "legato.quit";

#[cfg(any(target_os = "windows", target_os = "linux"))]
mod single_instance;

#[cfg(feature = "portmaster")]
mod backlight {
	use std::fs;
	use std::path::{Path, PathBuf};

	pub(super) struct Backlight {
		path: PathBuf,
		saved: Option<String>,
	}

	impl Backlight {
		pub(super) fn discover() -> Option<Self> {
			if let Ok(path) = std::env::var("LEGATO_BACKLIGHT_PATH") {
				if !path.is_empty() && fs::read_to_string(&path).is_ok() {
					return Some(Self {
						path: PathBuf::from(path),
						saved: None,
					});
				}
			}
			let path = discover_in(
				Path::new("/sys/class/backlight"),
				&[
					Path::new("/sys/class/disp/disp/attr/lcdbl"),
					Path::new("/sys/devices/virtual/disp/disp/attr/lcdbl"),
				],
			)?;
			Some(Self { path, saved: None })
		}

		pub(super) fn path(&self) -> &Path {
			&self.path
		}

		pub(super) fn turn_off(&mut self) -> Result<(), String> {
			if self.saved.is_some() {
				return Ok(());
			}
			let value = fs::read_to_string(&self.path)
			. map_err(|error| format!("read {}: {error}", self.path.display()))?;
			let value = value.trim().to_string();
			if value.is_empty() {
				return Err(format!("backlight file {} is empty", self.path.display()));
			}
			fs::write(&self.path, "0")
			. map_err(|error| format!("write {}: {error}", self.path.display()))?;
			self.saved = Some(value);
			Ok(())
		}

		pub(super) fn restore(&mut self) {
			let Some(value) = self.saved.take() else {
				return;
			};
			if let Err(error) = fs::write(&self.path, value) {
				log::warn!(
					"could not restore backlight {}: {error}",
					self.path.display(),
				);
			}
		}
	}

	impl Drop for Backlight {
		fn drop(&mut self) {
			self.restore();
		}
	}

	fn discover_in(backlight_root: &Path, fallbacks: &[&Path]) -> Option<PathBuf> {
		let mut directories = (
			fs::read_dir(backlight_root)
			. ok()?
			. filter_map(|entry| entry.ok().map(|entry| entry.path()))
			. collect::<Vec<_>>()
		);
		directories.sort();
		for directory in directories {
			let brightness = directory.join("brightness");
			if fs::read_to_string(&brightness).is_ok() {
				return Some(brightness);
			}
		}
		fallbacks
		. iter()
		. find(|path| fs::read_to_string(path).is_ok())
		. map(|path| path.to_path_buf())
	}

	#[cfg(test)]
	mod tests {
		use super::*;
		use std::time::{SystemTime, UNIX_EPOCH};

		fn temp_dir(label: &str) -> PathBuf {
			let unique = SystemTime::now()
			. duration_since(UNIX_EPOCH)
			.unwrap()
			.as_nanos();
			let path = std::env::temp_dir().join(format!(
				"legato-backlight-{label}-{}-{unique}",
				std::process::id(),
			));
			fs::create_dir_all(&path).unwrap();
			path
		}

		#[test]
		fn discovers_backlight_brightness_and_restores_it() {
			let root = temp_dir("restore");
			let device = root.join("pwm-backlight");
			fs::create_dir_all(&device).unwrap();
			let brightness = device.join("brightness");
			fs::write(&brightness, "42\n").unwrap();

			let path = discover_in(&root, &[]).unwrap();
			assert_eq!(path, brightness);
			let mut backlight = Backlight {
				path,
				saved: None,
			};
			backlight.turn_off().unwrap();
			assert_eq!(fs::read_to_string(&brightness).unwrap(), "0");
			backlight.restore();
			assert_eq!(fs::read_to_string(&brightness).unwrap().trim(), "42");
			fs::remove_dir_all(root).unwrap();
		}

		#[test]
		fn falls_back_to_allwinner_lcd_backlight() {
			let root = temp_dir("fallback");
			let lcdbl = root.join("lcdbl");
			fs::write(&lcdbl, "128\n").unwrap();
			assert_eq!(discover_in(&root, &[&lcdbl]).unwrap(), lcdbl);
			fs::remove_dir_all(root).unwrap();
		}
	}
}

fn window_icon() -> Option<Icon> {
	match Icon::from_rgba(WINDOW_ICON_RGBA.to_vec(), WINDOW_ICON_SIZE, WINDOW_ICON_SIZE) {
		Ok(icon) => Some(icon),
		Err(error) => {
			log::warn!("could not create the window icon: {error}");
			None
		}
	}
}

enum UserEvent {
	Snapshot(Arc<AppSnapshot>),
	#[cfg(feature = "desktop")]
	Tray(TrayIconEvent),
	#[cfg(feature = "desktop")]
	Menu(MenuEvent),
	#[cfg(feature = "desktop")]
	FolderPicked(Option<PathBuf>),
	#[cfg(feature = "portmaster")]
	Quit,
	ShowWindow,
}

#[cfg(feature = "desktop")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrayMenuAction {
	Show,
	Quit,
	Ignore,
}

#[cfg(feature = "desktop")]
fn tray_click_opens_window(
	button: TrayMouseButton,
	button_state: TrayMouseButtonState,
) -> bool {
	matches!(button, TrayMouseButton::Left)
	&& matches!(button_state, TrayMouseButtonState::Up)
}

#[cfg(feature = "desktop")]
fn tray_double_click_opens_window(button: TrayMouseButton) -> bool {
	matches!(button, TrayMouseButton::Left)
}

#[cfg(feature = "desktop")]
fn tray_menu_action(
	event: &MenuEvent,
	show_id: Option<&MenuId>,
	quit_id: Option<&MenuId>,
) -> TrayMenuAction {
	if quit_id.is_some_and(|id| id == &event.id) {
		TrayMenuAction::Quit
	} else if show_id.is_some_and(|id| id == &event.id) {
		TrayMenuAction::Show
	} else {
		TrayMenuAction::Ignore
	}
}

struct Gpu {
	surface: wgpu::Surface<'static>,
	device: wgpu::Device,
	queue: wgpu::Queue,
	config: wgpu::SurfaceConfiguration,
	// The GL backend's EGL display belongs to the instance. Keep it alive
	// after surface and adapter creation and drop it last.
	_instance: Option<wgpu::Instance>,
}

struct App {
	engine: EngineHandle,
	snapshot: Arc<AppSnapshot>,
	window: Option<Arc<Window>>,
	gpu: Option<Gpu>,
	ui: Option<Ui>,
	cursor_position: (f32, f32),
	modifiers: ModifiersState,
	#[cfg(feature = "portmaster")]
	locked: bool,
	#[cfg(feature = "portmaster")]
	suppress_input_until_modifiers_clear: bool,
	#[cfg(feature = "portmaster")]
	backlight: Option<backlight::Backlight>,
	last_cursor_icon: Option<CursorIcon>,
	clipboard: Option<arboard::Clipboard>,
	#[cfg(feature = "desktop")]
	tray_icon: Option<TrayIcon>,
	#[cfg(feature = "desktop")]
	tray_show_id: Option<MenuId>,
	#[cfg(feature = "desktop")]
	tray_quit_id: Option<MenuId>,
	proxy: EventLoopProxy<UserEvent>,
	#[cfg(feature = "desktop")]
	pick_folder_open: bool,
	show_requested: bool,
}

impl App {
	fn new(engine: EngineHandle, proxy: EventLoopProxy<UserEvent>) -> Self {
		let snapshot = engine.latest();
		#[cfg(feature = "portmaster")]
		let backlight = backlight::Backlight::discover();
		#[cfg(feature = "portmaster")]
		match &backlight {
			Some(backlight) => {
				log::info!("backlight control: {}", backlight.path().display());
			}
			None => {
				log::warn!("no backlight brightness control found; screen-off disabled");
			}
		}
		Self {
			engine,
			snapshot,
			window: None,
			gpu: None,
			ui: None,
			cursor_position: (0.0, 0.0),
			modifiers: ModifiersState::empty(),
			#[cfg(feature = "portmaster")]
			locked: false,
			#[cfg(feature = "portmaster")]
			suppress_input_until_modifiers_clear: false,
			#[cfg(feature = "portmaster")]
			backlight,
			last_cursor_icon: None,
			clipboard: None,
			#[cfg(feature = "desktop")]
			tray_icon: None,
			#[cfg(feature = "desktop")]
			tray_show_id: None,
			#[cfg(feature = "desktop")]
			tray_quit_id: None,
			proxy,
			#[cfg(feature = "desktop")]
			pick_folder_open: false,
			show_requested: false,
		}
	}

	#[cfg(feature = "desktop")]
	fn install_tray(&mut self) -> Result<()> {
		if self.tray_icon.is_some() {
			return Ok(());
		}
		let show_item = MenuItem::with_id(TRAY_SHOW_ID, "Show Legato", true, None);
		let quit_item = MenuItem::with_id(TRAY_QUIT_ID, "Quit Legato", true, None);
		let separator = PredefinedMenuItem::separator();
		let menu = Menu::new();
		menu
		. append(&show_item)
		. map_err(|error| anyhow!("could not build tray menu: {error}"))?;
		menu
		. append(&separator)
		. map_err(|error| anyhow!("could not build tray menu: {error}"))?;
		menu
		. append(&quit_item)
		. map_err(|error| anyhow!("could not build tray menu: {error}"))?;
		let icon = (
			TrayIconGlyph::from_rgba(TRAY_ICON_RGBA.to_vec(), TRAY_ICON_SIZE, TRAY_ICON_SIZE)
			. map_err(|error| anyhow!("could not create tray icon: {error}"))?
		);
		let tray = (
			TrayIconBuilder::new()
			. with_tooltip(WINDOW_TITLE)
			. with_icon(icon)
			. with_menu(Box::new(menu))
			. with_menu_on_left_click(false)
			. with_menu_on_right_click(true)
			. build()
			. map_err(|error| anyhow!("could not create tray icon: {error}"))?
		);
		self.tray_show_id = Some(show_item.id().clone());
		self.tray_quit_id = Some(quit_item.id().clone());
		self.tray_icon = Some(tray);
		Ok(())
	}

	fn show_window(&mut self) {
		let Some(window) = &self.window else {
			return;
		};
		window.set_visible(true);
		window.set_minimized(false);
		window.focus_window();
		window.request_redraw();
	}

	fn request_show_window(&mut self) {
		if self.window.is_some() {
			self.show_window();
		} else {
			self.show_requested = true;
		}
	}

	#[cfg(feature = "desktop")]
	fn hide_window(&self) {
		if let Some(window) = &self.window {
			window.set_visible(false);
		}
	}

	fn input_locked(&self) -> bool {
		#[cfg(feature = "portmaster")]
		{
			self.locked
		}
		#[cfg(not(feature = "portmaster"))]
		{
			false
		}
	}

	#[cfg(feature = "portmaster")]
	fn reset_ui_input_state(&mut self) {
		if let Some(ui) = self.ui.as_mut() {
			ui.handle_input(UiInput::Modifiers {
				ctrl: false,
				shift: false,
				alt: false,
			});
			ui.handle_input(UiInput::PointerLeft);
			ui.handle_input(UiInput::FocusLost);
		}
	}

	#[cfg(feature = "portmaster")]
	fn set_input_locked(&mut self, locked: bool) {
		if self.locked == locked {
			return;
		}
		self.locked = locked;
		if locked {
			self.suppress_input_until_modifiers_clear = false;
			log::info!("PortMaster input lock: locked");
			if let Some(ui) = self.ui.as_mut() {
				ui.set_lock_screen(true);
			}
			self.reset_ui_input_state();
			// Paint the lock screen before trying to turn off the panel, so a
			// failed backlight write still leaves a clean lock screen instead of
			// stale playback UI.
			self.render();
			if let Some(backlight) = self.backlight.as_mut() {
				match backlight.turn_off() {
					Ok(()) => {
						log::info!("backlight turned off");
					}
					Err(error) => {
						log::warn!("could not turn off backlight: {error}");
					}
				}
			} else {
				log::warn!("backlight control unavailable; screen stays on");
			}
		} else {
			log::info!("PortMaster input lock: unlocked");
			self.suppress_input_until_modifiers_clear = true;
			if let Some(ui) = self.ui.as_mut() {
				ui.set_lock_screen(false);
			}
			self.reset_ui_input_state();
			// Present the unlocked frame while the panel is still dark, then
			// restore the backlight so the lock screen does not flash on wake.
			self.render();
			if let Some(backlight) = self.backlight.as_mut() {
				backlight.restore();
			}
			if let Some(window) = &self.window {
				window.request_redraw();
			}
		}
	}

	fn quit(&mut self, event_loop: &ActiveEventLoop) {
		#[cfg(feature = "desktop")]
		self.tray_icon.take();
		#[cfg(feature = "portmaster")]
		if let Some(backlight) = self.backlight.as_mut() {
			backlight.restore();
		}
		self.engine.shutdown();
		event_loop.exit();
	}

	#[cfg(feature = "desktop")]
	fn handle_tray_event(&mut self, event: TrayIconEvent) {
		match event {
			TrayIconEvent::Click { button, button_state, .. } => {
				if tray_click_opens_window(button, button_state) {
					self.show_window();
				}
			}
			TrayIconEvent::DoubleClick { button, .. } => {
				if tray_double_click_opens_window(button) {
					self.show_window();
				}
			}
			_ => {}
		}
	}

	#[cfg(feature = "desktop")]
	fn handle_menu_event(&mut self, event_loop: &ActiveEventLoop, event: MenuEvent) {
		let action = tray_menu_action(
			&event,
			self.tray_show_id.as_ref(),
			self.tray_quit_id.as_ref(),
		);
		match action {
			TrayMenuAction::Show => self.show_window(),
			TrayMenuAction::Quit => self.quit(event_loop),
			TrayMenuAction::Ignore => {}
		}
	}

	fn create_gpu(window: Arc<Window>) -> Result<Gpu> {
		let size = window.inner_size();
		let width = size.width.max(1);
		let height = size.height.max(1);
		// Vulkan is tried first on Windows because wgpu 22's DX12 backend logs an
		// initial swapchain state validation error on the first frame. DX12 is
		// still available as a fallback for systems without a Vulkan driver.
		let backend_override = match std::env::var("LEGATO_WGPU_BACKEND") {
			Ok(value) if matches!(value.as_str(), "gl" | "gles" | "opengl") => {
				Some(wgpu::Backends::GL)
			}
			Ok(value) if matches!(value.as_str(), "vulkan" | "vk") => {
				Some(wgpu::Backends::VULKAN)
			}
			Ok(value) if !value.is_empty() => {
				log::warn!("ignoring unknown LEGATO_WGPU_BACKEND value {value:?}");
				None
			}
			_ => None,
		};
		let backend_candidates: Vec<wgpu::Backends> = if let Some(backends) = backend_override {
			vec![backends]
		} else if cfg!(target_os = "windows") {
			vec![wgpu::Backends::VULKAN, wgpu::Backends::DX12]
		} else if cfg!(target_os = "macos") {
			vec![wgpu::Backends::METAL]
		} else {
			vec![wgpu::Backends::VULKAN, wgpu::Backends::GL]
		};
		let mut selected: Option<(
			wgpu::Instance,
			wgpu::Surface<'static>,
			wgpu::Adapter,
		)> = None;
		let mut last_error = String::from("no graphics backend was available");
		for backends in &backend_candidates {
			log::info!("initializing wgpu backend {backends:?}");
			let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
				backends: *backends,
				..Default::default()
			});
			let surface = match instance.create_surface(window.clone()) {
				Ok(surface) => surface,
				Err(error) => {
					log::warn!("could not create wgpu surface with {backends:?}: {error}");
					last_error = format!(
						"could not create the rendering surface with {backends:?}: {error}",
					);
					continue;
				}
			};
			log::info!("wgpu surface created with {backends:?}; requesting adapter");
			let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
				power_preference: wgpu::PowerPreference::LowPower,
				compatible_surface: Some(&surface),
				force_fallback_adapter: false,
			}));
			if let Some(adapter) = adapter {
				selected = Some((instance, surface, adapter));
				break;
			}
			log::warn!("no suitable wgpu adapter found with {backends:?}");
			last_error = format!("no suitable GPU adapter was found with {backends:?}");
		}
		let (instance, surface, adapter) = selected.ok_or_else(|| anyhow!("{last_error}"))?;
		let adapter_info = adapter.get_info();
		log::info!(
			"using wgpu backend {:?}, adapter {:?} ({:?})",
			adapter_info.backend,
			adapter_info.name,
			adapter_info.device_type,
		);
		// Request the limits the adapter actually supports. wgpu's default
		// limits require 8 storage buffers per shader stage, while GLES 3.2
		// devices such as Mali-G31 commonly expose only 4.
		let limits = adapter.limits();
		log::info!("requesting wgpu device with adapter limits");
		let (device, queue) = match pollster::block_on(adapter.request_device(
			&wgpu::DeviceDescriptor {
				label: Some("legato device"),
				required_features: wgpu::Features::empty(),
				required_limits: limits,
				memory_hints: wgpu::MemoryHints::default(),
			},
			None,
		)) {
			Ok(pair) => pair,
			Err(error) => {
				log::error!("could not create the GPU device: {error}");
				return Err(anyhow!("could not create the GPU device: {error}"));
			}
		};
		log::info!("wgpu device created; querying surface capabilities");
		let capabilities = surface.get_capabilities(&adapter);
		log::info!(
			"surface capabilities: formats={:?}, alpha_modes={:?}, present_modes={:?}",
			capabilities.formats,
			capabilities.alpha_modes,
			capabilities.present_modes,
		);
		// UI colors are authored in sRGB display values, so prefer a non-sRGB
		// surface format to write them without an extra transfer function.
		let format = capabilities
		. formats
		. iter()
		. copied()
		. find(
			|format| matches!(
				format,
				wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm,
			),
		)
		. or_else(|| capabilities.formats.first().copied())
		. ok_or_else(|| {
			log::error!("the rendering surface has no supported formats");
			anyhow!("the rendering surface has no supported formats")
		})?;
		let alpha_mode = (
			capabilities
			. alpha_modes
			. iter()
			. copied()
			. find(|mode| *mode == wgpu::CompositeAlphaMode::Opaque)
			. unwrap_or(capabilities.alpha_modes[0])
		);
		let config = wgpu::SurfaceConfiguration {
			usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
			format,
			width,
			height,
			present_mode: wgpu::PresentMode::Fifo,
			desired_maximum_frame_latency: 1,
			alpha_mode,
			view_formats: vec![],
		};
		log::info!(
			"configuring surface: {}x{} format={:?} alpha_mode={:?} present_mode={:?}",
			config.width,
			config.height,
			config.format,
			config.alpha_mode,
			config.present_mode,
		);
		surface.configure(&device, &config);
		log::info!("wgpu surface configured");
		Ok(Gpu {
			surface,
			device,
			queue,
			config,
			_instance: Some(instance),
		})
	}

	fn resume(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
		let mobile_preview = (
			std::env::var("LEGATO_MOBILE_PREVIEW")
			. is_ok_and(|value| !value.is_empty() && value != "0")
		);
		#[cfg(not(feature = "portmaster"))]
		let attributes = {
			let (default_width, default_height, min_width, min_height) = if mobile_preview {
				(412.0_f64, 915.0_f64, 320.0_f64, 480.0_f64)
			} else {
				(
					DEFAULT_WINDOW_WIDTH,
					DEFAULT_WINDOW_HEIGHT,
					MIN_WINDOW_WIDTH,
					MIN_WINDOW_HEIGHT,
				)
			};
			Window::default_attributes()
			. with_title(WINDOW_TITLE)
			. with_inner_size(LogicalSize::new(default_width, default_height))
			. with_min_inner_size(LogicalSize::new(min_width, min_height))
			. with_window_icon(window_icon())
		};
		#[cfg(feature = "portmaster")]
		let attributes = (
			Window::default_attributes()
			. with_title(WINDOW_TITLE)
			. with_inner_size(LogicalSize::new(720.0_f64, 480.0_f64))
			. with_fullscreen(Some(winit::window::Fullscreen::Borderless(None)))
			. with_decorations(false)
			. with_window_icon(window_icon())
		);
		let window = Arc::new(
			event_loop.create_window(attributes).context("could not create the Legato window")?,
		);
		let _ = window.set_theme(Some(winit::window::Theme::Dark));
		#[cfg(feature = "portmaster")]
		{
			let _ = window.set_cursor_visible(false);
			window.focus_window();
		}
		let gpu = Self::create_gpu(window.clone())?;
		let scale = window.scale_factor();
		let snapshot = self.engine.latest();
		let format = gpu.config.format;
		let mut ui = Ui::new(
			self.engine.clone(),
			snapshot.clone(),
			&gpu.device,
			&gpu.queue,
			format,
			scale,
		);
		ui.set_snapshot(self.snapshot.clone());
		if mobile_preview {
			ui.set_layout(UiLayout::Mobile);
		}
		self.window = Some(window.clone());
		self.gpu = Some(gpu);
		self.ui = Some(ui);
		#[cfg(feature = "desktop")]
		if let Err(error) = self.install_tray() {
			log::warn!("{error:#}");
		}
		if self.show_requested {
			self.show_requested = false;
			self.show_window();
		}
		window.request_redraw();
		Ok(())
	}

	fn resize(&mut self, width: u32, height: u32) {
		if width == 0 || height == 0 {
			return;
		}
		let Some(gpu) = self.gpu.as_mut() else {
			return;
		};
		if gpu.config.width != width || gpu.config.height != height {
			gpu.config.width = width;
			gpu.config.height = height;
			gpu.surface.configure(&gpu.device, &gpu.config);
		}
	}

	fn render(&mut self) {
		let Some(window) = self.window.clone() else {
			return;
		};
		let Some(gpu) = self.gpu.as_mut() else {
			return;
		};
		let Some(ui) = self.ui.as_mut() else {
			return;
		};
		let frame = match gpu.surface.get_current_texture() {
			Ok(frame) => frame,
			Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
				gpu.surface.configure(&gpu.device, &gpu.config);
				window.request_redraw();
				return;
			}
			Err(wgpu::SurfaceError::Timeout) => {
				window.request_redraw();
				return;
			}
			Err(wgpu::SurfaceError::OutOfMemory) => {
				log::error!("the GPU ran out of memory while presenting a frame");
				return;
			}
		};
		let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
		let mut encoder = (
			gpu
			. device
			. create_command_encoder(
				&wgpu::CommandEncoderDescriptor { label: Some("legato frame") },
			)
		);
		ui.paint(&gpu.device, &gpu.queue, &mut encoder, &view, gpu.config.width, gpu.config.height);
		gpu.queue.submit(Some(encoder.finish()));
		frame.present();
		self.update_cursor();
	}

	fn send_ui_input(&mut self, input: UiInput) {
		if self.input_locked() {
			return;
		}
		if let Some(ui) = self.ui.as_mut() {
			ui.handle_input(input);
		}
		self.process_platform_requests();
		self.update_cursor();
		if let Some(window) = &self.window {
			window.request_redraw();
		}
	}

	fn process_platform_requests(&mut self) {
		let requests = (
			self
			. ui
			. as_mut()
			. map(Ui::take_platform_requests)
			. unwrap_or_default()
		);
		for request in requests {
			match request {
				#[cfg(feature = "desktop")]
				PlatformRequest::PickLocalFolder => {
					if self.pick_folder_open {
						continue;
					}
					self.pick_folder_open = true;
					let proxy = self.proxy.clone();
					let spawned = (
						std::thread::Builder::new()
						. name("legato-folder-dialog".to_string())
						. spawn(move || {
							let path = (
								rfd::FileDialog::new()
								. set_title("Choose a music folder")
								. pick_folder()
							);
							let _ = proxy.send_event(UserEvent::FolderPicked(path));
						})
					);
					if let Err(error) = spawned {
						log::warn!("could not open the folder dialog: {error}");
						self.pick_folder_open = false;
					}
				}
				_ => {}
			}
		}
	}

	fn update_cursor(&mut self) {
		let Some(ui) = self.ui.as_ref() else {
			return;
		};
		let icon = match ui.cursor() {
			CursorKind::Default => CursorIcon::Default,
			CursorKind::PointingHand => CursorIcon::Pointer,
			CursorKind::Text => CursorIcon::Text,
			CursorKind::Grabbing => CursorIcon::Grabbing,
		};
		if self.last_cursor_icon != Some(icon) {
			self.last_cursor_icon = Some(icon);
			if let Some(window) = &self.window {
				window.set_cursor(icon);
			}
		}
	}

	fn read_clipboard_text(&mut self) -> Option<String> {
		if self.clipboard.is_none() {
			match arboard::Clipboard::new() {
				Ok(clipboard) => self.clipboard = Some(clipboard),
				Err(error) => {
					log::warn!("could not open the system clipboard: {error}");
					return None;
				}
			}
		}
		let result = self.clipboard.as_mut().map(|clipboard| clipboard.get_text());
		match result {
			Some(Ok(text)) => Some(text),
			Some(Err(arboard::Error::ContentNotAvailable)) => None,
			Some(Err(error)) => {
				log::warn!("could not read text from the system clipboard: {error}");
				// Recreate the handle next time; X11/Wayland clipboard state can be lost.
				self.clipboard = None;
				None
			}
			None => None,
		}
	}

	fn paste_from_clipboard(&mut self) {
		if let Some(text) = self.read_clipboard_text() {
			if !text.is_empty() {
				// The UI ignores Paste when no text field is focused and strips
				// line breaks/control characters before inserting the text.
				self.send_ui_input(UiInput::Paste(text));
			}
		}
	}

	fn handle_key(&mut self, event: &winit::event::KeyEvent) {
		#[cfg(feature = "portmaster")]
		log::info!(
			"key event: logical={:?} physical={:?} repeat={} modifiers={:?}",
			event.logical_key,
			event.physical_key,
			event.repeat,
			self.modifiers,
		);
		#[cfg(feature = "portmaster")]
		if self.locked {
			if !event.repeat && is_portmaster_unlock_chord(&event.logical_key, self.modifiers) {
				self.set_input_locked(false);
			}
			return;
		}
		#[cfg(feature = "portmaster")]
		if self.suppress_input_until_modifiers_clear {
			return;
		}
		#[cfg(feature = "portmaster")]
		if !event.repeat && is_portmaster_lock_chord(&event.logical_key, self.modifiers) {
			self.set_input_locked(true);
			return;
		}
		#[cfg(feature = "portmaster")]
		if !event.repeat && is_portmaster_unlock_chord(&event.logical_key, self.modifiers) {
			return;
		}
		#[cfg(feature = "portmaster")]
		if !event.repeat && is_portmaster_exit_chord(&event.logical_key, self.modifiers) {
			log::info!("PortMaster exit chord pressed");
			let _ = self.proxy.send_event(UserEvent::Quit);
			return;
		}
		if !event.repeat && is_paste_shortcut(event.physical_key, self.modifiers) {
			self.paste_from_clipboard();
			return;
		}
		let key = match &event.logical_key {
			Key::Named(NamedKey::Backspace) => Some(KeyInput::Backspace),
			Key::Named(NamedKey::Delete) => Some(KeyInput::Delete),
			Key::Named(NamedKey::Enter) => Some(KeyInput::Enter),
			Key::Named(NamedKey::Escape) => Some(KeyInput::Escape),
			Key::Named(NamedKey::Tab) => Some(KeyInput::Tab),
			Key::Named(NamedKey::Space) => Some(KeyInput::Space),
			Key::Named(NamedKey::ArrowUp) => Some(KeyInput::Up),
			Key::Named(NamedKey::ArrowDown) => Some(KeyInput::Down),
			Key::Named(NamedKey::ArrowLeft) => Some(KeyInput::Left),
			Key::Named(NamedKey::ArrowRight) => Some(KeyInput::Right),
			Key::Named(NamedKey::Home) => Some(KeyInput::Home),
			Key::Named(NamedKey::End) => Some(KeyInput::End),
			Key::Named(NamedKey::PageUp) => Some(KeyInput::PageUp),
			Key::Named(NamedKey::PageDown) => Some(KeyInput::PageDown),
			Key::Named(NamedKey::F1) => Some(KeyInput::F1),
			Key::Named(NamedKey::F5) => Some(KeyInput::F5),
			Key::Named(NamedKey::ContextMenu) => Some(KeyInput::ContextMenu),
			Key::Character(text) if text == " " => Some(KeyInput::Space),
			Key::Character(text) => Some(KeyInput::Character(text.to_string())),
			_ => None,
		};
		let Some(key) = key else {
			return;
		};
		self.send_ui_input(UiInput::Key {
			key,
			ctrl: self.modifiers.control_key(),
			shift: self.modifiers.shift_key(),
			alt: self.modifiers.alt_key(),
			repeat: event.repeat,
		});
	}
}

impl ApplicationHandler<UserEvent> for App {
	fn resumed(&mut self, event_loop: &ActiveEventLoop) {
		if self.window.is_some() {
			return;
		}
		if let Err(error) = self.resume(event_loop) {
			log::error!("{error:#}");
			event_loop.exit();
		}
	}

	fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
		match event {
			UserEvent::Snapshot(snapshot) => {
				self.snapshot = snapshot.clone();
				if let Some(ui) = self.ui.as_mut() {
					ui.set_snapshot(snapshot);
				}
				if let Some(window) = &self.window {
					if !self.input_locked() && window.is_visible().unwrap_or(true) {
						window.request_redraw();
					}
				}
			}
			#[cfg(feature = "desktop")]
			UserEvent::Tray(event) => self.handle_tray_event(event),
			#[cfg(feature = "desktop")]
			UserEvent::Menu(event) => self.handle_menu_event(event_loop, event),
			#[cfg(feature = "desktop")]
			UserEvent::FolderPicked(path) => {
				self.pick_folder_open = false;
				if let Some(path) = path {
					let path = path.to_string_lossy().into_owned();
					if !path.is_empty() {
						self.send_ui_input(UiInput::LocalFolderPicked(path));
					}
				}
			}
			#[cfg(feature = "portmaster")]
			UserEvent::Quit => self.quit(event_loop),
			UserEvent::ShowWindow => self.request_show_window(),
		}
	}

	fn window_event(
		&mut self,
		event_loop: &ActiveEventLoop,
		_window_id: WindowId,
		event: WindowEvent,
	) {
		match event {
			WindowEvent::CloseRequested => {
				#[cfg(feature = "desktop")]
				if self.tray_icon.is_some() {
					self.hide_window();
				} else {
					self.quit(event_loop);
				}
				#[cfg(not(feature = "desktop"))]
				self.quit(event_loop);
			}
			WindowEvent::Resized(PhysicalSize { width, height }) => {
				self.resize(width, height);
				if let Some(window) = &self.window {
					window.request_redraw();
				}
			}
			WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
				if let Some(ui) = self.ui.as_mut() {
					ui.set_scale_factor(scale_factor);
				}
				if let Some(window) = self.window.clone() {
					let size = window.inner_size();
					self.resize(size.width, size.height);
					window.request_redraw();
				}
			}
			WindowEvent::RedrawRequested => self.render(),
			WindowEvent::CursorMoved { position, .. } => {
				let scale = (
					self
					. window
					. as_ref()
					. map(|window| window.scale_factor())
					. unwrap_or(1.0)
					. max(0.25)
				);
				let logical = position.to_logical::<f32>(scale);
				self.cursor_position = (logical.x, logical.y);
				self.send_ui_input(UiInput::PointerMoved {
					x: logical.x,
					y: logical.y,
				});
			}
			WindowEvent::CursorLeft { .. } => {
				self.send_ui_input(UiInput::PointerLeft);
			}
			WindowEvent::MouseInput { state, button, .. } => {
				let Some(button) = ui_mouse_button(button) else {
					return;
				};
				let (x, y) = self.cursor_position;
				let input = if state == ElementState::Pressed {
					UiInput::PointerDown { x, y, button }
				} else {
					UiInput::PointerUp { x, y, button }
				};
				self.send_ui_input(input);
			}
			WindowEvent::MouseWheel { delta, .. } => {
				let delta_y = match delta {
					MouseScrollDelta::LineDelta(_, y) => y,
					MouseScrollDelta::PixelDelta(PhysicalPosition { y, .. }) => y as f32 / 54.0,
				};
				let (x, y) = self.cursor_position;
				self.send_ui_input(UiInput::Wheel { x, y, delta_y });
			}
			WindowEvent::ModifiersChanged(modifiers) => {
				let state = modifiers.state();
				self.modifiers = state;
				#[cfg(feature = "portmaster")]
				log::info!("keyboard modifiers changed: {state:?}");
				#[cfg(feature = "portmaster")]
				if self.locked {
					return;
				}
				#[cfg(feature = "portmaster")]
				if self.suppress_input_until_modifiers_clear {
					if (
						!state.control_key()
						&& !state.shift_key()
						&& !state.alt_key()
					) {
						self.suppress_input_until_modifiers_clear = false;
						log::info!("PortMaster input ready after unlock");
						self.send_ui_input(UiInput::Modifiers {
							ctrl: false,
							shift: false,
							alt: false,
						});
					}
					return;
				}
				self.send_ui_input(UiInput::Modifiers {
					ctrl: state.control_key(),
					shift: state.shift_key(),
					alt: state.alt_key(),
				});
			}
			WindowEvent::KeyboardInput { event, .. } => {
				if event.state == ElementState::Pressed {
					self.handle_key(&event);
				}
			}
			WindowEvent::Ime(Ime::Commit(text)) => {
				self.send_ui_input(UiInput::Text(text));
			}
			WindowEvent::Focused(focused) => {
				#[cfg(feature = "portmaster")]
				log::info!("window focus changed: {focused}");
				if !focused {
					self.send_ui_input(UiInput::FocusLost);
				}
			}
			_ => {}
		}
	}

	fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
		#[cfg(all(feature = "desktop", target_os = "linux"))]
		while gtk::events_pending() {
			gtk::main_iteration_do(false);
		}
		#[cfg(feature = "portmaster")]
		if self.locked {
			event_loop.set_control_flow(ControlFlow::Wait);
			return;
		}
		let visible = (
			self
			. window
			. as_ref()
			. is_none_or(|window| window.is_visible().unwrap_or(true))
		);
		let continuous = visible && self.ui.as_ref().is_some_and(Ui::needs_continuous_redraw);
		let fast = visible && self.ui.as_ref().is_some_and(Ui::fast_animation_active);
		if continuous {
			let frame_ms = if fast { 16 } else { 33 };
			event_loop.set_control_flow(
				ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(frame_ms)),
			);
			if let Some(window) = &self.window {
				window.request_redraw();
			}
		} else if cfg!(target_os = "linux") {
			event_loop.set_control_flow(
				ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(50)),
			);
		} else {
			event_loop.set_control_flow(ControlFlow::Wait);
		}
	}

	fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
		#[cfg(feature = "portmaster")]
		if let Some(backlight) = self.backlight.as_mut() {
			backlight.restore();
		}
		#[cfg(feature = "portmaster")]
		if let Some(instance) = (
			self
			. gpu
			. as_mut()
			. and_then(|gpu| gpu._instance.take())
		) {
			// wgpu-hal 22's GL backend calls eglTerminate while dropping the
			// instance after the internal X11 display is closed, which panics
			// inside khronos-egl. Keep the EGL display alive until process exit
			// so the exit chord can shut down cleanly.
			std::mem::forget(instance);
		}
		self.engine.shutdown();
	}
}

fn ui_mouse_button(button: MouseButton) -> Option<UiMouseButton> {
	match button {
		MouseButton::Left => Some(UiMouseButton::Left),
		MouseButton::Right => Some(UiMouseButton::Right),
		MouseButton::Middle => Some(UiMouseButton::Middle),
		MouseButton::Back => Some(UiMouseButton::Back),
		MouseButton::Forward => Some(UiMouseButton::Forward),
		MouseButton::Other(_) => None,
	}
}

#[cfg(feature = "portmaster")]
fn is_portmaster_chord_modifiers(modifiers: ModifiersState) -> bool {
	modifiers.control_key() && modifiers.shift_key() && !modifiers.alt_key()
}

#[cfg(feature = "portmaster")]
fn is_portmaster_exit_chord(logical_key: &Key, modifiers: ModifiersState) -> bool {
	let is_space = (
		matches!(logical_key, Key::Named(NamedKey::Space))
		|| matches!(logical_key, Key::Character(text) if text == " ")
	);
	is_space && is_portmaster_chord_modifiers(modifiers)
}

#[cfg(feature = "portmaster")]
fn is_portmaster_lock_chord(logical_key: &Key, modifiers: ModifiersState) -> bool {
	is_portmaster_chord_modifiers(modifiers)
	&& matches!(logical_key, Key::Named(NamedKey::Backspace))
}

#[cfg(feature = "portmaster")]
fn is_portmaster_unlock_chord(logical_key: &Key, modifiers: ModifiersState) -> bool {
	is_portmaster_chord_modifiers(modifiers)
	&& matches!(logical_key, Key::Named(NamedKey::Enter))
}

fn is_paste_shortcut(physical_key: PhysicalKey, modifiers: ModifiersState) -> bool {
	let no_alt = !modifiers.alt_key();
	let primary_modifier = if cfg!(target_os = "macos") {
		modifiers.super_key()
	} else {
		modifiers.control_key()
	};
	if matches!(physical_key, PhysicalKey::Code(KeyCode::KeyV)) && primary_modifier && no_alt {
		return true;
	}
	if (
		!cfg!(target_os = "macos")
		&& matches!(physical_key, PhysicalKey::Code(KeyCode::Insert))
		&& modifiers.shift_key()
		&& !modifiers.control_key()
		&& no_alt
	) {
		return true;
	}
	false
}

#[cfg(all(feature = "desktop", target_os = "linux"))]
fn init_tray_backend() {
	if let Err(error) = gtk::init() {
		log::warn!("could not initialize GTK for the tray icon: {error}");
	}
}

#[cfg(not(all(feature = "desktop", target_os = "linux")))]
fn init_tray_backend() {}

fn main() -> Result<()> {
	env_logger::Builder::from_env(
		env_logger::Env::default().default_filter_or(
			"error,legato_engine=info,legato=info",
		),
	)
	. format_timestamp_millis()
	. init();
	let config = EngineConfig::native();
	#[cfg(any(target_os = "windows", target_os = "linux"))]
	let instance_lock = match single_instance::claim(&config.data_dir)? {
		single_instance::InstanceClaim::Owner(lock) => Some(lock),
		single_instance::InstanceClaim::Activated => return Ok(()),
	};
	init_tray_backend();
	let mut event_loop_builder = EventLoop::<UserEvent>::with_user_event();
	#[cfg(all(feature = "portmaster", target_os = "linux"))]
	{
		use winit::platform::x11::EventLoopBuilderExtX11;
		event_loop_builder.with_x11();
	}
	let event_loop = event_loop_builder
	. build()
	. context("could not create the event loop")?;
	event_loop.set_control_flow(ControlFlow::Wait);
	#[cfg(any(target_os = "windows", target_os = "linux"))]
	if let Some(listener) = (
		instance_lock
		. as_ref()
		. and_then(|lock| lock.activation_listener())
	) {
		let show_proxy = event_loop.create_proxy();
		std::thread::spawn(move || {
			while listener.wait() {
				if show_proxy.send_event(UserEvent::ShowWindow).is_err() {
					break;
				}
			}
		});
	}
	let engine_proxy: EventLoopProxy<UserEvent> = event_loop.create_proxy();
	let engine = legato_engine::spawn(config, move |snapshot| {
		let _ = engine_proxy.send_event(UserEvent::Snapshot(snapshot));
	});
	#[cfg(feature = "desktop")]
	{
		let tray_proxy = event_loop.create_proxy();
		TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
			let _ = tray_proxy.send_event(UserEvent::Tray(event));
		}));
		let menu_proxy = event_loop.create_proxy();
		MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
			let _ = menu_proxy.send_event(UserEvent::Menu(event));
		}));
	}
	let app_proxy = event_loop.create_proxy();
	let mut app = App::new(engine, app_proxy);
	event_loop.run_app(&mut app).context("the event loop stopped unexpectedly")?;
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[cfg(feature = "portmaster")]
	#[test]
	fn portmaster_exit_chord_requires_ctrl_shift_and_space() {
		let space = Key::Named(NamedKey::Space);
		let combo = ModifiersState::CONTROL | ModifiersState::SHIFT;
		assert!(is_portmaster_exit_chord(&space, combo));
		assert!(is_portmaster_exit_chord(&Key::Character(" ".into()), combo));
		assert!(!is_portmaster_exit_chord(&space, ModifiersState::CONTROL));
		assert!(!is_portmaster_exit_chord(&space, ModifiersState::SHIFT));
		assert!(!is_portmaster_exit_chord(&space, combo | ModifiersState::ALT));
		assert!(!is_portmaster_exit_chord(&Key::Named(NamedKey::Enter), combo));
	}

	#[cfg(feature = "portmaster")]
	#[test]
	fn portmaster_lock_chords_use_distinct_backspace_and_enter_keys() {
		let combo = ModifiersState::CONTROL | ModifiersState::SHIFT;
		let backspace = Key::Named(NamedKey::Backspace);
		let enter = Key::Named(NamedKey::Enter);
		assert!(is_portmaster_lock_chord(&backspace, combo));
		assert!(is_portmaster_unlock_chord(&enter, combo));
		assert!(!is_portmaster_lock_chord(&enter, combo));
		assert!(!is_portmaster_unlock_chord(&backspace, combo));
		assert!(!is_portmaster_lock_chord(&backspace, ModifiersState::CONTROL));
		assert!(!is_portmaster_lock_chord(&backspace, ModifiersState::SHIFT));
		assert!(!is_portmaster_lock_chord(&backspace, combo | ModifiersState::ALT));
		assert!(!is_portmaster_unlock_chord(&enter, ModifiersState::CONTROL));
		assert!(!is_portmaster_unlock_chord(&enter, ModifiersState::SHIFT));
		assert!(!is_portmaster_unlock_chord(&enter, combo | ModifiersState::ALT));
		assert!(!is_portmaster_lock_chord(&Key::Named(NamedKey::Space), combo));
		assert!(!is_portmaster_unlock_chord(&Key::Named(NamedKey::Space), combo));
	}

	#[cfg(feature = "desktop")]
	#[test]
	fn tray_clicks_open_the_window_only_on_left_click() {
		assert!(tray_click_opens_window(
			TrayMouseButton::Left,
			TrayMouseButtonState::Up,
		));
		assert!(!tray_click_opens_window(
			TrayMouseButton::Left,
			TrayMouseButtonState::Down,
		));
		assert!(!tray_click_opens_window(
			TrayMouseButton::Right,
			TrayMouseButtonState::Up,
		));
		assert!(tray_double_click_opens_window(TrayMouseButton::Left));
		assert!(!tray_double_click_opens_window(TrayMouseButton::Right));
	}

	#[cfg(feature = "desktop")]
	#[test]
	fn tray_menu_actions_map_show_and_quit() {
		let show_id = MenuId::new(TRAY_SHOW_ID);
		let quit_id = MenuId::new(TRAY_QUIT_ID);
		assert_eq!(
			tray_menu_action(
				&MenuEvent { id: show_id.clone() },
				Some(&show_id),
				Some(&quit_id),
			),
			TrayMenuAction::Show,
		);
		assert_eq!(
			tray_menu_action(
				&MenuEvent { id: quit_id.clone() },
				Some(&show_id),
				Some(&quit_id),
			),
			TrayMenuAction::Quit,
		);
		assert_eq!(
			tray_menu_action(
				&MenuEvent { id: MenuId::new("other") },
				Some(&show_id),
				Some(&quit_id),
			),
			TrayMenuAction::Ignore,
		);
	}

	#[test]
	fn mouse_buttons_map_to_ui_buttons() {
		assert_eq!(ui_mouse_button(MouseButton::Left), Some(UiMouseButton::Left));
		assert_eq!(ui_mouse_button(MouseButton::Right), Some(UiMouseButton::Right));
		assert_eq!(ui_mouse_button(MouseButton::Middle), Some(UiMouseButton::Middle));
		assert_eq!(ui_mouse_button(MouseButton::Back), Some(UiMouseButton::Back));
		assert_eq!(ui_mouse_button(MouseButton::Forward), Some(UiMouseButton::Forward));
		assert_eq!(ui_mouse_button(MouseButton::Other(3)), None);
	}

	#[test]
	fn paste_uses_the_platform_primary_modifier() {
		let v = PhysicalKey::Code(KeyCode::KeyV);
		if cfg!(target_os = "macos") {
			assert!(is_paste_shortcut(v, ModifiersState::SUPER));
			assert!(!is_paste_shortcut(v, ModifiersState::CONTROL));
		} else {
			assert!(is_paste_shortcut(v, ModifiersState::CONTROL));
			assert!(!is_paste_shortcut(v, ModifiersState::SUPER));
		}
	}

	#[test]
	fn paste_shortcut_rejects_alt_and_supports_shift_insert_off_macos() {
		let v = PhysicalKey::Code(KeyCode::KeyV);
		assert!(!is_paste_shortcut(v, ModifiersState::CONTROL | ModifiersState::ALT));
		assert!(!is_paste_shortcut(v, ModifiersState::empty()));
		assert!(!is_paste_shortcut(v, ModifiersState::SHIFT));
		let insert = PhysicalKey::Code(KeyCode::Insert);
		if cfg!(target_os = "macos") {
			assert!(!is_paste_shortcut(insert, ModifiersState::SHIFT));
		} else {
			assert!(is_paste_shortcut(insert, ModifiersState::SHIFT));
			assert!(!is_paste_shortcut(insert, ModifiersState::SHIFT | ModifiersState::CONTROL));
			assert!(!is_paste_shortcut(insert, ModifiersState::CONTROL));
		}
	}
}
