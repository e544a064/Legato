use std::sync::Arc;

use legato_engine::model::{format_duration, AppSnapshot, PlaybackStatus};

use crate::icons::{self, Icon};
use crate::paint::{Align, Color, Painter, Rect};
use crate::theme::{self, style, w400, w500, w600, w700};
use crate::ui::{
	Action,
	ActiveInteraction,
	BackTarget,
	CursorKind,
	FocusZone,
	Layout,
	QueueGeometry,
	ScrollTarget,
	Ui,
	clear_queue_prompt,
};

use super::{KEEP_AWAKE_HEADER_RESERVE, QUEUE_ROW_HEIGHT};

const QUEUE_ROW_STRETCH: f32 = 6.5;

impl Ui {
	pub(super) fn draw_queue_view(&mut self, layout: &Layout, snapshot: &Arc<AppSnapshot>) {
		let area = layout.main;
		if area.w <= 20.0 || area.h <= 20.0 {
			return;
		}
		let items = &snapshot.queue.items;
		self.painter.text_in(
			Rect::new(area.x + 24.0, area.y + 22.0, 200.0, 36.0),
			"Queue",
			style(25.0, w700(), theme::TEXT),
			Align::Left,
		);
		let count = items.len();
		let meta = if count == 0 {
			"No tracks queued".to_string()
		} else {
			let label = if count == 1 { "track" } else { "tracks" };
			match (snapshot.queue.current_index, snapshot.playback.status) {
				(Some(index), PlaybackStatus::Playing) => format!("{count} {label}  ·  Playing {} of {count}", index + 1),
				(Some(index), PlaybackStatus::Paused) => format!("{count} {label}  ·  Paused at {} of {count}", index + 1),
				(Some(index), PlaybackStatus::Stopped) => format!("{count} {label}  ·  Track {} of {count}", index + 1),
				(None, _) => format!("{count} {label}"),
			}
		};
		self.painter.text_in(
			Rect::new(area.x + 25.0, area.y + 60.0, area.w - 50.0, 20.0),
			&meta,
			style(12.5, w400(), theme::TEXT_MUTED),
			Align::Left,
		);

		let clear_label = "Clear queue";
		let clear_width = (
			self
			. painter
			. measure_text(clear_label, 13.5, w500())
			+ 17.0
			+ 7.0
			+ 30.0
		);
		let clear_action = if clear_queue_prompt(snapshot).is_some() {
			Some(Action::ClearQueue)
		} else {
			None
		};
		let header_reserve = if self.keep_awake_supported && layout.mobile {
			KEEP_AWAKE_HEADER_RESERVE
		} else {
			0.0
		};
		self.draw_secondary_button(
			Rect::new(
				area.right() - 24.0 - header_reserve - clear_width,
				area.y + 22.0,
				clear_width,
				36.0,
			),
			clear_label,
			Some(Icon::Trash),
			clear_action,
		);

		let list_rect = Rect::new(
			area.x + 16.0,
			area.y + 102.0,
			(area.w - 32.0).max(10.0),
			(area.bottom() - area.y - 102.0 - 10.0).max(10.0),
		);
		if items.is_empty() {
			self.queue_geometry = None;
			self.draw_queue_empty(area, list_rect, snapshot);
			return;
		}

		self.queue_geometry = Some(QueueGeometry {
			rows_top: list_rect.y,
			row_height: QUEUE_ROW_HEIGHT,
			len: count,
		});
		let content_height = count as f32 * QUEUE_ROW_HEIGHT;
		let max_scroll = (content_height - list_rect.h + 8.0).max(0.0);
		self.queue_scroll = self.queue_scroll.clamp(0.0, max_scroll);
		self.add_scroll_area(list_rect, ScrollTarget::Queue, max_scroll);
		let overscroll_margin = self.overscroll_margin(ScrollTarget::Queue, QUEUE_ROW_STRETCH);

		self.painter.push_clip(list_rect);
		for (index, entry) in items.iter().enumerate() {
			let row_y = list_rect.y - self.queue_scroll + index as f32 * QUEUE_ROW_HEIGHT;
			if row_y + QUEUE_ROW_HEIGHT + overscroll_margin < list_rect.y {
				continue;
			}
			if row_y - overscroll_margin > list_rect.bottom() {
				break;
			}
			let base_row = Rect::new(
				list_rect.x + 4.0,
				row_y + 2.0,
				list_rect.w - 14.0,
				QUEUE_ROW_HEIGHT - 4.0,
			);
			let row = self.overscroll_deform_row(
				ScrollTarget::Queue,
				list_rect,
				base_row,
				QUEUE_ROW_STRETCH,
			);
			if row.bottom() < list_rect.y || row.y > list_rect.bottom() {
				continue;
			}
			let current = snapshot.queue.current_index == Some(index);
			let selected = self.queue_selected == Some(entry.id);
			let row_id = self.reserve_id();
			let row_hovered = self.pointer_inside && self.active.is_none() && row.contains(
				self.pointer.0,
				self.pointer.1,
			);
			if current {
				self.painter.rounded_rect(row, 11.0, theme::ACCENT_SOFT);
				self.painter.rounded_rect(
					Rect::new(row.x, row.y + 12.0, 3.0, row.h - 24.0),
					1.5,
					theme::ACCENT,
				);
			} else if selected {
				self.painter.rounded_rect(row, 11.0, theme::HOVER_STRONG);
			} else if row_hovered {
				self.painter.rounded_rect(row, 11.0, theme::HOVER);
			}
			if selected && self.focus_zone == FocusZone::Main {
				self.draw_rounded_border(row, 11.0, theme::ACCENT);
				self.hint_geometry.queue_row = Some(row);
			}

			let drag_id = self.reserve_id();
			let drag_hovered = self.is_hovered(drag_id);
			let drag_rect = if self.layout.mobile {
				Rect::new(row.x + 2.0, row.y + 7.0, 28.0, row.h - 14.0)
			} else {
				Rect::new(row.x + 6.0, row.y + 7.0, 28.0, row.h - 14.0)
			};
			if drag_hovered {
				self.painter.rounded_rect(drag_rect, 7.0, theme::HOVER);
			}
			let center_y = row.y + row.h * 0.5;
			if !(self.layout.mobile && current) {
				icons::draw(
					&mut self.painter,
					drag_rect.x + drag_rect.w * 0.5,
					center_y,
					Icon::Drag,
					16.0,
					if drag_hovered { theme::TEXT } else { theme::TEXT_FAINT },
				);
			}

			self.push_hotspot(row_id, row, Action::SelectQueue(entry.id), CursorKind::PointingHand);

			let playing = snapshot.playback.status == PlaybackStatus::Playing;
			if self.layout.mobile {
				if current {
					draw_playing_bars(
						&mut self.painter,
						drag_rect.x + drag_rect.w * 0.5,
						center_y,
						playing,
					);
				}
			} else if current {
				draw_playing_bars(&mut self.painter, row.x + 50.0, center_y, playing);
			} else {
				self.painter.text_in(
					Rect::new(row.x + 34.0, row.y, 32.0, row.h),
					&format!("{}", index + 1),
					style(12.0, w500(), theme::TEXT_FAINT),
					Align::Center,
				);
			}

			let (text_x, title_width, subtitle_width, duration_rect) = if self.layout.mobile {
				(
					row.x + 36.0,
					(row.w - 74.0).max(30.0),
					(row.w - 128.0).max(30.0),
					Rect::new(row.right() - 86.0, row.y + 28.0, 48.0, 18.0),
				)
			} else {
				let trailing = 52.0 + 36.0 + 30.0;
				let width = (row.w - 72.0 - trailing).max(30.0);
				(
					row.x + 72.0,
					width,
					width,
					Rect::new(row.right() - 120.0, row.y, 48.0, row.h),
				)
			};
			self.painter.text_in(
				Rect::new(text_x, row.y + 7.0, title_width, 21.0),
				entry.track.display_title(),
				style(
					14.5,
					w600(),
					if current || selected || row_hovered {
						theme::TEXT
					} else {
						Color::hex(0xe6e2da)
					},
				),
				Align::Left,
			);
			self.painter.text_in(
				Rect::new(text_x, row.y + 28.0, subtitle_width, 18.0),
				entry.track.display_subtitle(),
				style(12.5, w400(), theme::TEXT_SECONDARY),
				Align::Left,
			);
			if let Some(duration_ms) = entry.track.duration_ms {
				self.painter.text_in(
					duration_rect,
					&format_duration(duration_ms),
					style(12.0, w500(), theme::TEXT_MUTED),
					Align::Right,
				);
			}

			if self.layout.mobile {
				let more_rect = Rect::new(
					row.right() - 32.0,
					row.y + (row.h - 34.0) * 0.5,
					26.0,
					34.0,
				);
				self.quick_icon_button(
					more_rect,
					Icon::MoreVertical,
					16.0,
					theme::TEXT_MUTED,
					Action::ShowQueueMenu(entry.id),
					None,
					"Queue options",
					true,
				);
			} else {
				let reveal_enabled = entry.track.explorer_location(&snapshot.settings).is_ok();
				let reveal_rect = Rect::new(
					row.right() - 66.0,
					row.y + (row.h - 30.0) * 0.5,
					30.0,
					30.0,
				);
				self.quick_icon_button(
					reveal_rect,
					Icon::Locate,
					15.0,
					if reveal_enabled { theme::TEXT_MUTED } else { theme::TEXT_FAINT },
					Action::QueueReveal(entry.id),
					None,
					if reveal_enabled { "Show in explorer" } else { "Source unavailable" },
					reveal_enabled,
				);

				let remove_id = self.reserve_id();
				let remove_hovered = self.is_hovered(remove_id);
				let remove_rect = Rect::new(
					row.right() - 36.0,
					row.y + (row.h - 30.0) * 0.5,
					30.0,
					30.0,
				);
				if remove_hovered {
					self.painter.rounded_rect(remove_rect, 8.0, theme::DANGER_SOFT);
				}
				icons::draw(
					&mut self.painter,
					remove_rect.x + 15.0,
					remove_rect.y + 15.0,
					Icon::Close,
					13.0,
					if remove_hovered { theme::DANGER } else { theme::TEXT_MUTED },
				);
				self.push_hotspot(
					remove_id,
					remove_rect,
					Action::QueueRemove(entry.id),
					CursorKind::PointingHand,
				);
			}
			self.push_hotspot(
				drag_id,
				drag_rect,
				Action::QueueDragStart(entry.id),
				CursorKind::Grabbing,
			);
		}

		// Drop indicator while dragging an item.
		if let Some(ActiveInteraction::QueueDrag {
			queue_id,
			target_index: Some(target),
			..
		}) = self.active {
			if let Some(from) = items.iter().position(|entry| entry.id == queue_id) {
				if target != from {
					let line_y = if target < from {
						list_rect.y - self.queue_scroll + target as f32 * QUEUE_ROW_HEIGHT
					} else {
						list_rect.y - self.queue_scroll + (target + 1) as f32 * QUEUE_ROW_HEIGHT
					};
					let y = line_y.clamp(list_rect.y + 2.0, list_rect.bottom() - 3.0);
					let x = list_rect.x + 10.0;
					let w = list_rect.w - 22.0;
					self.painter.rounded_rect(Rect::new(x, y - 1.5, w, 3.0), 1.5, theme::ACCENT);
					self.painter.circle(x, y, 4.0, theme::ACCENT);
					self.painter.circle(x + w, y, 4.0, theme::ACCENT);
				}
			}
		}
		self.painter.pop_clip();
		if max_scroll > 0.5 {
			let track = Rect::new(
				list_rect.right() - 7.0,
				list_rect.y + 4.0,
				4.0,
				list_rect.h - 8.0,
			);
			self.draw_scrollbar(
				ScrollTarget::Queue,
				track,
				list_rect.h,
				self.queue_scroll,
				max_scroll,
				None,
			);
		}
	}

	fn draw_queue_empty(&mut self, area: Rect, list_rect: Rect, snapshot: &Arc<AppSnapshot>) {
		let center_x = area.x + area.w * 0.5;
		let mut y = list_rect.y + list_rect.h * 0.5 - 132.0;
		let tile = Rect::new(center_x - 40.0, y, 80.0, 80.0);
		self.painter.rounded_rect(tile, 24.0, theme::ELEVATED);
		icons::draw(&mut self.painter, center_x, y + 40.0, Icon::Queue, 34.0, theme::TEXT_MUTED);
		y += 102.0;
		self.painter.text_in(
			Rect::new(area.x + 30.0, y, area.w - 60.0, 30.0),
			"Nothing queued yet",
			style(20.0, w700(), theme::TEXT),
			Align::Center,
		);
		y += 38.0;
		let description = if self.layout.mobile {
			"Open a source, tap a track and choose Play now, Play next or Add to queue. Play now and Play next slot tracks right after what is playing."
		} else {
			"Open a folder in Local or Remote, hover a track and choose Play now, Play next or Add to queue. Play now and Play next slot tracks right after what is playing."
		};
		let description_width = 480.0_f32.min(area.w - 48.0).max(180.0);
		let height = self.draw_wrapped(
			center_x - description_width * 0.5,
			y,
			description_width,
			description,
			style(13.5, w400(), theme::TEXT_SECONDARY),
			Align::Center,
		);
		y += height + 22.0;
		if snapshot.settings.local_roots.is_empty() && snapshot.settings.remotes.is_empty() {
			let label = "Add a music folder";
			let width = self.painter.measure_text(label, 13.5, w600()) + 54.0;
			self.draw_primary_button(
				Rect::new(center_x - width * 0.5, y, width, 42.0),
				label,
				Some(Icon::Plus),
				Action::WelcomeAddFolder,
			);
		} else {
			self.painter.text_in(
				Rect::new(area.x + 30.0, y, area.w - 60.0, 22.0),
				"Pick a folder in the sidebar to start browsing.",
				style(12.5, w400(), theme::TEXT_MUTED),
				Align::Center,
			);
		}
	}

	pub(super) fn draw_clear_queue_dialog(
		&mut self,
		layout: &Layout,
		snapshot: &Arc<AppSnapshot>,
	) {
		let Some(message) = clear_queue_prompt(snapshot) else {
			return;
		};
		self.add_hotspot(
			Rect::new(0.0, 0.0, layout.width, layout.height),
			Action::DismissClearQueue,
			CursorKind::Default,
		);
		let padding = 26.0;
		let width = 420.0_f32.min(layout.width - 48.0).max(260.0);
		let content_width = width - padding * 2.0;
		let title_height = 28.0;
		let message_style = style(13.5, w400(), theme::TEXT_SECONDARY);
		let message_lines = self.wrap_lines(&message, message_style, content_width);
		let line_height = message_style.size * 1.5;
		let message_height = message_lines.len() as f32 * line_height;
		let gap_title = 10.0;
		let gap_buttons = 24.0;
		let button_height = 38.0;
		let height = (
			padding + title_height + gap_title + message_height + gap_buttons
			+ button_height + padding
		);
		let card = Rect::new(
			(layout.width - width) * 0.5,
			(layout.height - height) * 0.5,
			width,
			height,
		);
		let progress = (
			self
			. back_progress_matching(|target| matches!(target, BackTarget::ClearQueueConfirm))
			. unwrap_or(0.0)
		);
		self.painter.rect(
			Rect::new(0.0, 0.0, layout.width, layout.height),
			Color::alpha(0x000000, 0.58 * (1.0 - progress)),
		);
		if progress > 0.0 {
			self.painter.push_layer(10.0 * progress, 0.0, 1.0, (0.0, 0.0), 1.0 - progress);
		}
		self.painter.shadow(card, 16.0);
		self.painter.rounded_rect(card, 16.0, theme::ELEVATED);
		self.draw_rounded_border(card, 16.0, theme::BORDER);
		self.painter.text_in(
			Rect::new(card.x + padding, card.y + padding, content_width, title_height),
			"Clear queue?",
			style(19.0, w700(), theme::TEXT),
			Align::Left,
		);
		let mut message_y = card.y + padding + title_height + gap_title;
		for line in &message_lines {
			self.painter.text_in(
				Rect::new(card.x + padding, message_y, content_width, line_height),
				line,
				message_style,
				Align::Left,
			);
			message_y += line_height;
		}
		let cancel_label = "Cancel";
		let confirm_label = "Clear queue";
		let cancel_width = self.painter.measure_text(cancel_label, 13.5, w500()) + 44.0;
		let confirm_width = self.painter.measure_text(confirm_label, 13.5, w600()) + 44.0;
		let button_gap = 10.0;
		let button_y = card.bottom() - padding - button_height;
		let confirm_x = card.right() - padding - confirm_width;
		let cancel_x = confirm_x - button_gap - cancel_width;
		let cancel_rect = Rect::new(cancel_x, button_y, cancel_width, button_height);
		let confirm_rect = Rect::new(confirm_x, button_y, confirm_width, button_height);
		self.draw_secondary_button(
			cancel_rect,
			cancel_label,
			None,
			Some(Action::DismissClearQueue),
		);
		self.draw_primary_button(
			confirm_rect,
			confirm_label,
			None,
			Action::ConfirmClearQueue,
		);
		let focused = if self.clear_queue_confirm_confirm {
			confirm_rect
		} else {
			cancel_rect
		};
		self.draw_rounded_border(
			Rect::new(focused.x - 2.0, focused.y - 2.0, focused.w + 4.0, focused.h + 4.0),
			12.0,
			theme::ACCENT_BRIGHT,
		);
		if progress > 0.0 {
			self.painter.pop_layer();
		}
	}
}

fn draw_playing_bars(painter: &mut Painter, cx: f32, center_y: f32, playing: bool) {
	let bar_color = if playing { theme::ACCENT_BRIGHT } else { theme::ACCENT };
	let heights = if playing { [8.0_f32, 15.0, 11.0] } else { [6.0, 10.0, 6.0] };
	for (bar, height) in heights.into_iter().enumerate() {
		let x = cx - 7.0 + bar as f32 * 6.0;
		painter.rounded_rect(
			Rect::new(x, center_y - height * 0.5, 3.0, height),
			1.5,
			bar_color,
		);
	}
}
