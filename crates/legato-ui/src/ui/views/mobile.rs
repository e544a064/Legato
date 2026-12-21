use std::sync::Arc;
use std::time::Instant;

use legato_engine::model::{format_duration, AppSnapshot, PlaybackStatus};

use crate::icons::{self, Icon};
use crate::paint::{Align, Color, Rect};
use crate::theme::{self, style, w400, w500, w600};
use crate::ui::{
	Action,
	ActiveInteraction,
	CursorKind,
	Layout,
	MainView,
	Ui,
};

const MOBILE_TIME_WIDTH: f32 = 34.0;

impl Ui {
	pub(super) fn draw_mobile_player(
		&mut self,
		layout: &Layout,
		snapshot: &Arc<AppSnapshot>,
	) {
		let area = layout.player;
		if area.h <= 1.0 || area.w <= 1.0 {
			return;
		}
		self.painter.rect(area, theme::BOTTOM_BG);
		self.painter.rect(Rect::new(area.x, area.y, area.w, 1.0), theme::BORDER_SOFT);
		let insets = self.insets;
		let inner_left = area.x + insets.left + 14.0;
		let inner_right = area.right() - insets.right - 14.0;
		let inner_width = (inner_right - inner_left).max(20.0);
		let current = snapshot.queue.current();
		let next = snapshot.queue.next();
		let status = snapshot.playback.status;

		let center_x = inner_left + inner_width * 0.5;
		let controls_y = area.y + 39.0;
		let side_gap = 68.0;
		let side_width = ((inner_width * 0.5 - side_gap).max(40.0)).min(166.0);
		let left_x = inner_left;
		let right_x = inner_right - side_width;

		let left_title = (
			current
			. map(|entry| entry.track.display_title().to_string())
			. unwrap_or_else(|| "Nothing playing".to_string())
		);
		let left_subtitle = (
			current
			. map(|entry| entry.track.display_subtitle().to_string())
			. unwrap_or_else(|| "Pick a track to begin".to_string())
		);
		self.draw_mobile_meta(
			left_x,
			area.y + 11.0,
			side_width,
			if status == PlaybackStatus::Paused { "PAUSED" } else { "NOW PLAYING" },
			&left_title,
			&left_subtitle,
			current.is_some(),
		);
		let (right_title, right_subtitle, right_active) = match next {
			Some(entry) => (
				entry.track.display_title().to_string(),
				entry.track.display_subtitle().to_string(),
				true,
			),
			None => (
				"Queue is empty".to_string(),
				"Pick a track from a source".to_string(),
				false,
			),
		};
		self.draw_mobile_meta(
			right_x,
			area.y + 11.0,
			side_width,
			"NEXT IN QUEUE",
			&right_title,
			&right_subtitle,
			right_active,
		);

		self.mobile_transport_button(
			center_x - 46.0,
			controls_y,
			Icon::Previous,
			current.is_some(),
			Action::TransportPrevious,
		);
		{
			let enabled = current.is_some();
			let id = self.reserve_id();
			let radius = 21.0;
			let fill = if enabled { theme::ACCENT } else { theme::ELEVATED };
			let icon_color = if enabled { theme::ACCENT_DARK } else { theme::TEXT_MUTED };
			self.painter.circle(center_x, controls_y, radius, fill);
			let icon = if status == PlaybackStatus::Playing { Icon::Pause } else { Icon::Play };
			let offset = if icon == Icon::Play { 1.5 } else { 0.0 };
			icons::draw(
				&mut self.painter,
				center_x + offset,
				controls_y,
				icon,
				17.0,
				icon_color,
			);
			if enabled {
				let hit = Rect::new(
					center_x - 28.0,
					controls_y - 28.0,
					56.0,
					56.0,
				);
				self.push_hotspot(id, hit, Action::TransportPlayPause, CursorKind::PointingHand);
			}
		}
		self.mobile_transport_button(
			center_x + 46.0,
			controls_y,
			Icon::Next,
			next.is_some(),
			Action::TransportNext,
		);

		let seek_y = area.bottom() - 25.0;
		let duration = snapshot.playback.duration_ms;
		let active_preview = match self.active {
			Some(ActiveInteraction::Seek { preview_ms }) => Some(preview_ms),
			_ => None,
		};
		let display_position = match active_preview {
			Some(preview) => preview,
			None => {
				let mut position = snapshot.playback.position_ms;
				if status == PlaybackStatus::Playing && duration > 0 {
					let elapsed = (
						Instant::now()
						. duration_since(self.snapshot_received_at)
						. as_millis() as u64
					);
					position = position.saturating_add(elapsed).min(duration);
				}
				position
			}
		};
		let elapsed_style = style(
			11.0,
			w500(),
			if active_preview.is_some() { theme::ACCENT_BRIGHT } else { theme::TEXT_MUTED },
		);
		self.painter.text_in(
			Rect::new(inner_left, seek_y - 9.0, MOBILE_TIME_WIDTH, 18.0),
			&format_duration(display_position),
			elapsed_style,
			Align::Right,
		);
		let track = Rect::new(
			inner_left + MOBILE_TIME_WIDTH + 8.0,
			seek_y - 2.0,
			(inner_width - MOBILE_TIME_WIDTH * 2.0 - 16.0).max(20.0),
			4.0,
		);
		self.seek_rect = if duration > 0 { track } else { Rect::default() };
		let ratio = if duration > 0 {
			(display_position as f32 / duration as f32).clamp(0.0, 1.0)
		} else {
			0.0
		};
		let track_color = if duration > 0 {
			Color::alpha(0xffffff, 0.14)
		} else {
			Color::alpha(0xffffff, 0.06)
		};
		self.painter.rounded_rect(track, 2.0, track_color);
		if duration > 0 && ratio > 0.0 {
			let fill = Rect::new(track.x, track.y, (track.w * ratio).max(4.0), track.h);
			self.painter.rounded_rect(
				fill,
				2.0,
				if active_preview.is_some() { theme::ACCENT_BRIGHT } else { theme::ACCENT },
			);
		}
		if duration > 0 {
			let knob_x = track.x + track.w * ratio;
			let radius = if active_preview.is_some() { 6.5 } else { 5.0 };
			self.painter.circle(knob_x, seek_y, radius + 2.0, theme::BOTTOM_BG);
			self.painter.circle(knob_x, seek_y, radius, theme::TEXT);
			let hit = Rect::new(
				inner_left,
				seek_y - 18.0,
				inner_width,
				36.0,
			);
			let id = self.reserve_id();
			self.push_hotspot(id, hit, Action::SeekBar, CursorKind::PointingHand);
		}
		self.painter.text_in(
			Rect::new(inner_right - MOBILE_TIME_WIDTH, seek_y - 9.0, MOBILE_TIME_WIDTH, 18.0),
			&format_duration(duration),
			style(11.0, w500(), theme::TEXT_MUTED),
			Align::Left,
		);
	}

	fn draw_mobile_meta(
		&mut self,
		x: f32,
		y: f32,
		width: f32,
		label: &str,
		title: &str,
		subtitle: &str,
		active: bool,
	) {
		self.painter.text_in(
			Rect::new(x, y, width, 14.0),
			label,
			style(8.5, w600(), theme::TEXT_MUTED),
			Align::Left,
		);
		self.painter.text_in(
			Rect::new(x, y + 14.0, width, 20.0),
			title,
			style(
				12.5,
				w600(),
				if active { theme::TEXT } else { theme::TEXT_SECONDARY },
			),
			Align::Left,
		);
		self.painter.text_in(
			Rect::new(x, y + 33.0, width, 17.0),
			subtitle,
			style(10.5, w400(), theme::TEXT_SECONDARY),
			Align::Left,
		);
	}

	fn mobile_transport_button(
		&mut self,
		cx: f32,
		cy: f32,
		icon: Icon,
		enabled: bool,
		action: Action,
	) {
		let id = self.reserve_id();
		let hovered = enabled && self.is_hovered(id);
		if hovered {
			self.painter.circle(cx, cy, 18.0, theme::HOVER);
		}
		icons::draw(
			&mut self.painter,
			cx,
			cy,
			icon,
			18.0,
			if !enabled {
				theme::TEXT_FAINT
			} else if hovered {
				theme::TEXT
			} else {
				theme::TEXT_SECONDARY
			},
		);
		if enabled {
			let hit = Rect::new(cx - 24.0, cy - 24.0, 48.0, 48.0);
			self.push_hotspot(id, hit, action, CursorKind::PointingHand);
		}
	}

	pub(super) fn draw_mobile_nav(&mut self, layout: &Layout) {
		let area = layout.nav;
		if area.h <= 1.0 || area.w <= 1.0 {
			return;
		}
		self.painter.rect(area, theme::SIDEBAR_BG);
		self.painter.rect(Rect::new(area.x, area.y, area.w, 1.0), theme::BORDER);
		let insets = self.insets;
		let content = Rect::new(
			area.x + insets.left,
			area.y,
			(area.w - insets.left - insets.right).max(20.0),
			(area.h - insets.bottom).max(20.0),
		);
		let tab_width = content.w * 0.25;
		let selected_source = (
			self.view == MainView::Sources || self.view == MainView::Explorer
		);
		let tabs = [
			(
				Icon::Queue,
				"Queue",
				self.view == MainView::Queue,
				true,
				Some(Action::ShowQueue),
			),
			(Icon::Library, "Library", false, false, None),
			(Icon::Folder, "Sources", selected_source, true, Some(Action::ShowSources)),
			(
				Icon::Settings,
				"Settings",
				self.view == MainView::Settings,
				true,
				Some(Action::ShowSettings { tab: self.settings_tab }),
			),
		];
		for (index, (icon, label, selected, enabled, action)) in tabs.into_iter().enumerate() {
			let rect = Rect::new(
				content.x + index as f32 * tab_width,
				content.y,
				tab_width,
				content.h,
			);
			let id = self.reserve_id();
			let hovered = enabled && self.is_hovered(id);
			let color = if !enabled {
				theme::TEXT_FAINT
			} else if selected {
				theme::ACCENT_BRIGHT
			} else if hovered {
				theme::TEXT
			} else {
				theme::TEXT_SECONDARY
			};
			let icon_size = if icon == Icon::Queue { 20.0 } else { 19.0 };
			icons::draw(
				&mut self.painter,
				rect.x + rect.w * 0.5,
				rect.y + rect.h * 0.5 - 8.0,
				icon,
				icon_size,
				color,
			);
			self.painter.text_in(
				Rect::new(rect.x, rect.y + rect.h * 0.5 + 7.0, rect.w, 16.0),
				label,
				style(10.5, if selected { w600() } else { w500() }, color),
				Align::Center,
			);
			if selected {
				self.painter.rounded_rect(
					Rect::new(rect.x + rect.w * 0.5 - 14.0, rect.y + 5.0, 28.0, 3.0),
					1.5,
					theme::ACCENT,
				);
			}
			if let Some(action) = action.filter(|_| enabled) {
				self.push_hotspot(id, rect, action, CursorKind::PointingHand);
			}
		}
	}
}
