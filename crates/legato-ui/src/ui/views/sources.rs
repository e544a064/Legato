use std::sync::Arc;

use legato_engine::model::AppSnapshot;

use crate::icons::{self, Icon};
use crate::paint::{Align, Rect};
use crate::theme::{self, style, w400, w600, w700};
use crate::ui::{
	Action,
	CursorKind,
	FocusZone,
	Layout,
	ScrollTarget,
	SettingsTab,
	SidebarItem,
	Ui,
};

use super::KEEP_AWAKE_HEADER_RESERVE;

const SOURCE_ROW_HEIGHT: f32 = 62.0;

enum SourceRow {
	Section(&'static str),
	Local {
		id: String,
		name: String,
		subtitle: String,
	},
	Saf {
		id: String,
		name: String,
	},
	Remote {
		id: String,
		name: String,
		subtitle: String,
	},
}

impl Ui {
	pub(super) fn draw_sources_view(
		&mut self,
		layout: &Layout,
		snapshot: &Arc<AppSnapshot>,
	) {
		let area = layout.main;
		if area.w <= 20.0 || area.h <= 20.0 {
			return;
		}
		self.sources_item_rects.clear();
		let header_reserve = if self.keep_awake_supported && layout.mobile {
			KEEP_AWAKE_HEADER_RESERVE
		} else {
			0.0
		};
		self.painter.text_in(
			Rect::new(area.x + 22.0, area.y + 18.0, area.w - 44.0 - header_reserve, 34.0),
			"Sources",
			style(24.0, w700(), theme::TEXT),
			Align::Left,
		);
		self.painter.text_in(
			Rect::new(area.x + 23.0, area.y + 52.0, area.w - 46.0 - header_reserve, 18.0),
			"Local folders and WebDAV connections",
			style(12.0, w400(), theme::TEXT_MUTED),
			Align::Left,
		);

		let list_rect = Rect::new(
			area.x + 12.0,
			area.y + 82.0,
			(area.w - 24.0).max(20.0),
			(area.bottom() - area.y - 82.0 - 8.0).max(20.0),
		);
		let mut rows = Vec::new();
		rows.push(SourceRow::Section("LOCAL"));
		for root in &snapshot.settings.local_roots {
			rows.push(SourceRow::Local {
				id: root.id.clone(),
				name: root.name.clone(),
				subtitle: root.path.to_string_lossy().into_owned(),
			});
		}
		for root in &snapshot.settings.saf_roots {
			rows.push(SourceRow::Saf {
				id: root.id.clone(),
				name: root.name.clone(),
			});
		}
		if snapshot.settings.local_roots.is_empty() && snapshot.settings.saf_roots.is_empty() {
			rows.push(SourceRow::Section("No local folders yet"));
		}
		rows.push(SourceRow::Section("REMOTE"));
		for remote in &snapshot.settings.remotes {
			let subtitle = if remote.folder.is_empty() {
				remote.url.clone()
			} else {
				format!("{} / {}", remote.url.trim_end_matches('/'), remote.folder)
			};
			rows.push(SourceRow::Remote {
				id: remote.id.clone(),
				name: remote.name.clone(),
				subtitle,
			});
		}
		if snapshot.settings.remotes.is_empty() {
			rows.push(SourceRow::Section("No WebDAV connections yet"));
		}

		let has_sources = (
			!snapshot.settings.local_roots.is_empty()
			|| !snapshot.settings.saf_roots.is_empty()
			|| !snapshot.settings.remotes.is_empty()
		);
		let content_height = (
			rows.len() as f32 * SOURCE_ROW_HEIGHT
			+ if has_sources { 0.0 } else { 70.0 }
		);
		let max_scroll = (content_height - list_rect.h).max(0.0);
		self.sources_scroll = self.sources_scroll.clamp(0.0, max_scroll);
		self.sources_viewport = list_rect;
		self.sources_max_scroll = max_scroll;
		self.add_scroll_area(list_rect, ScrollTarget::Sources, max_scroll);
		self.painter.push_clip(list_rect);
		for (index, row) in rows.iter().enumerate() {
			let row_y = list_rect.y - self.sources_scroll + index as f32 * SOURCE_ROW_HEIGHT;
			if row_y + SOURCE_ROW_HEIGHT < list_rect.y {
				continue;
			}
			if row_y > list_rect.bottom() {
				break;
			}
			match row {
				SourceRow::Section(label) => {
					let section_y = if label.starts_with("No ") {
						row_y + 18.0
					} else {
						row_y + 18.0
					};
					self.painter.text_in(
						Rect::new(list_rect.x + 12.0, section_y, list_rect.w - 24.0, 22.0),
						label,
						style(
							if label.starts_with("No ") { 12.5 } else { 10.5 },
							if label.starts_with("No ") { w400() } else { w600() },
							theme::TEXT_MUTED,
						),
						Align::Left,
					);
				}
				SourceRow::Local { id, name, subtitle } => {
					self.draw_source_row(
						list_rect,
						row_y,
						Icon::Folder,
						name,
						subtitle,
						Action::OpenLocalRoot { root_id: id.clone() },
						SidebarItem::Local(id.clone()),
					);
				}
				SourceRow::Saf { id, name } => {
					self.draw_source_row(
						list_rect,
						row_y,
						Icon::Folder,
						name,
						"On-device folder",
						Action::OpenSafRoot { root_id: id.clone() },
						SidebarItem::Saf(id.clone()),
					);
				}
				SourceRow::Remote { id, name, subtitle } => {
					self.draw_source_row(
						list_rect,
						row_y,
						Icon::Cloud,
						name,
						subtitle,
						Action::OpenRemote { server_id: id.clone() },
						SidebarItem::Remote(id.clone()),
					);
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
				ScrollTarget::Sources,
				track,
				list_rect.h,
				self.sources_scroll,
				max_scroll,
				None,
			);
		}
		if !has_sources {
			let y = list_rect.y + 150.0;
			let button_width = 190.0_f32.min(list_rect.w - 40.0);
			self.draw_secondary_button(
				Rect::new(
					list_rect.x + (list_rect.w - button_width) * 0.5,
					y,
					button_width,
					42.0,
				),
				"Manage in Settings",
				Some(Icon::Settings),
				Some(Action::ShowSettings { tab: SettingsTab::Folders }),
			);
		}
	}

	fn draw_source_row(
		&mut self,
		list_rect: Rect,
		row_y: f32,
		icon: Icon,
		name: &str,
		subtitle: &str,
		action: Action,
		item: SidebarItem,
	) {
		let rect = Rect::new(
			list_rect.x + 2.0,
			row_y + 3.0,
			list_rect.w - 10.0,
			SOURCE_ROW_HEIGHT - 6.0,
		);
		let focused = (
			self.focus_zone == FocusZone::Main
			&& self.sources_selected.as_ref() == Some(&item)
		);
		let id = self.reserve_id();
		let hovered = self.is_hovered(id);
		if focused {
			self.painter.rounded_rect(rect, 11.0, theme::HOVER_STRONG);
			self.draw_rounded_border(rect, 11.0, theme::ACCENT);
		} else if hovered {
			self.painter.rounded_rect(rect, 11.0, theme::HOVER);
		}
		self.sources_item_rects.push((item, rect));
		self.painter.rounded_rect(
			Rect::new(rect.x + 8.0, rect.y + 10.0, 36.0, 36.0),
			10.0,
			theme::ELEVATED,
		);
		icons::draw(
			&mut self.painter,
			rect.x + 26.0,
			rect.y + 28.0,
			icon,
			18.0,
			if hovered { theme::ACCENT_BRIGHT } else { theme::ACCENT },
		);
		self.painter.text_in(
			Rect::new(rect.x + 54.0, rect.y + 8.0, rect.w - 90.0, 22.0),
			name,
			style(14.0, w600(), theme::TEXT),
			Align::Left,
		);
		self.painter.text_in(
			Rect::new(rect.x + 54.0, rect.y + 29.0, rect.w - 90.0, 18.0),
			subtitle,
			style(11.5, w400(), theme::TEXT_SECONDARY),
			Align::Left,
		);
		icons::draw(
			&mut self.painter,
			rect.right() - 20.0,
			rect.y + rect.h * 0.5,
			Icon::ChevronRight,
			14.0,
			theme::TEXT_FAINT,
		);
		self.push_hotspot(id, rect, action, CursorKind::PointingHand);
	}
}
