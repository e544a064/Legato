use std::sync::Arc;
use std::time::Instant;

use legato_engine::model::{AppSnapshot, ExplorerEntry, ExplorerLocation, Notice, NoticeKind};

use super::forward::{
	BACKWARD_DIRECTION,
	PreviewState,
	TransitionStyle,
	loading_indicator_fade,
	loading_indicator_offset,
	tab_slide_offsets,
	transition_layer_offsets,
	transition_scales,
};
use super::{
	Action,
	ActiveInteraction,
	Align,
	BackTarget,
	CachedExplorerView,
	ContextMenu,
	CursorKind,
	FocusZone,
	Hotspot,
	Layout,
	MainView,
	OverscrollState,
	Rect,
	QueueMenu,
	ScrollArea,
	ScrollTarget,
	ScrollbarGeometry,
	SidebarItem,
	TextFieldMenu,
	TooltipTarget,
	Ui,
	UiLayout,
	ModifierHintKind,
	active_modifier_hints,
	autoscroll_velocity,
	explorer_active_section,
	explorer_bubble_rect,
	explorer_letter_markers,
	explorer_letter_sections,
	explorer_rail_width,
	scrollbar_hit_rect,
	scrollbar_thumb_metrics,
	EXPLORER_BUBBLE_RADIUS,
};
use crate::icons::{self, Icon};
use crate::paint::{Color, TextStyle};
use crate::theme::{self, style, w400, w500, w600, w700};

mod bottom;
mod explorer;
mod mobile;
mod queue;
mod settings;
mod sources;

pub const EXPLORER_ROW_HEIGHT: f32 = 46.0;
pub const QUEUE_ROW_HEIGHT: f32 = 58.0;
const KEEP_AWAKE_BUTTON_SIZE: f32 = 36.0;
const KEEP_AWAKE_BUTTON_RIGHT_MARGIN: f32 = 24.0;
const KEEP_AWAKE_BUTTON_GAP: f32 = 10.0;
pub(super) const KEEP_AWAKE_HEADER_RESERVE: f32 = KEEP_AWAKE_BUTTON_SIZE + KEEP_AWAKE_BUTTON_GAP;
const CONTEXT_MENU_WIDTH: f32 = 210.0;
const CONTEXT_MENU_HEADER_HEIGHT: f32 = 36.0;
const CONTEXT_MENU_ITEM_HEIGHT: f32 = 36.0;
const OVERLAY_OCCLUDER_MARGIN: f32 = 7.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct RowHighlightStyle {
	pub fill: Option<Color>,
	pub accent_bar: bool,
	pub outline: bool,
}

pub(super) fn explorer_row_rect(list_rect: Rect, scroll: f32, index: usize) -> Rect {
	let row_y = list_rect.y - scroll + index as f32 * EXPLORER_ROW_HEIGHT;
	Rect::new(
		list_rect.x + 4.0,
		row_y + 1.0,
		list_rect.w - 12.0,
		EXPLORER_ROW_HEIGHT - 2.0,
	)
}

pub(super) fn explorer_track_action_rects(row: Rect, mobile: bool) -> [Rect; 4] {
	let button_size = if mobile { 38.0 } else { 30.0 };
	let mut button_x = row.right() - 6.0 - button_size * 4.0;
	let y = row.y + (row.h - button_size) * 0.5;
	std::array::from_fn(|_| {
		let rect = Rect::new(button_x, y, button_size, button_size);
		button_x += button_size;
		rect
	})
}

pub(super) fn explorer_more_button_rect(row: Rect, mobile: bool) -> Rect {
	explorer_track_action_rects(row, mobile)[3]
}

pub(super) fn queue_row_rect(
	main: Rect,
	rows_top: f32,
	row_height: f32,
	scroll: f32,
	index: usize,
) -> Rect {
	let list_x = main.x + 16.0;
	let list_w = (main.w - 32.0).max(10.0);
	let row_y = rows_top - scroll + index as f32 * row_height;
	Rect::new(list_x + 4.0, row_y + 2.0, list_w - 14.0, row_height - 4.0)
}

pub(super) fn queue_more_button_rect(row: Rect) -> Rect {
	Rect::new(
		row.right() - 32.0,
		row.y + (row.h - 34.0) * 0.5,
		26.0,
		34.0,
	)
}

pub(super) fn queue_desktop_actions_rect(row: Rect) -> Rect {
	Rect::new(
		row.right() - 36.0,
		row.y + (row.h - 30.0) * 0.5,
		30.0,
		30.0,
	)
}

pub(super) fn popup_anchor_from_rect(rect: Rect) -> (f32, f32) {
	(rect.x + rect.w * 0.5, rect.y + rect.h * 0.5)
}

pub(super) fn row_highlight_style(
	hovered: bool,
	selected: bool,
	active: bool,
	focused: bool,
	active_accent_bar: bool,
) -> RowHighlightStyle {
	let fill = if active {
		Some(theme::ACCENT_SOFT)
	} else if selected || focused {
		Some(theme::HOVER_STRONG)
	} else if hovered {
		Some(theme::HOVER)
	} else {
		None
	};
	RowHighlightStyle {
		fill,
		accent_bar: active && active_accent_bar,
		outline: focused,
	}
}

#[derive(Clone, Debug)]
struct ViewTransition {
	progress: f32,
	direction: f32,
	incoming: PreviewState,
	outgoing: PreviewState,
	style: TransitionStyle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuRowTone {
	Normal,
	Accent,
	Danger,
}

impl Ui {
	pub fn paint(
		&mut self,
		device: &wgpu::Device,
		queue: &wgpu::Queue,
		encoder: &mut wgpu::CommandEncoder,
		target: &wgpu::TextureView,
		width_px: u32,
		height_px: u32,
	) {
		if width_px == 0 || height_px == 0 {
			return;
		}
		let now = Instant::now();
		self.advance_touch(now);
		self.advance_autoscroll(now);
		self.advance_overscroll(now);
		self.advance_scrollbar_growth(now);
		self.advance_explorer_index(now);
		self.advance_back_gesture(now);
		self.advance_forward_transition(now);
		self.advance_settings_tabs_scroll(now);
		let snapshot = self.snapshot.clone();
		let scale = self.scale_factor.max(0.25) as f32;
		let width = width_px as f32 / scale;
		let height = height_px as f32 / scale;
		let mobile = self.layout_mode == UiLayout::Mobile;
		let layout = if mobile {
			let insets = self.insets;
			let nav_height = theme::MOBILE_NAV_HEIGHT + insets.bottom;
			let nav = Rect::new(0.0, height - nav_height, width, nav_height);
			let player_height = theme::MOBILE_PLAYER_HEIGHT;
			let player = Rect::new(
				0.0,
				(nav.y - player_height).max(insets.top),
				width,
				player_height.min((nav.y - insets.top).max(0.0)),
			);
			Layout {
				width,
				height,
				sidebar: Rect::default(),
				main: Rect::new(
					insets.left,
					insets.top,
					(width - insets.left - insets.right).max(0.0),
					(player.y - insets.top).max(0.0),
				),
				bottom: Rect::default(),
				player,
				nav,
				mobile: true,
			}
		} else {
			let content_height = (height - theme::BOTTOM_HEIGHT).max(0.0);
			Layout {
				width,
				height,
				sidebar: Rect::new(0.0, 0.0, theme::SIDEBAR_WIDTH, content_height),
				main: Rect::new(
					theme::SIDEBAR_WIDTH,
					0.0,
					(width - theme::SIDEBAR_WIDTH).max(0.0),
					content_height,
				),
				bottom: Rect::new(0.0, content_height, width, theme::BOTTOM_HEIGHT.min(height)),
				player: Rect::default(),
				nav: Rect::default(),
				mobile: false,
			}
		};
		self.layout = layout;
		self.hotspots.clear();
		self.scroll_areas.clear();
		self.scrollbars.clear();
		self.next_hotspot_id = 1;
		self.seek_rect = Rect::default();
		self.volume_rect = Rect::default();
		self.queue_geometry = None;
		self.explorer_list_rect = Rect::default();
		self.hint_geometry = Default::default();

		self.painter.begin_frame(queue, width, height, scale, width_px, height_px);
		if self.lock_screen {
			self.painter.set_text_occluders(Vec::new());
			self.draw_lock_screen(&layout);
			self.painter.paint(device, queue, encoder, target);
			return;
		}
		let text_occluders = self.overlay_occluders(&layout, &snapshot, now);
		self.tooltip_targets.clear();
		self.text_fields.clear();
		self.painter.set_text_occluders(text_occluders);
		self.painter.rect(Rect::new(0.0, 0.0, width, height), theme::BG);
		if !layout.mobile {
			self.draw_sidebar(&layout, &snapshot);
		}
		if let Some(transition) = self.view_transition() {
			self.draw_view_transition(&layout, &transition);
		} else if let Some(preview) = (
			self
			. forward_pending
			. as_ref()
			. map(|pending| pending.outgoing.clone())
		) {
			self.draw_view_preview(&layout, &preview);
		} else if (
			self.view == MainView::Explorer
			&& self.active_held_explorer_view().is_some()
		) {
			let held = self.active_held_explorer_view().unwrap();
			self.draw_held_explorer_view(&layout, &snapshot, &held);
		} else {
			match self.view {
				MainView::Queue => self.draw_queue_view(&layout, &snapshot),
				MainView::Sources => self.draw_sources_view(&layout, &snapshot),
				MainView::Explorer => {
					if snapshot.explorer.location.is_some() {
						self.draw_explorer_view(&layout, &snapshot);
					} else {
						self.draw_welcome(&layout, &snapshot);
					}
				}
				MainView::Settings => self.draw_settings_view(&layout, &snapshot),
			}
		}
		self.draw_forward_loading_indicator(&layout, now);
		self.painter.set_foreground_layer(true);
		self.painter.push_clip(layout.main);
		self.draw_autoscroll_marker(&layout);
		if mobile {
			self.draw_keep_awake_toggle(&layout);
		}
		self.painter.pop_clip();
		self.painter.set_foreground_layer(false);
		if layout.mobile {
			self.draw_mobile_player(&layout, &snapshot);
			self.draw_mobile_nav(&layout);
		} else {
			self.draw_bottom_bar(&layout, &snapshot);
			self.draw_modifier_hints(&layout, &snapshot);
		}
		self.painter.set_overlay_layer(true);
		self.draw_overlays(&layout, &snapshot, now);
		self.painter.set_overlay_layer(false);

		let hovered = if self.pointer_inside && self.autoscroll.is_none() {
			self.topmost_hotspot_id(self.pointer.0, self.pointer.1)
		} else {
			None
		};
		self.set_hovered_id(hovered);
		self.painter.paint(device, queue, encoder, target);
	}

	fn draw_lock_screen(&mut self, layout: &Layout) {
		self.painter.rect(
			Rect::new(0.0, 0.0, layout.width, layout.height),
			Color::hex(0x000000),
		);
		let unit = (layout.width.min(layout.height) / 480.0).clamp(0.7, 1.4);
		let tile_size = 96.0 * unit;
		let title_size = 30.0 * unit;
		let heading_size = 16.0 * unit;
		let hint_size = 13.0 * unit;
		let title_h = 38.0 * unit;
		let heading_h = 24.0 * unit;
		let hint_h = 20.0 * unit;
		let gap_tile_title = 18.0 * unit;
		let gap_title_heading = 14.0 * unit;
		let gap_heading_hint = 8.0 * unit;
		let total = (
			tile_size + gap_tile_title + title_h + gap_title_heading
				+ heading_h + gap_heading_hint + hint_h
		);
		let center_x = layout.width * 0.5;
		let mut y = ((layout.height - total) * 0.5).max(12.0);
		let tile = Rect::new(center_x - tile_size * 0.5, y, tile_size, tile_size);
		self.painter.shadow(tile, 24.0 * unit);
		self.painter.rounded_rect_gradient(
			tile,
			24.0 * unit,
			theme::ACCENT_BRIGHT,
			theme::ACCENT,
		);
		icons::draw(
			&mut self.painter,
			center_x,
			y + tile_size * 0.5,
			Icon::CClef,
			tile_size * 0.72,
			theme::ACCENT_DARK,
		);
		y += tile_size + gap_tile_title;
		self.painter.text_in(
			Rect::new(0.0, y, layout.width, title_h),
			"Legato",
			style(title_size, w700(), theme::TEXT),
			Align::Center,
		);
		y += title_h + gap_title_heading;
		self.painter.text_in(
			Rect::new(0.0, y, layout.width, heading_h),
			"Input locked",
			style(heading_size, w600(), theme::TEXT),
			Align::Center,
		);
		y += heading_h + gap_heading_hint;
		self.painter.text_in(
			Rect::new(0.0, y, layout.width, hint_h),
			"Press L + R + A to unlock",
			style(hint_size, w400(), theme::TEXT_SECONDARY),
			Align::Center,
		);
	}

	fn draw_keep_awake_toggle(&mut self, layout: &Layout) {
		if !self.keep_awake_supported || !layout.mobile {
			return;
		}
		let rect = keep_awake_button_rect(layout);
		let id = self.reserve_id();
		let hovered = self.is_hovered(id);
		let active = self.keep_awake;
		let fill = if active {
			if hovered { theme::ACCENT_BRIGHT } else { theme::ACCENT }
		} else if hovered {
			theme::HOVER_STRONG
		} else {
			theme::ELEVATED
		};
		self.painter.rounded_rect(rect, 10.0, fill);
		if !active {
			self.draw_rounded_border(rect, 10.0, theme::BORDER);
		}
		let color = if active {
			theme::ACCENT_DARK
		} else if hovered {
			theme::TEXT
		} else {
			theme::TEXT_SECONDARY
		};
		icons::draw(
			&mut self.painter,
			rect.x + rect.w * 0.5,
			rect.y + rect.h * 0.5,
			Icon::Coffee,
			18.0,
			color,
		);
		self.push_hotspot(id, rect, Action::ToggleKeepAwake, CursorKind::PointingHand);
	}

	fn draw_autoscroll_marker(&mut self, layout: &Layout) {
		let Some(autoscroll) = self.autoscroll else {
			return;
		};
		let (ox, oy) = autoscroll.origin;
		if !layout.main.contains(ox, oy) {
			return;
		}
		let velocity = autoscroll_velocity(autoscroll.pointer.1, autoscroll.origin.1);
		let up_active = velocity < -0.01;
		let down_active = velocity > 0.01;
		let ring = if up_active || down_active {
			theme::ACCENT.with_alpha(0.55)
		} else {
			Color::alpha(0xffffff, 0.16)
		};
		self.painter.circle(ox, oy, 18.0, ring);
		self.painter.circle(ox, oy, 16.5, Color::alpha(0x232327, 0.98));
		let active_color = theme::ACCENT_BRIGHT;
		let muted_color = theme::TEXT_MUTED;
		self.painter.triangle(
			(ox, oy - 11.0),
			(ox - 4.5, oy - 5.0),
			(ox + 4.5, oy - 5.0),
			if up_active { active_color } else { muted_color },
		);
		self.painter.triangle(
			(ox, oy + 11.0),
			(ox - 4.5, oy + 5.0),
			(ox + 4.5, oy + 5.0),
			if down_active { active_color } else { muted_color },
		);
		self.painter.circle(
			ox,
			oy,
			2.4,
			if up_active || down_active {
				active_color
			} else {
				theme::TEXT_SECONDARY
			},
		);
	}

	fn view_transition(&self) -> Option<ViewTransition> {
		if let Some(transition) = self.back_view_transition() {
			return Some(transition);
		}
		let animation = self.forward_animation.as_ref()?;
		Some(ViewTransition {
			progress: animation.progress,
			direction: animation.direction,
			incoming: animation.incoming.clone(),
			outgoing: animation.outgoing.clone(),
			style: animation.style,
		})
	}

	fn back_view_transition(&self) -> Option<ViewTransition> {
		let gesture = self.back_gesture.as_ref()?;
		let progress = gesture.visual_progress;
		let (incoming_view, outgoing_view) = match &gesture.target {
			BackTarget::ExplorerBack { .. } => (MainView::Explorer, MainView::Explorer),
			BackTarget::ExplorerToSources => (MainView::Sources, MainView::Explorer),
			BackTarget::SourcesToQueue => (MainView::Queue, MainView::Sources),
			BackTarget::SettingsToQueue => (MainView::Queue, MainView::Settings),
			_ => return None,
		};
		let outgoing = self.capture_preview(outgoing_view);
		let incoming = match &gesture.target {
			BackTarget::ExplorerBack { .. } => {
				let preview = gesture.explorer_preview.as_ref()?;
				self.preview_with_cached_explorer(preview)
			}
			_ => self.capture_preview(incoming_view),
		};
		let style = if (
			self.layout_mode == UiLayout::Mobile
			&& matches!(
				gesture.target,
				BackTarget::SourcesToQueue | BackTarget::SettingsToQueue
			)
		) {
			TransitionStyle::TabSlide
		} else {
			TransitionStyle::Depth
		};
		Some(ViewTransition {
			progress,
			direction: BACKWARD_DIRECTION,
			incoming,
			outgoing,
			style,
		})
	}

	fn draw_view_transition(&mut self, layout: &Layout, transition: &ViewTransition) {
		let progress = transition.progress.clamp(0.0, 1.0);
		let main = layout.main;
		if main.w <= 20.0 || main.h <= 20.0 {
			return;
		}
		let pivot = (main.x + main.w * 0.5, main.y + main.h * 0.5);
		let (
			outgoing_offset,
			incoming_offset,
			outgoing_scale,
			incoming_scale,
			outgoing_alpha,
			incoming_alpha,
		) = match transition.style {
			TransitionStyle::Depth => {
				let (outgoing_offset, incoming_offset) = (
					transition_layer_offsets(progress, transition.direction, main.w)
				);
				let (outgoing_scale, incoming_scale) = transition_scales(progress);
				(
					outgoing_offset,
					incoming_offset,
					outgoing_scale,
					incoming_scale,
					1.0 - progress,
					progress,
				)
			}
			TransitionStyle::TabSlide => {
				let (outgoing_offset, incoming_offset) = (
					tab_slide_offsets(progress, transition.direction, main.w)
				);
				(outgoing_offset, incoming_offset, 1.0, 1.0, 1.0, 1.0)
			}
		};
		self.painter.push_clip(main);
		if progress > 0.001 {
			self.painter.push_layer(
				incoming_offset,
				0.0,
				incoming_scale,
				pivot,
				incoming_alpha,
			);
			self.draw_view_preview(layout, &transition.incoming);
			self.painter.pop_layer();
		}
		if progress < 0.999 {
			self.painter.push_layer(
				outgoing_offset,
				0.0,
				outgoing_scale,
				pivot,
				outgoing_alpha,
			);
			self.draw_view_preview(layout, &transition.outgoing);
			self.painter.pop_layer();
		}
		self.painter.pop_clip();
	}

	fn draw_forward_loading_indicator(&mut self, layout: &Layout, now: Instant) {
		let Some(pending) = self.forward_pending.as_ref() else {
			return;
		};
		let elapsed_ms = now.saturating_duration_since(pending.started).as_secs_f32() * 1000.0;
		let fade = loading_indicator_fade(elapsed_ms);
		if fade <= 0.001 {
			return;
		}
		let main = layout.main;
		if main.w <= 40.0 {
			return;
		}
		let track = Rect::new(main.x + 16.0, main.y + 8.0, (main.w - 32.0).max(10.0), 2.0);
		self.painter.rounded_rect(track, 1.0, Color::alpha(0xffffff, 0.06 * fade));
		let segment_width = (track.w * 0.28).max(24.0).min(track.w);
		let offset = loading_indicator_offset(elapsed_ms, track.w, segment_width);
		let segment = Rect::new(track.x + offset, track.y, segment_width, track.h);
		self.painter.rounded_rect(
			segment,
			1.0,
			theme::ACCENT_BRIGHT.with_alpha(0.9 * fade),
		);
	}

	fn draw_view_preview(&mut self, layout: &Layout, preview: &PreviewState) {
		let saved_view = self.view;
		let saved_hotspots = std::mem::take(&mut self.hotspots);
		let saved_scroll_areas = std::mem::take(&mut self.scroll_areas);
		let saved_scrollbars = std::mem::take(&mut self.scrollbars);
		let saved_tooltips = std::mem::take(&mut self.tooltip_targets);
		let saved_text_leading = std::mem::take(&mut self.text_field_leading);
		let saved_next_id = self.next_hotspot_id;
		let saved_sidebar_scroll = self.sidebar_scroll;
		let saved_sources_scroll = self.sources_scroll;
		let saved_queue_scroll = self.queue_scroll;
		let saved_settings_scroll = self.settings_scroll;
		let saved_settings_tabs_scroll = self.settings_tabs_scroll;
		let saved_settings_tabs_revealed = self.settings_tabs_revealed;
		let saved_settings_tabs_viewport = self.settings_tabs_viewport;
		let saved_settings_tabs_max_scroll = self.settings_tabs_max_scroll;
		let saved_settings_tabs_animation = self.settings_tabs_animation;
		let saved_settings_tab = self.settings_tab;
		let saved_explorer_scroll = self.explorer_scroll;
		let saved_explorer_selected = self.explorer_selected;
		let saved_pending_reveal = self.pending_explorer_reveal.take();
		let saved_scroll_memory = self.explorer_scroll_memory.clone();
		let saved_explorer_list_rect = self.explorer_list_rect;
		let saved_queue_geometry = self.queue_geometry;
		let saved_seek_rect = self.seek_rect;
		let saved_volume_rect = self.volume_rect;
		let saved_overscroll = self.overscroll;

		self.view = preview.view;
		self.overscroll = OverscrollState::default();
		self.sidebar_scroll = preview.sidebar_scroll;
		self.sources_scroll = preview.sources_scroll;
		self.explorer_scroll = preview.explorer_scroll;
		self.queue_scroll = preview.queue_scroll;
		self.settings_scroll = preview.settings_scroll;
		self.settings_tab = preview.settings_tab;
		self.explorer_selected = preview.explorer_selected;
		let draw_snapshot = preview.snapshot.clone();
		match preview.view {
			MainView::Queue => self.draw_queue_view(layout, &draw_snapshot),
			MainView::Sources => self.draw_sources_view(layout, &draw_snapshot),
			MainView::Explorer => {
				if draw_snapshot.explorer.location.is_some() {
					self.draw_explorer_view(layout, &draw_snapshot);
				} else {
					self.draw_welcome(layout, &draw_snapshot);
				}
			}
			MainView::Settings => self.draw_settings_view(layout, &draw_snapshot),
		}

		self.view = saved_view;
		self.hotspots = saved_hotspots;
		self.scroll_areas = saved_scroll_areas;
		self.scrollbars = saved_scrollbars;
		self.tooltip_targets = saved_tooltips;
		self.text_field_leading = saved_text_leading;
		self.next_hotspot_id = saved_next_id;
		self.sidebar_scroll = saved_sidebar_scroll;
		self.sources_scroll = saved_sources_scroll;
		self.queue_scroll = saved_queue_scroll;
		self.settings_scroll = saved_settings_scroll;
		self.settings_tabs_scroll = saved_settings_tabs_scroll;
		self.settings_tabs_revealed = saved_settings_tabs_revealed;
		self.settings_tabs_viewport = saved_settings_tabs_viewport;
		self.settings_tabs_max_scroll = saved_settings_tabs_max_scroll;
		self.settings_tabs_animation = saved_settings_tabs_animation;
		self.settings_tab = saved_settings_tab;
		self.explorer_scroll = saved_explorer_scroll;
		self.explorer_selected = saved_explorer_selected;
		self.pending_explorer_reveal = saved_pending_reveal;
		self.explorer_scroll_memory = saved_scroll_memory;
		self.explorer_list_rect = saved_explorer_list_rect;
		self.queue_geometry = saved_queue_geometry;
		self.seek_rect = saved_seek_rect;
		self.volume_rect = saved_volume_rect;
		self.overscroll = saved_overscroll;
	}

	fn draw_held_explorer_view(
		&mut self,
		layout: &Layout,
		snapshot: &Arc<AppSnapshot>,
		held: &CachedExplorerView,
	) {
		let mut copy = (**snapshot).clone();
		copy.explorer = held.explorer.clone();
		let draw_snapshot = Arc::new(copy);
		let saved_overscroll = self.overscroll;
		self.overscroll = OverscrollState::default();
		self.explorer_scroll = held.scroll;
		self.explorer_selected = None;
		self.pending_explorer_reveal = None;
		self.draw_explorer_view(layout, &draw_snapshot);
		self.overscroll = saved_overscroll;
	}

	pub(super) fn topmost_hotspot_id(&self, x: f32, y: f32) -> Option<u64> {
		self
		. hotspots
		. iter()
		. rev()
		. find(|hotspot| hotspot.rect.contains(x, y))
		. map(|hotspot| hotspot.id)
	}

	pub(super) fn reserve_id(&mut self) -> u64 {
		let id = self.next_hotspot_id;
		self.next_hotspot_id += 1;
		id
	}

	pub(super) fn push_hotspot(&mut self, id: u64, rect: Rect, action: Action, cursor: CursorKind) {
		let clip = self.painter.clip_rect();
		let clipped = rect.intersect(&clip);
		if clipped.w > 0.5 && clipped.h > 0.5 {
			self.hotspots.push(Hotspot {
				id,
				rect: clipped,
				action,
				cursor,
			});
		}
	}

	pub(super) fn add_hotspot(&mut self, rect: Rect, action: Action, cursor: CursorKind) -> u64 {
		let id = self.reserve_id();
		self.push_hotspot(id, rect, action, cursor);
		id
	}

	pub(super) fn is_hovered(&self, id: u64) -> bool {
		self.hovered_id == Some(id) && self.active.is_none() && self.autoscroll.is_none()
	}

	pub(super) fn add_scroll_area(&mut self, rect: Rect, target: ScrollTarget, max_scroll: f32) {
		self.scroll_areas.push(ScrollArea {
			rect,
			target,
			max_scroll: max_scroll.max(0.0),
		});
	}

	pub(super) fn draw_scrollbar(
		&mut self,
		target: ScrollTarget,
		track: Rect,
		viewport_height: f32,
		scroll: f32,
		max_scroll: f32,
		explorer_entries: Option<&[ExplorerEntry]>,
	) {
		if max_scroll <= 0.5 || viewport_height <= 1.0 || track.h <= 1.0 {
			return;
		}
		let (thumb_height, thumb_offset, travel) = (
			scrollbar_thumb_metrics(track.h, viewport_height, scroll, max_scroll)
		);
		let center_x = track.x + track.w * 0.5;
		let interactive = matches!(target, ScrollTarget::Explorer | ScrollTarget::Queue);
		let growth = if interactive && self.scrollbar_growth_target == Some(target) {
			self.scrollbar_growth.clamp(0.0, 1.0)
		} else {
			0.0
		};
		let thumb_width = track.w + 6.0 * growth;
		let thumb = Rect::new(
			center_x - thumb_width * 0.5,
			track.y + thumb_offset,
			thumb_width,
			thumb_height,
		);
		if interactive {
			self.scrollbars.push(ScrollbarGeometry {
				target,
				track,
				thumb,
				max_scroll,
			});
			if self.layout_mode == UiLayout::Desktop && !self.layout.mobile {
				let id = self.reserve_id();
				self.push_hotspot(
					id,
					scrollbar_hit_rect(track),
					Action::Scrollbar(target),
					CursorKind::PointingHand,
				);
			}
		}
		let dragging = (
			matches!(
				&self.active,
				Some(ActiveInteraction::ScrollbarDrag { target: active, .. })
					if *active == target
			)
		);
		if growth > 0.01 {
			let rail = Rect::new(center_x - 5.0, track.y - 2.0, 10.0, track.h + 4.0);
			self.painter.rounded_rect(rail, 5.0, Color::alpha(0xffffff, 0.045 * growth));
		}
		self.painter.rounded_rect(
			thumb,
			thumb.w * 0.5,
			Color::alpha(0xffffff, 0.16 + 0.16 * growth),
		);
		let show_explorer_index = (
			target == ScrollTarget::Explorer
			&& self.scrollbar_index_progress > 0.001
			&& explorer_entries.is_some()
		);
		if show_explorer_index {
			self.draw_explorer_index(
				track,
				center_x,
				thumb_width,
				thumb_height,
				thumb_offset,
				travel,
				scroll,
				max_scroll,
				explorer_entries.unwrap(),
				dragging,
			);
		}
	}

	fn draw_explorer_index(
		&mut self,
		track: Rect,
		center_x: f32,
		thumb_width: f32,
		thumb_height: f32,
		thumb_offset: f32,
		travel: f32,
		scroll: f32,
		max_scroll: f32,
		entries: &[ExplorerEntry],
		dragging: bool,
	) {
		let progress = self.scrollbar_index_progress.clamp(0.0, 1.0);
		let active = self.scrollbar_index_active;
		let rail_width = explorer_rail_width(thumb_width, progress, active).max(1.0);
		let rail = Rect::new(
			center_x - rail_width * 0.5,
			track.y,
			rail_width,
			track.h,
		);
		let rail_fade = (progress / 0.35).clamp(0.0, 1.0);
		self.painter.rounded_rect(
			rail,
			rail_width * 0.5,
			theme::ELEVATED.with_alpha(rail_fade),
		);
		let grab_offset = match &self.active {
			Some(ActiveInteraction::ScrollbarDrag { grab_offset, .. }) => *grab_offset,
			_ => thumb_height * 0.5,
		};
		let sections = explorer_letter_sections(entries);
		let active_section = (
			explorer_active_section(&sections, scroll, entries.len())
		);
		let markers = (
			explorer_letter_markers(&sections, track, travel, grab_offset, max_scroll)
		);
		let letter_fade = ((progress - 0.10) / 0.35).clamp(0.0, 1.0);
		let mut active_marker_y = None;
		for (section_index, label, y) in &markers {
			let active = active_section == Some(*section_index);
			if active {
				active_marker_y = Some(*y);
				self.painter.circle(
					center_x,
					*y,
					7.0,
					theme::ACCENT.with_alpha(0.26 * letter_fade),
				);
			}
			self.painter.text_in(
				Rect::new(center_x - 8.0, *y - 7.0, 16.0, 14.0),
				&label.to_string(),
				style(
					9.0,
					if active { w700() } else { w500() },
					if active {
						theme::ACCENT_BRIGHT.with_alpha(letter_fade)
					} else {
						theme::TEXT_SECONDARY.with_alpha(letter_fade)
					},
				),
				Align::Center,
			);
		}
		if let Some(active_index) = active_section {
			if let Some(section) = sections.get(active_index) {
				let bubble_target_y = if dragging {
					self.pointer.1
				} else {
					active_marker_y.unwrap_or(track.y + thumb_offset + thumb_height * 0.5)
				};
				let bubble_y = bubble_target_y.clamp(
					track.y + EXPLORER_BUBBLE_RADIUS,
					track.bottom() - EXPLORER_BUBBLE_RADIUS,
				);
				let bubble = explorer_bubble_rect(center_x, bubble_y, progress, active);
				if bubble.w > 0.5 && bubble.h > 0.5 {
					let bubble_radius = (bubble.w.min(bubble.h) * 0.5).max(0.5);
					self.painter.rounded_rect(bubble, bubble_radius, theme::ACCENT);
					let diameter = EXPLORER_BUBBLE_RADIUS * 2.0;
					let width_scale = bubble.w / diameter;
					let letter_reveal = ((width_scale - 0.55) / 0.35).clamp(0.0, 1.0);
					if letter_reveal > 0.001 {
						let text_size = 18.0 * (0.65 + 0.35 * width_scale.max(0.0));
						self.painter.text_in(
							bubble,
							&section.label.to_string(),
							style(
								text_size,
								w700(),
								theme::ACCENT_DARK.with_alpha(letter_reveal),
							),
							Align::Center,
						);
					}
				}
			}
		}
	}

	pub(super) fn wrap_lines(
		&mut self,
		text: &str,
		text_style: TextStyle,
		max_width: f32,
	) -> Vec<String> {
		let mut lines: Vec<String> = Vec::new();
		let mut current = String::new();
		for word in text.split_whitespace() {
			let candidate = if current.is_empty() { word.to_string() } else { format!("{current} {word}") };
			let width = self.painter.measure_text(&candidate, text_style.size, text_style.weight);
			if width <= max_width || current.is_empty() {
				current = candidate;
			} else {
				lines.push(current);
				current = word.to_string();
			}
		}
		if !current.is_empty() {
			lines.push(current);
		}
		lines
	}

	pub(super) fn draw_wrapped(
		&mut self,
		x: f32,
		y: f32,
		max_width: f32,
		text: &str,
		text_style: TextStyle,
		align: Align,
	) -> f32 {
		let lines = self.wrap_lines(text, text_style, max_width);
		let line_height = text_style.size * 1.5;
		let mut cursor_y = y;
		for line in &lines {
			let rect = Rect::new(x, cursor_y, max_width, line_height);
			self.painter.text_in(rect, line, text_style, align);
			cursor_y += line_height;
		}
		cursor_y - y
	}

	fn draw_button_content(
		&mut self,
		rect: Rect,
		label: &str,
		icon: Option<Icon>,
		text_style: TextStyle,
		color: Color,
		icon_width: f32,
		icon_center: f32,
	) {
		let label_width = self.painter.measure_text(label, text_style.size, text_style.weight);
		let icon_space = if icon.is_some() { icon_width } else { 0.0 };
		let gap = if icon.is_some() { 7.0 } else { 0.0 };
		let total = icon_space + gap + label_width;
		let start_x = rect.x + (rect.w - total) * 0.5;
		if let Some(icon) = icon {
			icons::draw(
				&mut self.painter,
				start_x + icon_center,
				rect.y + rect.h * 0.5,
				icon,
				15.0,
				color,
			);
		}
		self.painter.text_in(
			Rect::new(start_x + icon_space + gap, rect.y, label_width + 2.0, rect.h),
			label,
			text_style,
			Align::Left,
		);
	}

	pub(super) fn draw_primary_button(
		&mut self,
		rect: Rect,
		label: &str,
		icon: Option<Icon>,
		action: Action,
	) -> u64 {
		let id = self.reserve_id();
		let hovered = self.is_hovered(id);
		let fill = if hovered { theme::ACCENT_BRIGHT } else { theme::ACCENT };
		self.painter.rounded_rect(rect, 10.0, fill);
		let color = theme::ACCENT_DARK;
		self.draw_button_content(
			rect,
			label,
			icon,
			style(13.5, w600(), color),
			color,
			18.0,
			8.0,
		);
		self.push_hotspot(id, rect, action, CursorKind::PointingHand);
		id
	}

	pub(super) fn draw_rounded_border(&mut self, rect: Rect, radius: f32, color: Color) {
		let r = radius.min(rect.w * 0.5).min(rect.h * 0.5);
		let points = rounded_outline(rect, r);
		self.painter.polyline(&points, 1.0, color, true);
	}

	pub(super) fn draw_row_highlight(
		&mut self,
		rect: Rect,
		radius: f32,
		style: RowHighlightStyle,
	) {
		if let Some(fill) = style.fill {
			self.painter.rounded_rect(rect, radius, fill);
		}
		if style.accent_bar {
			self.painter.rounded_rect(
				Rect::new(
					rect.x,
					rect.y + 11.0,
					3.0,
					(rect.h - 22.0).max(8.0),
				),
				1.5,
				theme::ACCENT,
			);
		}
		if style.outline {
			self.draw_rounded_border(rect, radius, theme::ACCENT);
		}
	}

	pub(super) fn draw_secondary_button(
		&mut self,
		rect: Rect,
		label: &str,
		icon: Option<Icon>,
		action: Option<Action>,
	) -> u64 {
		let id = self.reserve_id();
		let hovered = action.is_some() && self.is_hovered(id);
		let bg = if hovered {
			theme::HOVER_STRONG
		} else {
			Color::alpha(0xffffff, 0.025)
		};
		self.painter.rounded_rect(rect, 10.0, bg);
		self.draw_rounded_border(rect, 10.0, theme::BORDER);
		let color = if action.is_some() { theme::TEXT } else { theme::TEXT_FAINT };
		self.draw_button_content(
			rect,
			label,
			icon,
			style(13.5, w500(), color),
			color,
			17.0,
			8.5,
		);
		if let Some(action) = action {
			self.push_hotspot(id, rect, action, CursorKind::PointingHand);
		}
		id
	}

	pub(super) fn quick_icon_button(
		&mut self,
		rect: Rect,
		icon: Icon,
		size: f32,
		color: Color,
		action: Action,
		confirmed: Option<f32>,
		tooltip: &'static str,
		enabled: bool,
	) {
		let id = self.reserve_id();
		let hovered = enabled && self.is_hovered(id);
		if hovered {
			self.painter.rounded_rect(rect, 8.0, theme::HOVER_STRONG);
		}
		if let Some(alpha) = confirmed {
			let alpha = alpha.clamp(0.0, 1.0);
			self.painter.rounded_rect(rect, 8.0, theme::SUCCESS.with_alpha(0.18 * alpha));
			icons::draw(
				&mut self.painter,
				rect.x + rect.w * 0.5,
				rect.y + rect.h * 0.5,
				Icon::Check,
				size,
				theme::SUCCESS.with_alpha(alpha),
			);
		} else {
			icons::draw(
				&mut self.painter,
				rect.x + rect.w * 0.5,
				rect.y + rect.h * 0.5,
				icon,
				size,
				if hovered { theme::TEXT } else { color },
			);
		}
		self.push_hotspot(
			id,
			rect,
			action,
			if enabled { CursorKind::PointingHand } else { CursorKind::Default },
		);
		self.tooltip_targets.push(TooltipTarget {
			id,
			rect,
			label: tooltip,
		});
	}

	fn draw_sidebar(&mut self, layout: &Layout, snapshot: &Arc<AppSnapshot>) {
		let sidebar = layout.sidebar;
		self.sidebar_item_rects.clear();
		self.painter.rect(sidebar, theme::SIDEBAR_BG);
		self.painter.rect(
			Rect::new(sidebar.right() - 1.0, 0.0, 1.0, sidebar.h),
			theme::BORDER_SOFT,
		);

		// Brand mark
		let brand_rect = Rect::new(22.0, 22.0, 30.0, 30.0);
		self.painter.rounded_rect_gradient(brand_rect, 9.0, theme::ACCENT_BRIGHT, theme::ACCENT);
		icons::draw(&mut self.painter, 37.0, 37.0, Icon::CClef, 24.0, theme::ACCENT_DARK);
		self.painter.text(62.0, 23.0, "Legato", style(21.0, w700(), theme::TEXT));

		let row_x = 12.0;
		let row_w = sidebar.w - 24.0;
		let mut nav_y = 72.0;
		// Queue
		{
			let rect = Rect::new(row_x, nav_y, row_w, 42.0);
			let selected = self.view == MainView::Queue;
			let item = SidebarItem::Queue;
			let focused = (
				self.focus_zone == FocusZone::Sidebar
				&& self.sidebar_selected.as_ref() == Some(&item)
			);
			let id = self.reserve_id();
			let hovered = self.is_hovered(id);
			let highlight = row_highlight_style(hovered, selected, selected, focused, true);
			self.draw_row_highlight(rect, 10.0, highlight);
			let color = if selected { theme::TEXT } else { theme::TEXT_SECONDARY };
			icons::draw(
				&mut self.painter,
				rect.x + 22.0,
				rect.y + 21.0,
				Icon::Queue,
				18.0,
				if selected { theme::ACCENT } else { color },
			);
			self.painter.text_in(
				Rect::new(rect.x + 42.0, rect.y, 120.0, rect.h),
				"Queue",
				style(14.5, if selected { w600() } else { w500() }, color),
				Align::Left,
			);
			if !snapshot.queue.items.is_empty() {
				let now = Instant::now();
				let pulses = self.queue_feedback.pulse_progress(now);
				let bump = pulses.last().copied().map_or(0.0, badge_bump_curve);
				let count = snapshot.queue.items.len();
				let badge = format!("{count}");
				let width = self.painter.measure_text(&badge, 11.5, w600()) + 14.0;
				let base_rect = Rect::new(rect.right() - width - 10.0, rect.y + 12.0, width, 18.0);
				let center = (base_rect.x + base_rect.w * 0.5, base_rect.y + base_rect.h * 0.5);
				for progress in pulses {
					let grow = 2.0 + 12.0 * ease_out_cubic(progress);
					let alpha = 0.55 * (1.0 - progress).powf(1.6);
					if alpha <= 0.005 {
						continue;
					}
					let halo = Rect::new(
						base_rect.x - grow,
						base_rect.y - grow,
						base_rect.w + grow * 2.0,
						base_rect.h + grow * 2.0,
					);
					self.painter.rounded_rect(
						halo,
						9.0 + grow,
						theme::ACCENT.with_alpha(0.16 * alpha),
					);
					self.draw_rounded_border(halo, 9.0 + grow, theme::ACCENT.with_alpha(alpha));
				}
				let scale = 1.0 + 0.12 * bump;
				let badge_rect = Rect::new(
					center.0 - base_rect.w * scale * 0.5,
					center.1 - base_rect.h * scale * 0.5,
					base_rect.w * scale,
					base_rect.h * scale,
				);
				let base_fill = if selected {
					Color::alpha(0xe3b15f, 0.18)
				} else {
					theme::ELEVATED
				};
				let fill = base_fill.mix(Color::alpha(0xe3b15f, 0.32), 0.45 * bump);
				self.painter.rounded_rect(badge_rect, 9.0 * scale, fill);
				let base_text = if selected {
					theme::ACCENT_BRIGHT
				} else {
					theme::TEXT_SECONDARY
				};
				let text_color = base_text.mix(theme::ACCENT_BRIGHT, 0.65 * bump);
				self.painter.text_in(
					badge_rect,
					&badge,
					style(11.5 + bump, w600(), text_color),
					Align::Center,
				);
			}
			self.sidebar_item_rects.push((item, rect));
			self.push_hotspot(id, rect, Action::ShowQueue, CursorKind::PointingHand);
		}
		nav_y += 46.0;
		// Library (disabled placeholder)
		{
			let rect = Rect::new(row_x, nav_y, row_w, 42.0);
			icons::draw(
				&mut self.painter,
				rect.x + 22.0,
				rect.y + 21.0,
				Icon::Library,
				18.0,
				theme::TEXT_FAINT,
			);
			self.painter.text_in(
				Rect::new(rect.x + 42.0, rect.y, 130.0, rect.h),
				"Library",
				style(14.5, w500(), theme::TEXT_MUTED),
				Align::Left,
			);
			let pill = Rect::new(rect.right() - 56.0, rect.y + 12.0, 46.0, 18.0);
			self.painter.rounded_rect(pill, 9.0, Color::alpha(0xffffff, 0.035));
			self.painter.text_in(
				pill,
				"SOON",
				style(9.5, w600(), theme::TEXT_MUTED),
				Align::Center,
			);
		}
		let divider_y = nav_y + 52.0;
		self.painter.rect(Rect::new(22.0, divider_y, sidebar.w - 44.0, 1.0), theme::BORDER_SOFT);

		let sections_top = divider_y + 14.0;
		let sections_bottom = (sidebar.bottom() - 58.0).max(sections_top + 10.0);
		let viewport = Rect::new(0.0, sections_top, sidebar.w, sections_bottom - sections_top);
		let roots = &snapshot.settings.local_roots;
		let saf_roots = &snapshot.settings.saf_roots;
		let remotes = &snapshot.settings.remotes;
		let local_count = roots.len() + saf_roots.len();
		let local_height = 30.0
		+ if local_count == 0 { 34.0 } else { local_count as f32 * 36.0 };
		let remote_height = 30.0 + if remotes.is_empty() {
			34.0
		} else {
			remotes.len() as f32 * 36.0
		};
		let content_height = local_height + 18.0 + remote_height + 18.0;
		let max_scroll = (content_height - viewport.h).max(0.0);
		self.sidebar_scroll = self.sidebar_scroll.clamp(0.0, max_scroll);
		self.sidebar_viewport = viewport;
		self.sidebar_max_scroll = max_scroll;
		self.add_scroll_area(viewport, ScrollTarget::Sidebar, max_scroll);

		self.painter.push_clip(viewport);
		let mut y = viewport.y + 4.0 - self.sidebar_scroll;
		let active_explorer = self.view == MainView::Explorer;
		let active_local = if active_explorer {
			snapshot
			. explorer
			. location
			. as_ref()
			. and_then(ExplorerLocation::local_root_id)
			. map(str::to_string)
		} else {
			None
		};
		let active_remote = if active_explorer {
			snapshot
			. explorer
			. location
			. as_ref()
			. and_then(ExplorerLocation::webdav_server_id)
			. map(str::to_string)
		} else {
			None
		};
		let active_saf = if active_explorer {
			snapshot
			. explorer
			. location
			. as_ref()
			. and_then(ExplorerLocation::saf_root_id)
			. map(str::to_string)
		} else {
			None
		};

		// Local section
		self.painter.text_in(
			Rect::new(24.0, y, 100.0, 22.0),
			"LOCAL",
			style(10.5, w600(), theme::TEXT_MUTED),
			Align::Left,
		);
		{
			let plus_rect = Rect::new(sidebar.w - 34.0, y - 2.0, 24.0, 24.0);
			let id = self.reserve_id();
			let hovered = self.is_hovered(id);
			if hovered {
				self.painter.rounded_rect(plus_rect, 7.0, theme::HOVER_STRONG);
			}
			icons::draw(
				&mut self.painter,
				plus_rect.x + 12.0,
				plus_rect.y + 12.0,
				Icon::Plus,
				14.0,
				if hovered { theme::ACCENT_BRIGHT } else { theme::TEXT_SECONDARY },
			);
			self.push_hotspot(id, plus_rect, Action::SidebarAddLocal, CursorKind::PointingHand);
		}
		y += 28.0;
		if local_count == 0 {
			self.painter.text_in(
				Rect::new(36.0, y, row_w - 24.0, 30.0),
				"No folders yet",
				style(13.0, w400(), theme::TEXT_FAINT),
				Align::Left,
			);
			y += 34.0;
		} else {
			for root in roots {
				let selected = active_local.as_deref() == Some(root.id.as_str());
				let item = SidebarItem::Local(root.id.clone());
				let focused = (
					self.focus_zone == FocusZone::Sidebar
					&& self.sidebar_selected.as_ref() == Some(&item)
				);
				let rect = Rect::new(12.0, y, row_w, 34.0);
				let id = self.reserve_id();
				let hovered = self.is_hovered(id);
				let highlight = row_highlight_style(hovered, selected, selected, focused, false);
				self.draw_row_highlight(rect, 9.0, highlight);
				let icon_color = if selected { theme::ACCENT } else { theme::TEXT_MUTED };
				icons::draw(
					&mut self.painter,
					rect.x + 20.0,
					rect.y + 17.0,
					Icon::Folder,
					16.0,
					icon_color,
				);
				self.painter.text_in(
					Rect::new(rect.x + 38.0, rect.y, rect.w - 48.0, rect.h),
					&root.name,
					style(
						14.0,
						if selected { w600() } else { w500() },
						if selected { theme::TEXT } else { theme::TEXT_SECONDARY },
					),
					Align::Left,
				);
				self.sidebar_item_rects.push((item, rect));
				self.push_hotspot(
					id,
					rect,
					Action::OpenLocalRoot { root_id: root.id.clone() },
					CursorKind::PointingHand,
				);
				y += 36.0;
			}
			for root in saf_roots {
				let selected = active_saf.as_deref() == Some(root.id.as_str());
				let item = SidebarItem::Saf(root.id.clone());
				let focused = (
					self.focus_zone == FocusZone::Sidebar
					&& self.sidebar_selected.as_ref() == Some(&item)
				);
				let rect = Rect::new(12.0, y, row_w, 34.0);
				let id = self.reserve_id();
				let hovered = self.is_hovered(id);
				let highlight = row_highlight_style(hovered, selected, selected, focused, false);
				self.draw_row_highlight(rect, 9.0, highlight);
				let icon_color = if selected { theme::ACCENT } else { theme::TEXT_MUTED };
				icons::draw(
					&mut self.painter,
					rect.x + 20.0,
					rect.y + 17.0,
					Icon::Folder,
					16.0,
					icon_color,
				);
				self.painter.text_in(
					Rect::new(rect.x + 38.0, rect.y, rect.w - 48.0, rect.h),
					&root.name,
					style(
						14.0,
						if selected { w600() } else { w500() },
						if selected { theme::TEXT } else { theme::TEXT_SECONDARY },
					),
					Align::Left,
				);
				self.sidebar_item_rects.push((item, rect));
				self.push_hotspot(
					id,
					rect,
					Action::OpenSafRoot { root_id: root.id.clone() },
					CursorKind::PointingHand,
				);
				y += 36.0;
			}
		}
		y += 18.0;

		// Remote section
		self.painter.text_in(
			Rect::new(24.0, y, 110.0, 22.0),
			"REMOTE",
			style(10.5, w600(), theme::TEXT_MUTED),
			Align::Left,
		);
		{
			let plus_rect = Rect::new(sidebar.w - 34.0, y - 2.0, 24.0, 24.0);
			let id = self.reserve_id();
			let hovered = self.is_hovered(id);
			if hovered {
				self.painter.rounded_rect(plus_rect, 7.0, theme::HOVER_STRONG);
			}
			icons::draw(
				&mut self.painter,
				plus_rect.x + 12.0,
				plus_rect.y + 12.0,
				Icon::Plus,
				14.0,
				if hovered { theme::ACCENT_BRIGHT } else { theme::TEXT_SECONDARY },
			);
			self.push_hotspot(id, plus_rect, Action::SidebarAddRemote, CursorKind::PointingHand);
		}
		y += 28.0;
		if remotes.is_empty() {
			self.painter.text_in(
				Rect::new(36.0, y, row_w - 24.0, 30.0),
				"No connections yet",
				style(13.0, w400(), theme::TEXT_FAINT),
				Align::Left,
			);
		} else {
			for remote in remotes {
				let selected = active_remote.as_deref() == Some(remote.id.as_str());
				let item = SidebarItem::Remote(remote.id.clone());
				let focused = (
					self.focus_zone == FocusZone::Sidebar
					&& self.sidebar_selected.as_ref() == Some(&item)
				);
				let rect = Rect::new(12.0, y, row_w, 34.0);
				let id = self.reserve_id();
				let hovered = self.is_hovered(id);
				let highlight = row_highlight_style(hovered, selected, selected, focused, false);
				self.draw_row_highlight(rect, 9.0, highlight);
				let icon_color = if selected { theme::ACCENT } else { theme::TEXT_MUTED };
				icons::draw(
					&mut self.painter,
					rect.x + 20.0,
					rect.y + 17.0,
					Icon::Cloud,
					17.0,
					icon_color,
				);
				self.painter.text_in(
					Rect::new(rect.x + 38.0, rect.y, rect.w - 48.0, rect.h),
					&remote.name,
					style(
						14.0,
						if selected { w600() } else { w500() },
						if selected { theme::TEXT } else { theme::TEXT_SECONDARY },
					),
					Align::Left,
				);
				self.sidebar_item_rects.push((item, rect));
				self.push_hotspot(
					id,
					rect,
					Action::OpenRemote { server_id: remote.id.clone() },
					CursorKind::PointingHand,
				);
				y += 36.0;
			}
		}
		self.painter.pop_clip();
		if max_scroll > 0.5 {
			let track = Rect::new(sidebar.w - 7.0, viewport.y + 2.0, 4.0, viewport.h - 4.0);
			self.draw_scrollbar(
				ScrollTarget::Sidebar,
				track,
				viewport.h,
				self.sidebar_scroll,
				max_scroll,
				None,
			);
		}

		// Settings pinned to the bottom of the sidebar
		let settings_separator_y = sidebar.bottom() - 52.0;
		self.painter.rect(
			Rect::new(22.0, settings_separator_y, sidebar.w - 44.0, 1.0),
			theme::BORDER_SOFT,
		);
		{
			let rect = Rect::new(row_x, settings_separator_y + 8.0, row_w, 36.0);
			let selected = self.view == MainView::Settings;
			let item = SidebarItem::Settings;
			let focused = (
				self.focus_zone == FocusZone::Sidebar
				&& self.sidebar_selected.as_ref() == Some(&item)
			);
			let id = self.reserve_id();
			let hovered = self.is_hovered(id);
			let highlight = row_highlight_style(hovered, selected, selected, focused, false);
			self.draw_row_highlight(rect, 10.0, highlight);
			let color = if selected { theme::TEXT } else { theme::TEXT_SECONDARY };
			icons::draw(
				&mut self.painter,
				rect.x + 22.0,
				rect.y + rect.h * 0.5,
				Icon::Settings,
				17.0,
				if selected { theme::ACCENT } else { color },
			);
			self.painter.text_in(
				Rect::new(rect.x + 42.0, rect.y, 110.0, rect.h),
				"Settings",
				style(14.0, if selected { w600() } else { w500() }, color),
				Align::Left,
			);
			self.sidebar_item_rects.push((item, rect));
			self.push_hotspot(
				id,
				rect,
				Action::ShowSettings { tab: self.settings_tab },
				CursorKind::PointingHand,
			);
		}
	}

	pub(super) fn draw_welcome(&mut self, layout: &Layout, snapshot: &Arc<AppSnapshot>) {
		let area = layout.main;
		let center_x = area.x + area.w * 0.5;
		let mut y = area.y + 108.0;
		let tile = Rect::new(center_x - 42.0, y, 84.0, 84.0);
		self.painter.shadow(tile, 24.0);
		self.painter.rounded_rect_gradient(tile, 24.0, theme::ACCENT_BRIGHT, theme::ACCENT);
		icons::draw(&mut self.painter, center_x, y + 42.0, Icon::CClef, 68.0, theme::ACCENT_DARK);
		y += 108.0;
		self.painter.text_in(
			Rect::new(area.x + 24.0, y, area.w - 48.0, 34.0),
			"Your music, in one place",
			style(24.0, w700(), theme::TEXT),
			Align::Center,
		);
		y += 44.0;
		let description = "Add your music folders and WebDAV connections in Settings, then browse them here to play something now or line it up in the queue.";
		let description_width = 460.0_f32.min(area.w - 48.0).max(180.0);
		let height = self.draw_wrapped(
			area.x + area.w * 0.5 - description_width * 0.5,
			y,
			description_width,
			description,
			style(14.0, w400(), theme::TEXT_SECONDARY),
			Align::Center,
		);
		y += height + 20.0;

		let first_label = "Add a music folder";
		let second_label = "WebDAV & Koofr";
		let first_w = self.painter.measure_text(first_label, 13.5, w600()) + 54.0;
		let second_w = self.painter.measure_text(second_label, 13.5, w500()) + 54.0;
		let gap = 12.0;
		let total = first_w + gap + second_w;
		let start_x = center_x - total * 0.5;
		self.draw_primary_button(
			Rect::new(start_x, y, first_w, 42.0),
			first_label,
			Some(Icon::Plus),
			Action::WelcomeAddFolder,
		);
		self.draw_secondary_button(
			Rect::new(start_x + first_w + gap, y, second_w, 42.0),
			second_label,
			Some(Icon::Cloud),
			Some(Action::WelcomeConnections),
		);
		y += 70.0;
		self.painter.text_in(
			Rect::new(area.x + 24.0, y, area.w - 48.0, 22.0),
			"A library that groups everything by artist, album and genre is on the roadmap.",
			style(12.5, w400(), theme::TEXT_MUTED),
			Align::Center,
		);
		if snapshot.settings.local_roots.is_empty() && snapshot.settings.remotes.is_empty() {
			let hint = "Tip: your folders and connections also appear in the sidebar for quick access.";
			self.painter.text_in(
				Rect::new(area.x + 24.0, y + 24.0, area.w - 48.0, 22.0),
				hint,
				style(12.0, w400(), theme::TEXT_FAINT),
				Align::Center,
			);
		}
	}

	fn overlay_occluders(
		&mut self,
		layout: &Layout,
		snapshot: &Arc<AppSnapshot>,
		now: Instant,
	) -> Vec<Rect> {
		if self.shortcuts_open || self.clear_queue_confirm {
			return vec![Rect::new(0.0, 0.0, layout.width, layout.height)];
		}
		let mut occluders = Vec::new();
		if let Some(rect) = self.drag_overlay_rect(layout, snapshot) {
			occluders.push(expand_overlay_rect(rect, OVERLAY_OCCLUDER_MARGIN));
		}
		if let Some(notice) = snapshot.notice.clone() {
			let (rect, _, _) = self.toast_layout(layout, &notice);
			occluders.push(expand_overlay_rect(rect, OVERLAY_OCCLUDER_MARGIN));
		}
		if let Some(menu) = self.context_menu.clone() {
			occluders.push(
				expand_overlay_rect(context_menu_rect(layout, &menu), OVERLAY_OCCLUDER_MARGIN),
			);
		}
		if let Some(menu) = self.queue_menu {
			occluders.push(
				expand_overlay_rect(queue_menu_rect(layout, &menu), OVERLAY_OCCLUDER_MARGIN),
			);
		}
		if let Some(menu) = self.text_menu {
			let has_selection = self.has_text_selection();
			occluders.push(
				expand_overlay_rect(
					text_menu_rect(layout, &menu, has_selection),
					OVERLAY_OCCLUDER_MARGIN,
				),
			);
		}
		if let Some((rect, _)) = self.tooltip_layout(layout, now) {
			occluders.push(expand_overlay_rect(rect, OVERLAY_OCCLUDER_MARGIN));
		}
		occluders
	}

	fn tooltip_layout(&mut self, layout: &Layout, now: Instant) -> Option<(Rect, &'static str)> {
		if (
			!self.pointer_inside
			|| self.active.is_some()
			|| self.context_menu.is_some()
			|| self.queue_menu.is_some()
			|| self.clear_queue_confirm
			|| self.shortcuts_open
			|| !self.tooltip_visible(now)
		) {
			return None;
		}
		let hovered_id = self.hovered_id?;
		let (anchor, label) = (
			self
			. tooltip_targets
			. iter()
			. find(|target| target.id == hovered_id)
			. map(|target| (target.rect, target.label))?
		);
		let text_style = style(12.0, w500(), theme::TEXT);
		let text_width = self
		. painter
		. measure_text(label, text_style.size, text_style.weight);
		Some((tooltip_rect(anchor, text_width, layout), label))
	}

	fn drag_overlay_rect(&self, layout: &Layout, snapshot: &Arc<AppSnapshot>) -> Option<Rect> {
		let Some(ActiveInteraction::QueueDrag { queue_id, .. }) = &self.active else {
			return None;
		};
		if !self.pointer_inside || !snapshot.queue.items.iter().any(|entry| entry.id == *queue_id) {
			return None;
		}
		let width = 310.0_f32.min(layout.width - 32.0);
		let x = (self.pointer.0 + 14.0).min(layout.width - width - 10.0).max(10.0);
		let y = (self.pointer.1 - 26.0).clamp(8.0, layout.height - 64.0);
		Some(Rect::new(x, y, width, 52.0))
	}

	fn toast_layout(&mut self, layout: &Layout, notice: &Notice) -> (Rect, Vec<String>, f32) {
		let width = 380.0_f32.min(layout.width - 32.0);
		let x = layout.width - width - 24.0;
		let text_style = style(13.0, w500(), theme::TEXT);
		let lines = self.wrap_lines(&notice.message, text_style, width - 74.0);
		let lines = if lines.len() > 3 { lines.into_iter().take(3).collect() } else { lines };
		let text_height = lines.len() as f32 * 18.0;
		let height = (text_height + 24.0).max(46.0);
		(Rect::new(x, 18.0, width, height), lines, text_height)
	}

	fn with_back_fade_layer(
		&mut self,
		progress: Option<f32>,
		offset: f32,
		draw: impl FnOnce(&mut Self),
	) {
		let progress = progress.unwrap_or(0.0);
		if progress > 0.0 {
			self.painter.push_layer(offset * progress, 0.0, 1.0, (0.0, 0.0), 1.0 - progress);
		}
		draw(self);
		if progress > 0.0 {
			self.painter.pop_layer();
		}
	}

	fn draw_popup_panel(&mut self, rect: Rect) {
		self.painter.shadow(rect, 13.0);
		self.painter.rounded_rect(rect, 13.0, theme::ELEVATED);
		self.painter.polyline(
			&[
				(rect.x + 12.0, rect.y + 0.5),
				(rect.right() - 12.0, rect.y + 0.5),
				(rect.right() - 0.5, rect.y + 12.0),
				(rect.right() - 0.5, rect.bottom() - 12.0),
				(rect.right() - 12.0, rect.bottom() - 0.5),
				(rect.x + 12.0, rect.bottom() - 0.5),
				(rect.x + 0.5, rect.bottom() - 12.0),
				(rect.x + 0.5, rect.y + 12.0),
			],
			1.0,
			theme::BORDER,
			true,
		);
	}

	fn draw_popup_header(&mut self, rect: Rect, title: &str) {
		self.painter.text_in(
			Rect::new(rect.x + 14.0, rect.y + 8.0, rect.w - 28.0, 20.0),
			title,
			style(11.5, w600(), theme::TEXT_MUTED),
			Align::Left,
		);
		self.painter.rect(
			Rect::new(rect.x + 10.0, rect.y + CONTEXT_MENU_HEADER_HEIGHT, rect.w - 20.0, 1.0),
			theme::BORDER_SOFT,
		);
	}

	fn draw_popup_row(
		&mut self,
		rect: Rect,
		label: &str,
		icon: Option<Icon>,
		action: Action,
		tone: MenuRowTone,
		enabled: bool,
		selected: bool,
	) {
		let id = self.reserve_id();
		let hovered = enabled && self.is_hovered(id);
		let highlighted = enabled && (hovered || selected);
		if highlighted {
			let fill = if tone == MenuRowTone::Danger {
				theme::DANGER_SOFT
			} else {
				theme::HOVER_STRONG
			};
			self.painter.rounded_rect(rect, 8.0, fill);
		}
		let color = if !enabled {
			theme::TEXT_FAINT
		} else if tone == MenuRowTone::Danger {
			theme::DANGER
		} else if tone == MenuRowTone::Accent {
			theme::ACCENT_BRIGHT
		} else if highlighted {
			theme::TEXT
		} else {
			theme::TEXT_SECONDARY
		};
		let (text_x, text_w) = match icon {
			Some(icon) => {
				icons::draw(
					&mut self.painter,
					rect.x + 19.0,
					rect.y + rect.h * 0.5,
					icon,
					15.0,
					color,
				);
				(rect.x + 38.0, rect.w - 46.0)
			}
			None => (rect.x + 16.0, rect.w - 32.0),
		};
		self.painter.text_in(
			Rect::new(text_x, rect.y, text_w, rect.h),
			label,
			style(13.5, w500(), color),
			Align::Left,
		);
		if enabled {
			self.push_hotspot(id, rect, action, CursorKind::PointingHand);
		}
	}

	fn draw_shortcuts_overlay(&mut self, layout: &Layout) {
		self.add_hotspot(
			Rect::new(0.0, 0.0, layout.width, layout.height),
			Action::DismissShortcuts,
			CursorKind::Default,
		);
		self.painter.rect(
			Rect::new(0.0, 0.0, layout.width, layout.height),
			Color::alpha(0x000000, 0.62),
		);
		let left: &[(&str, &str)] = &[
			("Playback", ""),
			("Space", "Play / pause"),
			("Ctrl+← / Ctrl+→", "Previous / next track"),
			("Shift+← / Shift+→", "Seek 5 seconds"),
			("Ctrl+↑ / Ctrl+↓", "Volume"),
			("M / S / R", "Mute / shuffle / repeat"),
			("", ""),
			("Navigation", ""),
			("Tab", "Switch sidebar / main content"),
			("↑ / ↓", "Select item"),
			("Page Up / Page Down", "Move one visible page"),
			("Home / End", "First / last item"),
			("Enter", "Activate selected item"),
			("Esc", "Close menu, dialog or help"),
			("Hold Ctrl / Shift / Alt", "Highlight available controls"),
		];
		let right: &[(&str, &str)] = &[
			("Explorer", ""),
			("Backspace", "Parent folder"),
			("Alt+← / Alt+→", "Back / forward history"),
			("F5", "Refresh"),
			("Menu", "Item actions"),
			("", ""),
			("Queue", ""),
			("Delete", "Remove selected item"),
			("Shift+↑ / Shift+↓", "Reorder selected item"),
			("Menu", "Item actions"),
			("", ""),
			("Help", ""),
			("? or F1", "Show or close this help"),
		];
		let columns = [left, right];
		let width = 780.0_f32.min(layout.width - 48.0).max(520.0);
		let padding = 28.0;
		let title_height = 32.0;
		let row_height = 23.0;
		let max_rows = columns
		. iter()
		.map(|column| column.len())
		.max()
		.unwrap_or(0) as f32;
		let height = padding * 2.0 + title_height + max_rows * row_height;
		let panel = Rect::new(
			(layout.width - width) * 0.5,
			((layout.height - height) * 0.5).max(12.0),
			width,
			height,
		);
		self.painter.shadow(panel, 18.0);
		self.painter.rounded_rect(panel, 16.0, theme::ELEVATED);
		self.draw_rounded_border(panel, 16.0, theme::BORDER);
		self.painter.text_in(
			Rect::new(panel.x + padding, panel.y + 20.0, panel.w - padding * 2.0, 28.0),
			"Keyboard shortcuts",
			style(19.0, w700(), theme::TEXT),
			Align::Left,
		);
		let column_gap = 28.0;
		let column_width = (width - padding * 2.0 - column_gap) * 0.5;
		for (column_index, column) in columns.iter().enumerate() {
			let x = panel.x + padding + column_index as f32 * (column_width + column_gap);
			let mut y = panel.y + padding + title_height;
			for (key, description) in column.iter() {
				if description.is_empty() {
					if !key.is_empty() {
						self.painter.text_in(
							Rect::new(x, y + 3.0, column_width, 18.0),
							key,
							style(10.5, w600(), theme::TEXT_MUTED),
							Align::Left,
						);
					}
				} else {
					self.painter.text_in(
						Rect::new(x, y, 150.0, 20.0),
						key,
						style(11.5, w600(), theme::TEXT),
						Align::Left,
					);
					self.painter.text_in(
						Rect::new(x + 150.0, y, column_width - 150.0, 20.0),
						description,
						style(12.0, w400(), theme::TEXT_SECONDARY),
						Align::Left,
					);
				}
				y += row_height;
			}
		}
	}

	fn draw_modifier_hints(&mut self, layout: &Layout, snapshot: &Arc<AppSnapshot>) {
		let suppressed = (
			self.focused.is_some()
			|| self.active.is_some()
			|| self.shortcuts_open
			|| self.context_menu.is_some()
			|| self.queue_menu.is_some()
			|| self.text_menu.is_some()
			|| self.clear_queue_confirm
		);
		let history_available = (
			snapshot.explorer.can_go_back || snapshot.explorer.can_go_forward
		);
		let hints = active_modifier_hints(
			self.modifiers,
			self.layout.mobile,
			suppressed,
			self.focus_zone,
			self.view,
			self.queue_selected.is_some(),
			history_available,
		);
		let mut targets: Vec<Rect> = Vec::new();
		let mut segments: Vec<(&'static str, &'static str)> = Vec::new();
		for hint in hints {
			let item = match hint {
				ModifierHintKind::CtrlTransport => (
					self.hint_geometry.prev_next,
					"Ctrl + ←/→",
					"Previous / next",
				),
				ModifierHintKind::CtrlVolume => (
					self.hint_geometry.volume,
					"Ctrl + ↑/↓",
					"Volume",
				),
				ModifierHintKind::ShiftSeek => (
					self.hint_geometry.seek,
					"Shift + ←/→",
					"Seek 5 seconds",
				),
				ModifierHintKind::ShiftReorder => (
					self.hint_geometry.queue_row,
					"Shift + ↑/↓",
					"Reorder",
				),
				ModifierHintKind::AltHistory => (
					self.hint_geometry.history,
					"Alt + ←/→",
					"Back / forward",
				),
			};
			let (target, key, action) = item;
			segments.push((key, action));
			if let Some(rect) = target {
				targets.push(rect);
			}
		}
		for rect in targets {
			self.painter.rounded_rect(rect, 12.0, theme::ACCENT.with_alpha(0.10));
			self.draw_rounded_border(rect, 12.0, theme::ACCENT.with_alpha(0.9));
		}
		if segments.is_empty() {
			return;
		}
		let key_style = style(11.5, w600(), theme::ACCENT_BRIGHT);
		let action_style = style(12.0, w500(), theme::TEXT);
		let measure: Vec<(f32, f32)> = (
			segments
			. iter()
			.map(|(key, action)| {
				(
					self.painter.measure_text(key, key_style.size, key_style.weight),
					self.painter.measure_text(action, action_style.size, action_style.weight),
				)
			})
			.collect()
		);
		let padding = 14.0;
		let inner_gap = 7.0;
		let item_gap = 20.0;
		let segments_width = (
			measure
			.iter()
			.map(|(key, action)| key + inner_gap + action)
			.sum::<f32>()
			+ item_gap * (segments.len().saturating_sub(1) as f32)
		);
		let width = (segments_width + padding * 2.0).min(layout.width - 16.0);
		let height = 28.0;
		let x = ((layout.width - width) * 0.5).max(8.0);
		let y = (layout.bottom.y - height - 10.0).max(8.0);
		let ribbon = Rect::new(x, y, width, height);
		self.painter.shadow(ribbon, 8.0);
		self.painter.rounded_rect(ribbon, 10.0, theme::ELEVATED);
		self.draw_rounded_border(ribbon, 10.0, theme::ACCENT.with_alpha(0.7));
		let mut cursor = x + padding;
		for (index, (key, action)) in segments.iter().enumerate() {
			let (key_width, action_width) = measure[index];
			self.painter.text_in(
				Rect::new(cursor, y, key_width + 1.0, height),
				key,
				key_style,
				Align::Left,
			);
			cursor += key_width + inner_gap;
			self.painter.text_in(
				Rect::new(cursor, y, action_width + 1.0, height),
				action,
				action_style,
				Align::Left,
			);
			cursor += action_width + item_gap;
		}
	}

	fn draw_overlays(&mut self, layout: &Layout, snapshot: &Arc<AppSnapshot>, now: Instant) {
		if self.shortcuts_open {
			self.draw_shortcuts_overlay(layout);
			return;
		}
		if self.clear_queue_confirm {
			self.draw_clear_queue_dialog(layout, snapshot);
			return;
		}
		// Floating row while dragging a queue item
		if let Some(rect) = self.drag_overlay_rect(layout, snapshot) {
			if let Some(ActiveInteraction::QueueDrag { queue_id, .. }) = self.active.clone() {
				if let Some(entry) = (
					snapshot
					. queue
					. items
					. iter()
					. find(|entry| entry.id == queue_id)
				) {
					self.painter.shadow(rect, 12.0);
					self.painter.rounded_rect(rect, 12.0, theme::ELEVATED);
					self.painter.polyline(
						&[
							(rect.x + 11.0, rect.y + 0.5),
							(rect.right() - 11.0, rect.y + 0.5),
							(rect.right() - 0.5, rect.y + 11.0),
							(rect.right() - 0.5, rect.bottom() - 11.0),
							(rect.right() - 11.0, rect.bottom() - 0.5),
							(rect.x + 11.0, rect.bottom() - 0.5),
							(rect.x + 0.5, rect.bottom() - 11.0),
							(rect.x + 0.5, rect.y + 11.0),
						],
						1.2,
						theme::ACCENT.with_alpha(0.7),
						true,
					);
					icons::draw(
						&mut self.painter,
						rect.x + 22.0,
						rect.y + 26.0,
						Icon::Drag,
						16.0,
						theme::ACCENT,
					);
					self.painter.text_in(
						Rect::new(rect.x + 42.0, rect.y + 7.0, rect.w - 54.0, 20.0),
						entry.track.display_title(),
						style(13.5, w600(), theme::TEXT),
						Align::Left,
					);
					self.painter.text_in(
						Rect::new(rect.x + 42.0, rect.y + 26.0, rect.w - 54.0, 18.0),
						entry.track.display_subtitle(),
						style(12.0, w400(), theme::TEXT_SECONDARY),
						Align::Left,
					);
				}
			}
		}

		// Toast / notice
		if let Some(notice) = snapshot.notice.clone() {
			let (rect, lines, text_height) = self.toast_layout(layout, &notice);
			let text_style = style(13.0, w500(), theme::TEXT);
			let (accent, soft, icon) = match notice.kind {
				NoticeKind::Info => (theme::ACCENT, theme::INFO_SOFT, Icon::Info),
				NoticeKind::Success => (theme::SUCCESS, theme::SUCCESS_SOFT, Icon::Check),
				NoticeKind::Error => (theme::DANGER, theme::DANGER_SOFT, Icon::Warning),
			};
			let id = self.reserve_id();
			let hovered = self.is_hovered(id);
			self.painter.shadow(rect, 12.0);
			self.painter.rounded_rect(rect, 12.0, theme::ELEVATED);
			self.painter.circle(rect.x + 25.0, rect.y + rect.h * 0.5, 12.0, soft);
			icons::draw(
				&mut self.painter,
				rect.x + 25.0,
				rect.y + rect.h * 0.5,
				icon,
				14.0,
				accent,
			);
			let text_x = rect.x + 48.0;
			let mut line_y = rect.y + (rect.h - text_height) * 0.5;
			for line in &lines {
				self.painter.text_in(
					Rect::new(text_x, line_y, rect.w - 62.0, 18.0),
					line,
					text_style,
					Align::Left,
				);
				line_y += 18.0;
			}
			icons::draw(
				&mut self.painter,
				rect.right() - 18.0,
				rect.y + 18.0,
				Icon::Close,
				12.0,
				if hovered { theme::TEXT } else { theme::TEXT_MUTED },
			);
			self.push_hotspot(id, rect, Action::DismissNotice(notice.id), CursorKind::PointingHand);
		}

		// Context menu
		if let Some(menu) = self.context_menu.clone() {
			let progress = (
				self
				. back_progress_matching(|target| matches!(target, BackTarget::ContextMenu))
			);
			self.with_back_fade_layer(progress, 8.0, |ui| {
				ui.draw_context_menu(layout, &menu);
			});
		}

		// Queue item menu
		if let Some(menu) = self.queue_menu {
			let progress = (
				self
				. back_progress_matching(|target| matches!(target, BackTarget::QueueMenu))
			);
			self.with_back_fade_layer(progress, 8.0, |ui| {
				ui.draw_queue_menu(layout, snapshot, &menu);
			});
		}

		// Text field menu (long press on a text box)
		if let Some(menu) = self.text_menu {
			let progress = (
				self
				. back_progress_matching(|target| matches!(target, BackTarget::TextMenu))
			);
			self.with_back_fade_layer(progress, 8.0, |ui| {
				ui.draw_text_menu(layout, &menu);
			});
		}

		// Tooltip
		if let Some((rect, label)) = self.tooltip_layout(layout, now) {
			self.painter.shadow(rect, 8.0);
			self.painter.rounded_rect(rect, 8.0, theme::ELEVATED);
			self.draw_rounded_border(rect, 8.0, theme::BORDER);
			self.painter.text_in(
				rect,
				label,
				style(12.0, w500(), theme::TEXT),
				Align::Center,
			);
		}
	}

	fn draw_context_menu(&mut self, layout: &Layout, menu: &ContextMenu) {
		self.add_hotspot(
			Rect::new(0.0, 0.0, layout.width, layout.height),
			Action::DismissMenu,
			CursorKind::Default,
		);
		let item_height = CONTEXT_MENU_ITEM_HEIGHT;
		let rect = context_menu_rect(layout, menu);
		self.draw_popup_panel(rect);
		self.draw_popup_header(rect, menu.track.display_title());
		let items = [
			("Play now", Icon::Play, Action::ContextPlayNow, MenuRowTone::Accent),
			("Play next", Icon::PlayNext, Action::ContextPlayNext, MenuRowTone::Normal),
			("Add to queue", Icon::ListPlus, Action::ContextAddToQueue, MenuRowTone::Normal),
		];
		for (index, (label, icon, action, tone)) in items.into_iter().enumerate() {
			let item_rect = Rect::new(
				rect.x + 6.0,
				rect.y + CONTEXT_MENU_HEADER_HEIGHT + 5.0 + index as f32 * item_height,
				rect.w - 12.0,
				item_height - 2.0,
			);
			self.draw_popup_row(
				item_rect,
				label,
				Some(icon),
				action,
				tone,
				true,
				menu.selected == index,
			);
		}
	}

	fn draw_queue_menu(
		&mut self,
		layout: &Layout,
		snapshot: &Arc<AppSnapshot>,
		menu: &QueueMenu,
	) {
		let Some(entry) = (
			snapshot
			. queue
			. items
			. iter()
			. find(|entry| entry.id == menu.queue_id)
		) else {
			return;
		};
		self.add_hotspot(
			Rect::new(0.0, 0.0, layout.width, layout.height),
			Action::DismissQueueMenu,
			CursorKind::Default,
		);
		let item_height = CONTEXT_MENU_ITEM_HEIGHT;
		let rect = queue_menu_rect(layout, menu);
		self.draw_popup_panel(rect);
		self.draw_popup_header(rect, entry.track.display_title());
		let reveal_enabled = entry.track.explorer_location(&snapshot.settings).is_ok();
		let items = [
			(
				"Show in explorer",
				Icon::Locate,
				Action::QueueReveal(menu.queue_id),
				MenuRowTone::Normal,
				reveal_enabled,
			),
			(
				"Remove from queue",
				Icon::Trash,
				Action::QueueRemove(menu.queue_id),
				MenuRowTone::Danger,
				true,
			),
		];
		for (index, (label, icon, action, tone, enabled)) in items.into_iter().enumerate() {
			let item_rect = Rect::new(
				rect.x + 6.0,
				rect.y + CONTEXT_MENU_HEADER_HEIGHT + 5.0 + index as f32 * item_height,
				rect.w - 12.0,
				item_height - 2.0,
			);
			self.draw_popup_row(
				item_rect,
				label,
				Some(icon),
				action,
				tone,
				enabled,
				menu.selected == index,
			);
		}
	}

	fn draw_text_menu(&mut self, layout: &Layout, menu: &TextFieldMenu) {
		self.add_hotspot(
			Rect::new(0.0, 0.0, layout.width, layout.height),
			Action::DismissTextMenu,
			CursorKind::Default,
		);
		let has_selection = self.has_text_selection();
		let items = text_menu_items(has_selection);
		let item_height = CONTEXT_MENU_ITEM_HEIGHT;
		let rect = text_menu_rect(layout, menu, has_selection);
		self.draw_popup_panel(rect);
		for (index, (label, action, is_primary)) in items.into_iter().enumerate() {
			let item_rect = Rect::new(
				rect.x + 6.0,
				rect.y + 5.0 + index as f32 * item_height,
				rect.w - 12.0,
				item_height - 2.0,
			);
			let tone = if is_primary { MenuRowTone::Accent } else { MenuRowTone::Normal };
			self.draw_popup_row(item_rect, label, None, action, tone, true, false);
		}
	}
}

fn popup_menu_rect(layout: &Layout, x: f32, y: f32, width: f32, height: f32) -> Rect {
	Rect::new(x, y, width, height)
	. clamp_within(layout.width - 8.0, layout.height - 8.0)
}

fn context_menu_rect(layout: &Layout, menu: &ContextMenu) -> Rect {
	let height = CONTEXT_MENU_HEADER_HEIGHT + CONTEXT_MENU_ITEM_HEIGHT * 3.0 + 10.0;
	popup_menu_rect(layout, menu.x, menu.y, CONTEXT_MENU_WIDTH, height)
}

fn queue_menu_rect(layout: &Layout, menu: &QueueMenu) -> Rect {
	let height = CONTEXT_MENU_HEADER_HEIGHT + CONTEXT_MENU_ITEM_HEIGHT * 2.0 + 10.0;
	popup_menu_rect(layout, menu.x, menu.y, CONTEXT_MENU_WIDTH, height)
}

pub(super) fn text_menu_items(has_selection: bool) -> Vec<(&'static str, Action, bool)> {
	let mut items = vec![
		("Paste", Action::TextMenuPaste, true),
		("Select all", Action::TextMenuSelectAll, false),
	];
	if has_selection {
		items.push(("Copy", Action::TextMenuCopy, false));
		items.push(("Cut", Action::TextMenuCut, false));
	}
	items
}

fn text_menu_rect(layout: &Layout, menu: &TextFieldMenu, has_selection: bool) -> Rect {
	let width = 190.0_f32.min(layout.width - 16.0);
	let rows = if has_selection { 4.0 } else { 2.0 };
	let height = CONTEXT_MENU_ITEM_HEIGHT * rows + 10.0;
	popup_menu_rect(layout, menu.x, menu.y, width, height)
}

fn rounded_outline(rect: Rect, radius: f32) -> Vec<(f32, f32)> {
	if radius <= 0.5 {
		return vec![
			(rect.x, rect.y),
			(rect.right(), rect.y),
			(rect.right(), rect.bottom()),
			(rect.x, rect.bottom()),
		];
	}
	let segments = 6;
	let corners = [
		(
			rect.x + radius,
			rect.y + radius,
			std::f32::consts::PI,
			1.5 * std::f32::consts::PI,
		),
		(
			rect.right() - radius,
			rect.y + radius,
			1.5 * std::f32::consts::PI,
			2.0 * std::f32::consts::PI,
		),
		(
			rect.right() - radius,
			rect.bottom() - radius,
			0.0,
			0.5 * std::f32::consts::PI,
		),
		(
			rect.x + radius,
			rect.bottom() - radius,
			0.5 * std::f32::consts::PI,
			std::f32::consts::PI,
		),
	];
	let mut points = Vec::with_capacity(4 * (segments + 1));
	for (cx, cy, start, end) in corners {
		for step in 0..=segments {
			let t = step as f32 / segments as f32;
			let angle = start + (end - start) * t;
			points.push((cx + angle.cos() * radius, cy + angle.sin() * radius));
		}
	}
	points
}

pub(super) fn ease_out_cubic(progress: f32) -> f32 {
	let remaining = 1.0 - progress.clamp(0.0, 1.0);
	1.0 - remaining * remaining * remaining
}

fn badge_bump_curve(progress: f32) -> f32 {
	let rise = 0.35;
	if progress < rise {
		ease_out_cubic(progress / rise)
	} else {
		1.0 - ease_out_cubic((progress - rise) / (1.0 - rise))
	}
}

fn keep_awake_button_rect(layout: &Layout) -> Rect {
	Rect::new(
		layout.main.right() - KEEP_AWAKE_BUTTON_RIGHT_MARGIN - KEEP_AWAKE_BUTTON_SIZE,
		layout.main.y + 22.0,
		KEEP_AWAKE_BUTTON_SIZE,
		KEEP_AWAKE_BUTTON_SIZE,
	)
}

pub(super) fn tooltip_rect(anchor: Rect, text_width: f32, layout: &Layout) -> Rect {
	let width = text_width + 20.0;
	let height = 26.0;
	let gap = 7.0;
	let above_y = anchor.y - height - gap;
	let y = if above_y >= 8.0 {
		above_y
	} else {
		anchor.bottom() + gap
	};
	let centered = anchor.x + anchor.w * 0.5 - width * 0.5;
	let x = centered.clamp(8.0, (layout.width - width - 8.0).max(8.0));
	Rect::new(x, y, width, height)
}

fn expand_overlay_rect(rect: Rect, margin: f32) -> Rect {
	Rect::new(rect.x - margin, rect.y - margin, rect.w + margin * 2.0, rect.h + margin * 2.0)
}

pub(super) fn fresh_caret(ui: &Ui) -> bool {
	(Instant::now().duration_since(ui.last_caret_toggle).as_millis() / 530) % 2 == 0
}
