use std::sync::Arc;
use std::time::Instant;

use legato_engine::model::{format_duration, AppSnapshot, PlaybackStatus, RepeatMode};

use crate::icons::{self, Icon};
use crate::paint::{Align, Color, Rect};
use crate::theme::{self, style, w400, w500, w600};
use crate::ui::{Action, ActiveInteraction, CursorKind, Layout, TooltipTarget, Ui};

const TIME_LABEL_WIDTH: f32 = 38.0;
const SEEK_INSET: f32 = 48.0;

fn repeat_tooltip(mode: RepeatMode) -> &'static str {
	match mode {
		RepeatMode::Off => "Repeat is off — click to repeat all tracks",
		RepeatMode::All => "Repeating all tracks — click to repeat only the current track",
		RepeatMode::One => "Repeating the current track — click to pause after the current track",
		RepeatMode::PauseAfterCurrent => {
			"Pausing after the current track — click to turn repeat off"
		}
	}
}

fn repeat_icon(mode: RepeatMode) -> Icon {
	match mode {
		RepeatMode::One => Icon::RepeatOne,
		RepeatMode::PauseAfterCurrent => Icon::PauseAfterCurrent,
		RepeatMode::Off | RepeatMode::All => Icon::Repeat,
	}
}

impl Ui {
	pub(super) fn draw_bottom_bar(&mut self, layout: &Layout, snapshot: &Arc<AppSnapshot>) {
		let bottom = layout.bottom;
		self.painter.rect(bottom, theme::BOTTOM_BG);
		self.painter.rect(Rect::new(bottom.x, bottom.y, bottom.w, 1.0), theme::BORDER_SOFT);

		let current = snapshot.queue.current();
		let next = snapshot.queue.next();
		let status = snapshot.playback.status;

		// ----- Left: now playing -----
		let artwork = Rect::new(22.0, bottom.y + 22.0, 72.0, 72.0);
		if current.is_some() {
			self.painter.rounded_rect_gradient(
				artwork,
				16.0,
				Color::hex(0x4a4030),
				Color::hex(0x29251f),
			);
			self.painter.rounded_rect(artwork.inset(1.0), 15.0, Color::alpha(0xffffff, 0.0));
			icons::draw(
				&mut self.painter,
				artwork.x + 36.0,
				artwork.y + 36.0,
				Icon::MusicNote,
				32.0,
				theme::ACCENT,
			);
		} else {
			self.painter.rounded_rect(artwork, 16.0, theme::ELEVATED);
			icons::draw(
				&mut self.painter,
				artwork.x + 36.0,
				artwork.y + 36.0,
				Icon::MusicNote,
				30.0,
				theme::TEXT_FAINT,
			);
		}
		let text_x = 108.0;
		let text_width = 138.0;
		self.painter.circle(
			text_x + 4.0,
			bottom.y + 31.0,
			3.0,
			if status == PlaybackStatus::Playing { theme::ACCENT } else { theme::TEXT_FAINT },
		);
		let now_label = if status == PlaybackStatus::Paused { "PAUSED" } else { "NOW PLAYING" };
		self.painter.text_in(
			Rect::new(text_x + 13.0, bottom.y + 20.0, text_width, 20.0),
			now_label,
			style(10.0, w600(), theme::TEXT_MUTED),
			Align::Left,
		);
		let (title, subtitle) = match current {
			Some(entry) => (
				entry.track.display_title().to_string(),
				entry.track.display_subtitle().to_string(),
			),
			None => ("Nothing playing".to_string(), "Pick a track to begin".to_string()),
		};
		self.painter.text_in(
			Rect::new(text_x, bottom.y + 42.0, text_width, 24.0),
			&title,
			style(
				15.0,
				w600(),
				if current.is_some() { theme::TEXT } else { theme::TEXT_SECONDARY },
			),
			Align::Left,
		);
		self.painter.text_in(
			Rect::new(text_x, bottom.y + 66.0, text_width, 20.0),
			&subtitle,
			style(12.5, w400(), theme::TEXT_SECONDARY),
			Align::Left,
		);

		// ----- Center: transport and seek -----
		let center_x = layout.width * 0.5;
		let controls_y = bottom.y + 39.0;
		let shuffle_active = snapshot.queue.shuffle;
		let repeat_mode = snapshot.queue.repeat;
		let repeat_active = repeat_mode != RepeatMode::Off;
		self.transport_button(
			center_x - 86.0,
			controls_y,
			Icon::Shuffle,
			shuffle_active,
			shuffle_active,
			Some(Action::ToggleShuffle),
			None,
		);
		let has_previous = current.is_some();
		self.transport_button(
			center_x - 44.0,
			controls_y,
			Icon::Previous,
			false,
			has_previous,
			has_previous.then_some(Action::TransportPrevious),
			None,
		);

		// Play / pause
		{
			let enabled = current.is_some();
			let id = self.reserve_id();
			let hovered = self.is_hovered(id) && enabled;
			let radius = 23.0;
			let (fill, icon_color) = if !enabled {
				(theme::ELEVATED, theme::TEXT_MUTED)
			} else if hovered {
				(theme::ACCENT_BRIGHT, theme::ACCENT_DARK)
			} else {
				(theme::ACCENT, theme::ACCENT_DARK)
			};
			if hovered {
				self.painter.circle(
					center_x,
					controls_y,
					radius + 3.0,
					theme::ACCENT.with_alpha(0.16),
				);
			}
			self.painter.circle(center_x, controls_y, radius, fill);
			let icon = if status == PlaybackStatus::Playing { Icon::Pause } else { Icon::Play };
			let offset = if icon == Icon::Play { 1.5 } else { 0.0 };
			icons::draw(&mut self.painter, center_x + offset, controls_y, icon, 19.0, icon_color);
			let hit = Rect::new(
				center_x - radius - 2.0,
				controls_y - radius - 2.0,
				radius * 2.0 + 4.0,
				radius * 2.0 + 4.0,
			);
			self.push_hotspot(id, hit, Action::TransportPlayPause, CursorKind::PointingHand);
		}

		let has_next = snapshot.queue.next().is_some();
		if has_previous || has_next {
			self.hint_geometry.prev_next = Some(Rect::new(
				center_x - 65.0,
				controls_y - 21.0,
				130.0,
				42.0,
			));
		}
		self.transport_button(
			center_x + 44.0,
			controls_y,
			Icon::Next,
			false,
			has_next,
			has_next.then_some(Action::TransportNext),
			None,
		);
		self.transport_button(
			center_x + 86.0,
			controls_y,
			repeat_icon(repeat_mode),
			repeat_active,
			true,
			Some(Action::CycleRepeat),
			Some(repeat_tooltip(repeat_mode)),
		);

		// Seek row
		let seek_y = bottom.y + 87.0;
		let region_left = 256.0;
		let region_right = layout.width - 256.0;
		if region_right - region_left > 180.0 {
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
				12.0,
				w500(),
				if active_preview.is_some() { theme::ACCENT_BRIGHT } else { theme::TEXT_SECONDARY },
			);
			self.painter.text_in(
				Rect::new(region_left, seek_y - 9.0, TIME_LABEL_WIDTH, 18.0),
				&format_duration(display_position),
				elapsed_style,
				Align::Right,
			);
			let track = Rect::new(
				region_left + SEEK_INSET,
				seek_y - 2.0,
				(region_right - region_left - SEEK_INSET * 2.0).max(20.0),
				4.0,
			);
			self.seek_rect = if duration > 0 { track } else { Rect::default() };
			if duration > 0 {
				self.hint_geometry.seek = Some(Rect::new(
					region_left - 4.0,
					seek_y - 16.0,
					region_right - region_left + 8.0,
					32.0,
				));
			}
			let id = self.reserve_id();
			let hovered = self.is_hovered(id) && duration > 0;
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
				let fill_rect = Rect::new(track.x, track.y, (track.w * ratio).max(4.0), track.h);
				self.painter.rounded_rect(
					fill_rect,
					2.0,
					if hovered || active_preview.is_some() {
						theme::ACCENT_BRIGHT
					} else {
						theme::ACCENT
					},
				);
			}
			if duration > 0 {
				let knob_x = track.x + track.w * ratio;
				let knob_radius = if hovered || active_preview.is_some() { 6.5 } else { 5.0 };
				self.painter.circle(knob_x, seek_y, knob_radius + 2.0, theme::BOTTOM_BG);
				self.painter.circle(knob_x, seek_y, knob_radius, theme::TEXT);
				let hit = Rect::new(track.x - 8.0, seek_y - 14.0, track.w + 16.0, 28.0);
				self.push_hotspot(id, hit, Action::SeekBar, CursorKind::PointingHand);
			}
			self.painter.text_in(
				Rect::new(region_right - TIME_LABEL_WIDTH, seek_y - 9.0, TIME_LABEL_WIDTH, 18.0),
				&format_duration(duration),
				style(12.0, w500(), theme::TEXT_MUTED),
				Align::Left,
			);
		}

		// ----- Right: next in queue and volume -----
		let right_x = layout.width - 252.0;
		let right_w = 236.0;
		self.painter.text_in(
			Rect::new(right_x, bottom.y + 19.0, right_w, 18.0),
			"NEXT IN QUEUE",
			style(10.0, w600(), theme::TEXT_MUTED),
			Align::Left,
		);
		match next {
			Some(entry) => {
				self.painter.text_in(
					Rect::new(right_x, bottom.y + 38.0, right_w, 22.0),
					entry.track.display_title(),
					style(14.0, w600(), theme::TEXT),
					Align::Left,
				);
				self.painter.text_in(
					Rect::new(right_x, bottom.y + 58.0, right_w, 20.0),
					entry.track.display_subtitle(),
					style(12.0, w400(), theme::TEXT_SECONDARY),
					Align::Left,
				);
			}
			None => {
				self.painter.text_in(
					Rect::new(right_x, bottom.y + 38.0, right_w, 22.0),
					"Queue is empty",
					style(14.0, w500(), theme::TEXT_SECONDARY),
					Align::Left,
				);
				self.painter.text_in(
					Rect::new(right_x, bottom.y + 58.0, right_w, 20.0),
					"Add a track from any folder",
					style(12.0, w400(), theme::TEXT_MUTED),
					Align::Left,
				);
			}
		}
		// Volume row
		let volume_y = bottom.y + 90.0;
		let drag_value = match self.active {
			Some(ActiveInteraction::Volume { value }) => Some(value),
			_ => None,
		};
		let muted = snapshot.playback.muted;
		let effective = (
			drag_value
			. unwrap_or(if muted { 0.0 } else { snapshot.playback.volume })
			. clamp(0.0, 1.0)
		);
		{
			let mute_rect = Rect::new(right_x - 2.0, volume_y - 15.0, 30.0, 30.0);
			let id = self.reserve_id();
			let hovered = self.is_hovered(id);
			if hovered {
				self.painter.rounded_rect(mute_rect, 8.0, theme::HOVER);
			}
			let icon = if muted || effective <= 0.001 { Icon::VolumeMute } else { Icon::Volume };
			icons::draw(
				&mut self.painter,
				mute_rect.x + 15.0,
				volume_y,
				icon,
				17.0,
				if hovered { theme::TEXT } else { theme::TEXT_SECONDARY },
			);
			self.push_hotspot(id, mute_rect, Action::ToggleMute, CursorKind::PointingHand);
		}
		let track = Rect::new(right_x + 36.0, volume_y - 2.0, 130.0, 4.0);
		self.volume_rect = track;
		let volume_id = self.reserve_id();
		let volume_hovered = self.is_hovered(volume_id) || drag_value.is_some();
		self.painter.rounded_rect(track, 2.0, Color::alpha(0xffffff, 0.14));
		if effective > 0.0 {
			let fill = Rect::new(track.x, track.y, (track.w * effective).max(4.0), track.h);
			self.painter.rounded_rect(
				fill,
				2.0,
				if volume_hovered { theme::ACCENT_BRIGHT } else { theme::ACCENT },
			);
		}
		let knob_x = track.x + track.w * effective;
		self.painter.circle(
			knob_x,
			volume_y,
			if volume_hovered { 6.0 } else { 4.5 },
			if muted { theme::TEXT_MUTED } else { theme::TEXT },
		);
		self.push_hotspot(
			volume_id,
			Rect::new(track.x - 8.0, volume_y - 14.0, track.w + 16.0, 28.0),
			Action::VolumeBar,
			CursorKind::PointingHand,
		);
		let percent = format!("{}%", (effective * 100.0).round() as i32);
		self.painter.text_in(
			Rect::new(right_x + 174.0, volume_y - 9.0, 60.0, 18.0),
			&percent,
			style(11.5, w500(), if muted { theme::TEXT_MUTED } else { theme::TEXT_SECONDARY }),
			Align::Right,
		);
		self.hint_geometry.volume = Some(Rect::new(
			right_x - 6.0,
			volume_y - 18.0,
			242.0,
			36.0,
		));
	}

	fn transport_button(
		&mut self,
		cx: f32,
		cy: f32,
		icon: Icon,
		active: bool,
		enabled: bool,
		action: Option<Action>,
		tooltip: Option<&'static str>,
	) {
		let id = self.reserve_id();
		let hovered = enabled && self.is_hovered(id);
		let radius = 17.0;
		if hovered {
			self.painter.circle(cx, cy, radius, theme::HOVER);
		}
		let color = if !enabled {
			theme::TEXT_FAINT
		} else if active {
			if hovered { theme::ACCENT_BRIGHT } else { theme::ACCENT }
		} else if hovered {
			theme::TEXT
		} else {
			theme::TEXT_SECONDARY
		};
		icons::draw(&mut self.painter, cx, cy, icon, 19.0, color);
		if active && enabled {
			self.painter.circle(cx, cy + 14.0, 2.0, theme::ACCENT);
		}
		if let Some(action) = action {
			let hit = Rect::new(cx - radius, cy - radius, radius * 2.0, radius * 2.0);
			self.push_hotspot(id, hit, action, CursorKind::PointingHand);
			if let Some(label) = tooltip {
				self.tooltip_targets.push(TooltipTarget { id, rect: hit, label });
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn repeat_tooltips_describe_current_and_next_modes() {
		let cases = [
			(
				RepeatMode::Off,
				RepeatMode::All,
				Icon::Repeat,
				"Repeat is off — click to repeat all tracks",
			),
			(
				RepeatMode::All,
				RepeatMode::One,
				Icon::Repeat,
				"Repeating all tracks — click to repeat only the current track",
			),
			(
				RepeatMode::One,
				RepeatMode::PauseAfterCurrent,
				Icon::RepeatOne,
				"Repeating the current track — click to pause after the current track",
			),
			(
				RepeatMode::PauseAfterCurrent,
				RepeatMode::Off,
				Icon::PauseAfterCurrent,
				"Pausing after the current track — click to turn repeat off",
			),
		];
		for (mode, next, icon, label) in cases {
			assert_eq!(mode.next(), next);
			assert_eq!(repeat_icon(mode), icon);
			assert_eq!(repeat_tooltip(mode), label);
		}
	}
}
