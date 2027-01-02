use std::sync::Arc;
use std::time::Instant;

use legato_engine::model::{AppSnapshot, ExplorerEntryKind};

use crate::icons::{self, Icon};
use crate::paint::{Align, Color, Rect};
use crate::theme::{self, style, w400, w500, w600, w700};
use crate::ui::{Action, CursorKind, FocusZone, Layout, ScrollTarget, TrackMenuAction, Ui};

use super::{EXPLORER_ROW_HEIGHT, KEEP_AWAKE_HEADER_RESERVE, row_highlight_style};

const EXPLORER_ROW_STRETCH: f32 = 5.0;

impl Ui {
	pub(super) fn draw_explorer_view(&mut self, layout: &Layout, snapshot: &Arc<AppSnapshot>) {
		let area = layout.main;
		if area.w <= 20.0 || area.h <= 20.0 {
			return;
		}
		// Top navigation row: back, forward, refresh, then breadcrumbs.
		let top_y = area.y + 22.0;
		let mut nav_x = area.x + 24.0;
		let can_back = snapshot.explorer.can_go_back;
		let can_forward = snapshot.explorer.can_go_forward;
		let nav_buttons = [
			(Icon::ArrowLeft, Some(Action::Back), can_back),
			(Icon::ArrowRight, Some(Action::Forward), can_forward),
			(Icon::Refresh, Some(Action::Refresh), true),
		];
		for (icon, action, enabled) in nav_buttons {
			let rect = Rect::new(nav_x, top_y, 32.0, 32.0);
			let id = self.reserve_id();
			let hovered = enabled && self.is_hovered(id);
			if hovered {
				self.painter.rounded_rect(rect, 9.0, theme::HOVER_STRONG);
			}
			let color = if !enabled {
				theme::TEXT_FAINT
			} else if hovered {
				theme::TEXT
			} else {
				theme::TEXT_SECONDARY
			};
			icons::draw(&mut self.painter, rect.x + 16.0, rect.y + 16.0, icon, 17.0, color);
			if enabled {
				if let Some(action) = action {
					self.push_hotspot(id, rect, action, CursorKind::PointingHand);
				}
			}
			nav_x += 36.0;
		}
		if can_back || can_forward {
			self.hint_geometry.history = Some(Rect::new(
				area.x + 20.0,
				top_y - 4.0,
				76.0,
				40.0,
			));
		}

		// Breadcrumbs fill the remaining space on the navigation row.
		let crumbs = snapshot.explorer.breadcrumbs.clone();
		let mut crumb_x = nav_x + 8.0;
		let header_reserve = if self.keep_awake_supported && layout.mobile {
			KEEP_AWAKE_HEADER_RESERVE
		} else {
			0.0
		};
		let crumbs_max_x = area.right() - 22.0 - header_reserve;
		for (index, crumb) in crumbs.iter().enumerate() {
			let is_last = index + 1 == crumbs.len();
			let text_style = style(
				13.5,
				if is_last { w600() } else { w500() },
				if is_last { theme::TEXT } else { theme::TEXT_SECONDARY },
			);
			let full_width = self.painter.measure_text(
				&crumb.name,
				text_style.size,
				text_style.weight,
			);
			let remaining = crumbs_max_x - crumb_x;
			let separator_space = if is_last { 0.0 } else { 20.0 };
			if remaining < 42.0 + separator_space {
				break;
			}
			let available = (remaining - separator_space).min(full_width + 16.0).max(28.0);
			let rect = Rect::new(crumb_x, top_y + 1.0, available, 30.0);
			let clickable = !is_last && crumb.location.is_some();
			let id = self.reserve_id();
			let hovered = clickable && self.is_hovered(id);
			if hovered {
				self.painter.rounded_rect(rect, 8.0, theme::HOVER);
			}
			self.painter.text_in(rect.inset_xy(8.0, 0.0), &crumb.name, text_style, Align::Left);
			if clickable {
				if let Some(location) = crumb.location.clone() {
					self.push_hotspot(
						id,
						rect,
						Action::OpenFolder(location),
						CursorKind::PointingHand,
					);
				}
			}
			crumbs_advance(&mut crumb_x, available);
			if !is_last {
				icons::draw(
					&mut self.painter,
					crumb_x + 8.0,
					top_y + 16.0,
					Icon::ChevronRight,
					11.0,
					theme::TEXT_FAINT,
				);
				crumb_x += 20.0;
			}
		}

		// Title and metadata line
		let title_rect = Rect::new(area.x + 26.0, area.y + 64.0, area.w - 52.0, 36.0);
		let title = if snapshot.explorer.title.is_empty() {
			"Explore".to_string()
		} else {
			snapshot.explorer.title.clone()
		};
		self.painter.text_in(title_rect, &title, style(25.0, w700(), theme::TEXT), Align::Left);
		let meta = if snapshot.explorer.loading {
			"Loading…".to_string()
		} else if snapshot.explorer.error.is_some() {
			String::new()
		} else {
			let folders = (
				snapshot
				. explorer
				. entries
				. iter()
				. filter(|entry| entry.kind == ExplorerEntryKind::Folder)
				. count()
			);
			let tracks = snapshot.explorer.entries.len().saturating_sub(folders);
			let folder_label = if folders == 1 { "folder" } else { "folders" };
			let track_label = if tracks == 1 { "track" } else { "tracks" };
			format!("{folders} {folder_label}  ·  {tracks} {track_label}")
		};
		if !meta.is_empty() {
			self.painter.text_in(
				Rect::new(area.x + 27.0, area.y + 100.0, area.w - 54.0, 20.0),
				&meta,
				style(12.5, w400(), theme::TEXT_MUTED),
				Align::Left,
			);
		}

		let list_rect = Rect::new(
			area.x + 16.0,
			area.y + 126.0,
			(area.w - 32.0).max(10.0),
			(area.bottom() - area.y - 126.0 - 8.0).max(10.0),
		);
		self.explorer_list_rect = list_rect;
		let pending_reveal_here = (
			self
			. pending_explorer_reveal
			. as_ref()
			. is_some_and(|pending| {
				snapshot.explorer.location.as_ref() == Some(&pending.location)
			})
		);

		if snapshot.explorer.loading {
			self.draw_explorer_loading(list_rect);
			return;
		}
		if let Some(error) = snapshot.explorer.error.clone() {
			if pending_reveal_here {
				self.pending_explorer_reveal = None;
			}
			self.draw_explorer_error(area, list_rect, &error);
			return;
		}
		if snapshot.explorer.entries.is_empty() {
			if pending_reveal_here {
				self.pending_explorer_reveal = None;
			}
			self.draw_explorer_empty(area, list_rect);
			return;
		}

		let count = snapshot.explorer.entries.len();
		let content_height = count as f32 * EXPLORER_ROW_HEIGHT;
		let max_scroll = (content_height - list_rect.h + 8.0).max(0.0);
		self.apply_pending_explorer_reveal(list_rect, max_scroll);
		self.explorer_scroll = self.explorer_scroll.clamp(0.0, max_scroll);
		self.remember_explorer_scroll();
		self.add_scroll_area(list_rect, ScrollTarget::Explorer, max_scroll);
		let overscroll_margin = (
			self.overscroll_margin(ScrollTarget::Explorer, EXPLORER_ROW_STRETCH)
		);

		let current_track_id = snapshot.queue.current().map(|entry| entry.track.id.clone());
		let now = Instant::now();
		self.painter.push_clip(list_rect);
		for (index, entry) in snapshot.explorer.entries.iter().enumerate() {
			let row_y = list_rect.y - self.explorer_scroll + index as f32 * EXPLORER_ROW_HEIGHT;
			if row_y + EXPLORER_ROW_HEIGHT + overscroll_margin < list_rect.y {
				continue;
			}
			if row_y - overscroll_margin > list_rect.bottom() {
				break;
			}
			let base_row = Rect::new(
				list_rect.x + 4.0,
				row_y + 1.0,
				list_rect.w - 12.0,
				EXPLORER_ROW_HEIGHT - 2.0,
			);
			let row = self.overscroll_deform_row(
				ScrollTarget::Explorer,
				list_rect,
				base_row,
				EXPLORER_ROW_STRETCH,
			);
			if row.bottom() < list_rect.y || row.y > list_rect.bottom() {
				continue;
			}
			let track_feedback = if entry.kind == ExplorerEntryKind::Track {
				entry
				. track
				. as_ref()
				. and_then(|track| self.queue_feedback.track_feedback(&track.id, now))
			} else {
				None
			};
			let selected = self.explorer_selected == Some(index);
			let row_id = self.reserve_id();
			let hovered = self.pointer_inside && self.active.is_none() && row.contains(
				self.pointer.0,
				self.pointer.1,
			);
			let keyboard_focused = (
				selected
				&& !self.layout.mobile
				&& self.focus_zone == FocusZone::Main
			);
			let highlight = row_highlight_style(
				hovered,
				selected,
				selected && self.layout.mobile,
				keyboard_focused,
				self.layout.mobile,
			);
			self.draw_row_highlight(row, 10.0, highlight);
			if let Some(feedback) = track_feedback {
				let glow = 0.14 * feedback.glow;
				if glow > 0.001 {
					self.painter.rounded_rect(row, 10.0, theme::SUCCESS.with_alpha(glow));
				}
			}
			match entry.kind {
				ExplorerEntryKind::Folder => {
					let icon_color = if selected || hovered {
						theme::ACCENT
					} else {
						theme::TEXT_MUTED
					};
					icons::draw(
						&mut self.painter,
						row.x + 24.0,
						row.y + row.h * 0.5,
						Icon::Folder,
						18.0,
						icon_color,
					);
					self.painter.text_in(
						Rect::new(row.x + 46.0, row.y, row.w - 86.0, row.h),
						&entry.name,
						style(
							14.5,
							if selected { w600() } else { w500() },
							if selected || hovered { theme::TEXT } else { Color::hex(0xe6e2da) },
						),
						Align::Left,
					);
					icons::draw(
						&mut self.painter,
						row.right() - 22.0,
						row.y + row.h * 0.5,
						Icon::ChevronRight,
						14.0,
						if selected || hovered { theme::TEXT_SECONDARY } else { theme::TEXT_FAINT },
					);
					self.push_hotspot(
						row_id,
						row,
						Action::SelectExplorer(index),
						CursorKind::PointingHand,
					);
				}
				ExplorerEntryKind::Track => {
					let is_current = entry.track.as_ref().is_some_and(
						|track| current_track_id.as_deref() == Some(track.id.as_str()),
					);
					let icon_color = if is_current || selected {
						theme::ACCENT
					} else if hovered {
						theme::TEXT_SECONDARY
					} else {
						theme::TEXT_MUTED
					};
					icons::draw(
						&mut self.painter,
						row.x + 24.0,
						row.y + row.h * 0.5,
						Icon::FileAudio,
						18.0,
						icon_color,
					);
					let show_actions = hovered || selected || track_feedback.is_some();
					let action_span = if show_actions {
						if self.layout.mobile { 166.0 } else { 142.0 }
					} else {
						14.0
					};
					self.painter.text_in(
						Rect::new(row.x + 46.0, row.y, row.w - 46.0 - action_span, row.h),
						&entry.name,
						style(
							14.5,
							if selected { w600() } else { w500() },
							if selected || hovered { theme::TEXT } else { Color::hex(0xe6e2da) },
						),
						Align::Left,
					);
					if is_current {
						self.painter.circle(row.x + 10.0, row.y + row.h * 0.5, 2.5, theme::ACCENT);
					}
					self.push_hotspot(
						row_id,
						row,
						Action::SelectExplorer(index),
						CursorKind::PointingHand,
					);
					if show_actions {
						let actions = [
							(
								Icon::Play,
								Action::TrackPlayNow(index),
								theme::ACCENT_BRIGHT,
								"Play now",
							),
							(
								Icon::PlayNext,
								Action::TrackPlayNext(index),
								theme::TEXT_SECONDARY,
								"Play next",
							),
							(
								Icon::ListPlus,
								Action::TrackAddToQueue(index),
								theme::TEXT_SECONDARY,
								"Add to queue",
							),
							(
								Icon::More,
								Action::TrackMenu(index),
								theme::TEXT_SECONDARY,
								"More actions",
							),
						];
						let button_size = if self.layout.mobile { 38.0 } else { 30.0 };
						let icon_size = if self.layout.mobile { 18.0 } else { 15.0 };
						let mut button_x = (
							row.right() - 6.0 - button_size * actions.len() as f32
						);
						for (icon, action, color, tooltip) in actions {
							let action_kind = match &action {
								Action::TrackPlayNow(_) => Some(TrackMenuAction::PlayNow),
								Action::TrackPlayNext(_) => Some(TrackMenuAction::PlayNext),
								Action::TrackAddToQueue(_) => Some(TrackMenuAction::AddToQueue),
								_ => None,
							};
							let confirmed = (
								track_feedback
								. filter(|feedback| Some(feedback.action) == action_kind)
								. map(|feedback| feedback.check_alpha)
							);
							let rect = Rect::new(
								button_x,
								row.y + (row.h - button_size) * 0.5,
								button_size,
								button_size,
							);
							self.quick_icon_button(
								rect,
								icon,
								icon_size,
								color,
								action,
								confirmed,
								tooltip,
								true,
							);
							button_x += button_size;
						}
					}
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
				ScrollTarget::Explorer,
				track,
				list_rect.h,
				self.explorer_scroll,
				max_scroll,
				Some(&snapshot.explorer.entries),
			);
		}
	}

	fn draw_explorer_loading(&mut self, list_rect: Rect) {
		self.painter.push_clip(list_rect);
		let widths = [0.44_f32, 0.30, 0.52, 0.36, 0.48];
		for (index, width_ratio) in widths.into_iter().enumerate() {
			let y = list_rect.y + 4.0 + index as f32 * EXPLORER_ROW_HEIGHT;
			if y + 38.0 > list_rect.bottom() {
				break;
			}
			let alpha = 0.055 - index as f32 * 0.007;
			self.painter.rounded_rect(
				Rect::new(list_rect.x + 16.0, y + 9.0, 26.0, 26.0),
				8.0,
				Color::alpha(0xffffff, alpha + 0.02),
			);
			self.painter.rounded_rect(
				Rect::new(list_rect.x + 54.0, y + 14.0, (list_rect.w - 120.0) * width_ratio, 15.0),
				7.0,
				Color::alpha(0xffffff, alpha),
			);
		}
		self.painter.pop_clip();
	}

	fn draw_explorer_empty(&mut self, area: Rect, list_rect: Rect) {
		let center_x = area.x + area.w * 0.5;
		let mut y = list_rect.y + list_rect.h * 0.5 - 104.0;
		let tile = Rect::new(center_x - 34.0, y, 68.0, 68.0);
		self.painter.rounded_rect(tile, 20.0, theme::ELEVATED);
		icons::draw(&mut self.painter, center_x, y + 34.0, Icon::Folder, 28.0, theme::TEXT_MUTED);
		y += 86.0;
		self.painter.text_in(
			Rect::new(area.x + 30.0, y, area.w - 60.0, 28.0),
			"This folder is empty",
			style(18.0, w600(), theme::TEXT),
			Align::Center,
		);
		y += 34.0;
		let description_width = 440.0_f32.min(area.w - 48.0).max(180.0);
		self.draw_wrapped(
			center_x - description_width * 0.5,
			y,
			description_width,
			"No supported audio files or subfolders here. Legato plays FLAC, MP3, OGG and WAV.",
			style(13.5, w400(), theme::TEXT_SECONDARY),
			Align::Center,
		);
		y += 62.0;
		let button_w = 116.0;
		self.draw_secondary_button(
			Rect::new(center_x - button_w * 0.5, y, button_w, 38.0),
			"Refresh",
			Some(Icon::Refresh),
			Some(Action::Refresh),
		);
	}

	fn draw_explorer_error(&mut self, area: Rect, list_rect: Rect, error: &str) {
		let center_x = area.x + area.w * 0.5;
		let mut y = list_rect.y + list_rect.h * 0.5 - 128.0;
		let tile = Rect::new(center_x - 34.0, y, 68.0, 68.0);
		self.painter.rounded_rect(tile, 20.0, theme::DANGER_SOFT);
		icons::draw(&mut self.painter, center_x, y + 34.0, Icon::Warning, 30.0, theme::DANGER);
		y += 86.0;
		self.painter.text_in(
			Rect::new(area.x + 30.0, y, area.w - 60.0, 28.0),
			"Couldn't open this folder",
			style(18.0, w600(), theme::TEXT),
			Align::Center,
		);
		y += 36.0;
		let message_width = 440.0_f32.min(area.w - 48.0).max(180.0);
		let message_height = (
			self
			. wrap_lines(error, style(13.5, w400(), theme::TEXT_SECONDARY), message_width)
			. len() as f32
			* 20.25
		);
		self.draw_wrapped(
			center_x - message_width * 0.5,
			y,
			message_width,
			error,
			style(13.5, w400(), theme::TEXT_SECONDARY),
			Align::Center,
		);
		y += message_height + 22.0;
		let first = "Try again";
		let second = "Open settings";
		let first_w = self.painter.measure_text(first, 13.5, w500()) + 54.0;
		let second_w = self.painter.measure_text(second, 13.5, w500()) + 54.0;
		let gap = 12.0;
		let start_x = center_x - (first_w + second_w + gap) * 0.5;
		self.draw_secondary_button(
			Rect::new(start_x, y, first_w, 40.0),
			first,
			Some(Icon::Refresh),
			Some(Action::Refresh),
		);
		self.draw_secondary_button(
			Rect::new(start_x + first_w + gap, y, second_w, 40.0),
			second,
			Some(Icon::Settings),
			Some(Action::ShowSettings { tab: crate::ui::SettingsTab::Connections }),
		);
	}
}

fn crumbs_advance(x: &mut f32, by: f32) {
	*x += by;
}
