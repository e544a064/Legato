use std::sync::Arc;

use legato_engine::model::{AppSnapshot, CACHE_LIMIT_CHOICES_MB};

use crate::icons::{self, Icon};
use crate::paint::{Align, Color, Rect, TextStyle};
use crate::theme::{self, style, w400, w500, w600, w700};
use crate::ui::{
	Action,
	BackTarget,
	CursorKind,
	Field,
	Layout,
	ScrollTarget,
	SettingsTab,
	TextFieldInfo,
	Ui,
};
use super::super::{
	byte_to_utf16,
	settings_tabs_max_scroll,
	settings_tabs_reveal_scroll,
	settings_tabs_start_x,
};

use super::fresh_caret;

const SETTINGS_TAB_GAP: f32 = 6.0;
const SETTINGS_TAB_SIDE_MARGIN: f32 = 16.0;
const SETTINGS_TAB_HEIGHT: f32 = 34.0;
const SETTINGS_TAB_VIEWPORT_PADDING: f32 = 4.0;

impl Ui {
	pub(super) fn draw_settings_view(&mut self, layout: &Layout, snapshot: &Arc<AppSnapshot>) {
		let area = layout.main;
		if area.w <= 20.0 || area.h <= 20.0 {
			return;
		}
		self.painter.text_in(
			Rect::new(area.x + 26.0, area.y + 22.0, 260.0, 36.0),
			"Settings",
			style(25.0, w700(), theme::TEXT),
			Align::Left,
		);

		// Tabs
		let tab_y = area.y + 68.0;
		let mut tab_widths = [0.0_f32; SettingsTab::ALL.len()];
		let mut tabs_width = 0.0;
		for (index, tab) in SettingsTab::ALL.into_iter().enumerate() {
			let width = self.painter.measure_text(tab.label(), 13.5, w500()) + 30.0;
			tab_widths[index] = width;
			tabs_width += width;
		}
		tabs_width += SETTINGS_TAB_GAP * (SettingsTab::ALL.len() - 1) as f32;
		let available_width = (area.w - SETTINGS_TAB_SIDE_MARGIN * 2.0).max(0.0);
		let tab_viewport = Rect::new(
			area.x + SETTINGS_TAB_SIDE_MARGIN,
			tab_y - SETTINGS_TAB_VIEWPORT_PADDING,
			available_width,
			SETTINGS_TAB_HEIGHT + SETTINGS_TAB_VIEWPORT_PADDING * 2.0,
		);
		let tabs_scrollable = layout.mobile && tabs_width > available_width + 0.5;
		let max_scroll = if tabs_scrollable {
			settings_tabs_max_scroll(tabs_width, available_width)
		} else {
			0.0
		};
		if self.settings_tabs_viewport != tab_viewport {
			self.settings_tabs_revealed = None;
			self.settings_tabs_animation = None;
		}
		self.settings_tabs_viewport = tab_viewport;
		self.settings_tabs_max_scroll = max_scroll;
		self.settings_tabs_scroll = self.settings_tabs_scroll.clamp(0.0, max_scroll);
		if tabs_scrollable {
			if self.settings_tabs_revealed != Some(self.settings_tab) {
				let mut target = self.settings_tabs_scroll;
				let mut tab_offset = 0.0;
				for (index, tab) in SettingsTab::ALL.into_iter().enumerate() {
					if tab == self.settings_tab {
						target = settings_tabs_reveal_scroll(
							self.settings_tabs_scroll,
							max_scroll,
							available_width,
							tab_offset,
							tab_offset + tab_widths[index],
						);
						break;
					}
					tab_offset += tab_widths[index] + SETTINGS_TAB_GAP;
				}
				self.animate_settings_tabs_scroll_to(target);
				self.settings_tabs_revealed = Some(self.settings_tab);
			}
		} else {
			self.settings_tabs_scroll = 0.0;
			self.settings_tabs_animation = None;
			self.settings_tabs_revealed = Some(self.settings_tab);
		}
		let mut tab_x = settings_tabs_start_x(
			area,
			tabs_width,
			self.settings_tabs_scroll,
			tabs_scrollable,
			layout.mobile,
			SETTINGS_TAB_SIDE_MARGIN,
		);
		if tabs_scrollable {
			self.painter.push_clip(tab_viewport);
		}
		for (index, tab) in SettingsTab::ALL.into_iter().enumerate() {
			let width = tab_widths[index];
			let rect = Rect::new(tab_x, tab_y, width, SETTINGS_TAB_HEIGHT);
			let id = self.reserve_id();
			let visible = !tabs_scrollable || (
				rect.right() > tab_viewport.x + 0.5
				&& rect.x < tab_viewport.right() - 0.5
			);
			if !visible {
				tab_x += width + SETTINGS_TAB_GAP;
				continue;
			}
			let selected = self.settings_tab == tab;
			let hovered = self.is_hovered(id);
			if selected {
				self.painter.rounded_rect(rect, 10.0, theme::ACCENT_SOFT);
				self.painter.rounded_rect(
					Rect::new(rect.x + 14.0, rect.bottom() - 3.0, rect.w - 28.0, 2.0),
					1.0,
					theme::ACCENT,
				);
			} else if hovered {
				self.painter.rounded_rect(rect, 10.0, theme::HOVER);
			}
			let color = if selected {
				theme::ACCENT_BRIGHT
			} else if hovered {
				theme::TEXT
			} else {
				theme::TEXT_SECONDARY
			};
			self.painter.text_in(
				rect,
				tab.label(),
				style(13.5, if selected { w600() } else { w500() }, color),
				Align::Center,
			);
			self.push_hotspot(id, rect, Action::SettingsTab(tab), CursorKind::PointingHand);
			tab_x += width + SETTINGS_TAB_GAP;
		}
		if tabs_scrollable {
			self.painter.pop_clip();
		}

		let content_area = Rect::new(
			area.x + 24.0,
			tab_y + 48.0,
			(area.w - 48.0).max(100.0),
			(area.bottom() - tab_y - 48.0 - 8.0).max(40.0),
		);
		let content_width = (content_area.w - 16.0).min(700.0).max(200.0);
		let content_height = self.settings_content_height(snapshot, content_width);
		let max_scroll = (content_height - content_area.h).max(0.0);
		self.settings_scroll = self.settings_scroll.clamp(0.0, max_scroll);
		self.add_scroll_area(content_area, ScrollTarget::Settings, max_scroll);
		self.painter.push_clip(content_area);
		let origin = (content_area.x, content_area.y - self.settings_scroll, content_width);
		match self.settings_tab {
			SettingsTab::Folders => self.draw_folders_tab(snapshot, origin),
			SettingsTab::Connections => self.draw_connections_tab(snapshot, origin),
			SettingsTab::Audio => self.draw_audio_tab(snapshot, origin),
			SettingsTab::Storage => self.draw_storage_tab(snapshot, origin),
		}
		self.painter.pop_clip();
		if max_scroll > 0.5 {
			let track = Rect::new(
				content_area.right() - 7.0,
				content_area.y + 4.0,
				4.0,
				content_area.h - 8.0,
			);
			self.draw_scrollbar(
				ScrollTarget::Settings,
				track,
				content_area.h,
				self.settings_scroll,
				max_scroll,
				None,
			);
		}
	}

	fn wrapped_height(&mut self, text: &str, text_style: TextStyle, width: f32) -> f32 {
		self.wrap_lines(text, text_style, width).len() as f32 * text_style.size * 1.5
	}

	fn remote_form_buttons_wrapped(&mut self, width: f32) -> bool {
		let inner_w = width - 36.0;
		let test_w = self.painter.measure_text("Test connection", 13.5, w500()) + 54.0;
		let cancel_w = self.painter.measure_text("Cancel", 13.5, w500()) + 44.0;
		let save_w = 88.0;
		test_w + 10.0 + cancel_w + 8.0 + save_w > inner_w
	}

	fn remote_form_height(&mut self, width: f32) -> f32 {
		let buttons = if self.remote_form_buttons_wrapped(width) {
			86.0
		} else {
			38.0
		};
		430.0 + buttons + if self.remote_form_error.is_some() { 22.0 } else { 0.0 }
	}

	fn settings_content_height(&mut self, snapshot: &Arc<AppSnapshot>, width: f32) -> f32 {
		let description_style = style(13.5, w400(), theme::TEXT_SECONDARY);
		let note_style = style(12.0, w400(), theme::TEXT_MUTED);
		match self.settings_tab {
			SettingsTab::Folders => {
				let desc = "Music folders appear under Local in Sources. Only files in the folders you add here are shown.";
				let desc_h = self.wrapped_height(desc, description_style, width);
				let root_count = (
					snapshot.settings.local_roots.len()
					+ snapshot.settings.saf_roots.len()
				);
				let rows = if root_count == 0 {
					66.0
				} else {
					root_count as f32 * 72.0
				};
				desc_h + 16.0 + 112.0 + 18.0 + 26.0 + rows + 12.0
			}
			SettingsTab::Connections => {
				let desc = "Connect a WebDAV server to stream music without downloading it first. Played tracks are cached locally for faster replay. Add a folder to expose only that part of the server. Koofr works with the preset below and an app password.";
				let desc_h = self.wrapped_height(desc, description_style, width);
				let form_h = if self.remote_form.is_some() {
					self.remote_form_height(width) + 16.0
				} else {
					0.0
				};
				let rows = if snapshot.settings.remotes.is_empty() {
					70.0
				} else {
					snapshot.settings.remotes.len() as f32 * 88.0
				};
				desc_h + 14.0 + 42.0 + 16.0 + form_h + 26.0 + rows + 12.0
			}
			SettingsTab::Audio => {
				let desc = "Choose where Legato sends audio. Changes apply immediately.";
				let desc_h = self.wrapped_height(desc, description_style, width);
				let note = "Legato plays through the system's shared output. Exclusive, bit-perfect playback is on the roadmap.";
				let note_h = self.wrapped_height(note, note_style, width);
				let rows = if snapshot.audio_devices.is_empty() {
					66.0
				} else {
					snapshot.audio_devices.len() as f32 * 60.0
				};
				desc_h + 10.0 + rows + 18.0 + 88.0 + note_h + 12.0
			}
			SettingsTab::Storage => {
				let desc = "Played WebDAV tracks are copied into a local cache so they can be replayed quickly, even if the connection is slow.";
				let desc_h = self.wrapped_height(desc, description_style, width);
				let note = "Leave the field blank and choose Apply to return to the default folder. Changing the folder does not move files that are already cached.";
				let note_h = self.wrapped_height(note, note_style, width);
				desc_h
				+ 16.0
				+ 92.0
				+ 18.0
				+ 26.0
				+ 34.0
				+ 18.0
				+ 26.0
				+ 42.0
				+ 8.0
				+ note_h
				+ 18.0
				+ 82.0
				+ 12.0
			}
		}
	}

	// ------------------------------------------------------------------
	// Music folders
	// ------------------------------------------------------------------

	fn draw_folders_tab(&mut self, snapshot: &Arc<AppSnapshot>, origin: (f32, f32, f32)) {
		let (x, mut y, width) = origin;
		let description = "Music folders appear under Local in Sources. Only files in the folders you add here are shown.";
		let description_h = self.draw_wrapped(
			x,
			y,
			width,
			description,
			style(13.5, w400(), theme::TEXT_SECONDARY),
			Align::Left,
		);
		y += description_h + 16.0;

		let card = Rect::new(x, y, width, 112.0);
		self.painter.rounded_rect(card, 14.0, theme::ELEVATED);
		if self.layout.mobile {
			self.painter.text_in(
				Rect::new(card.x + 18.0, card.y + 12.0, card.w - 36.0, 20.0),
				"Android folder access",
				style(12.5, w600(), theme::TEXT_SECONDARY),
				Align::Left,
			);
			let label = "Choose folder";
			let button_w = (self.painter.measure_text(label, 13.5, w600()) + 56.0)
			. min(card.w - 36.0);
			self.draw_primary_button(
				Rect::new(card.x + 18.0, card.y + 36.0, button_w, 42.0),
				label,
				Some(Icon::Folder),
				Action::PickSafFolder,
			);
			self.painter.text_in(
				Rect::new(card.x + 18.0, card.y + 84.0, card.w - 36.0, 18.0),
				"Pick a folder using Android's document picker.",
				style(11.5, w400(), theme::TEXT_MUTED),
				Align::Left,
			);
		} else {
			self.painter.text_in(
				Rect::new(card.x + 18.0, card.y + 12.0, 200.0, 20.0),
				"Folder path",
				style(12.5, w600(), theme::TEXT_SECONDARY),
				Align::Left,
			);
			let add_w = 112.0;
			let browse_w = 104.0;
			let gap = 10.0;
			let input_rect = Rect::new(
				card.x + 18.0,
				card.y + 36.0,
				card.w - 36.0 - add_w - browse_w - gap * 2.0,
				40.0,
			);
			let folder_value = self.folder_input.clone();
			self.draw_text_field(
				input_rect,
				Field::AddFolder,
				&folder_value,
				"C:\\Music or /home/you/Music",
				false,
			);
			self.draw_secondary_button(
				Rect::new(input_rect.right() + gap, card.y + 36.0, browse_w, 40.0),
				"Browse…",
				Some(Icon::Folder),
				Some(Action::BrowseLocalFolder),
			);
			self.draw_primary_button(
				Rect::new(card.right() - 18.0 - add_w, card.y + 36.0, add_w, 40.0),
				"Add folder",
				Some(Icon::Plus),
				Action::AddFolderSubmit,
			);
			self.painter.text_in(
				Rect::new(card.x + 18.0, card.y + 84.0, card.w - 36.0, 18.0),
				"Type or paste a path, or browse for a folder, then click Add folder.",
				style(11.5, w400(), theme::TEXT_MUTED),
				Align::Left,
			);
		}
		y += 112.0 + 18.0;

		self.painter.text_in(
			Rect::new(x, y, width, 24.0),
			"Configured folders",
			style(15.0, w600(), theme::TEXT),
			Align::Left,
		);
		y += 26.0;
		if (
			snapshot.settings.local_roots.is_empty()
			&& snapshot.settings.saf_roots.is_empty()
		) {
			let empty = Rect::new(x, y, width, 58.0);
			self.painter.rounded_rect(empty, 12.0, Color::alpha(0xffffff, 0.025));
			self.painter.text_in(
				Rect::new(empty.x + 18.0, empty.y, empty.w - 36.0, empty.h),
				"No folders yet. Add one above and it will appear under Local in Sources.",
				style(13.0, w400(), theme::TEXT_MUTED),
				Align::Left,
			);
			return;
		}
		for root in &snapshot.settings.local_roots {
			let row = Rect::new(x, y, width, 64.0);
			self.painter.rounded_rect(row, 12.0, theme::ELEVATED);
			let tile = Rect::new(row.x + 14.0, row.y + 14.0, 36.0, 36.0);
			self.painter.rounded_rect(tile, 10.0, theme::ACCENT_SOFT);
			icons::draw(
				&mut self.painter,
				tile.x + 18.0,
				tile.y + 18.0,
				Icon::Folder,
				19.0,
				theme::ACCENT,
			);
			self.painter.text_in(
				Rect::new(row.x + 62.0, row.y + 10.0, row.w - 62.0 - 58.0, 22.0),
				&root.name,
				style(14.5, w600(), theme::TEXT),
				Align::Left,
			);
			self.painter.text_in(
				Rect::new(row.x + 62.0, row.y + 33.0, row.w - 62.0 - 58.0, 20.0),
				&root.path.to_string_lossy(),
				style(12.5, w400(), theme::TEXT_SECONDARY),
				Align::Left,
			);
			self.row_icon_button(
				Rect::new(row.right() - 46.0, row.y + 16.0, 32.0, 32.0),
				Icon::Trash,
				15.0,
				Action::RemoveLocalRoot(root.id.clone()),
				true,
			);
			y += 72.0;
		}
		for root in &snapshot.settings.saf_roots {
			let row = Rect::new(x, y, width, 64.0);
			self.painter.rounded_rect(row, 12.0, theme::ELEVATED);
			let tile = Rect::new(row.x + 14.0, row.y + 14.0, 36.0, 36.0);
			self.painter.rounded_rect(tile, 10.0, theme::ACCENT_SOFT);
			icons::draw(
				&mut self.painter,
				tile.x + 18.0,
				tile.y + 18.0,
				Icon::Folder,
				19.0,
				theme::ACCENT,
			);
			self.painter.text_in(
				Rect::new(row.x + 62.0, row.y + 10.0, row.w - 62.0 - 58.0, 22.0),
				&root.name,
				style(14.5, w600(), theme::TEXT),
				Align::Left,
			);
			self.painter.text_in(
				Rect::new(row.x + 62.0, row.y + 33.0, row.w - 62.0 - 58.0, 20.0),
				"On-device folder",
				style(12.5, w400(), theme::TEXT_SECONDARY),
				Align::Left,
			);
			self.row_icon_button(
				Rect::new(row.right() - 46.0, row.y + 16.0, 32.0, 32.0),
				Icon::Trash,
				15.0,
				Action::RemoveSafRoot(root.id.clone()),
				true,
			);
			y += 72.0;
		}
	}

	// ------------------------------------------------------------------
	// WebDAV connections
	// ------------------------------------------------------------------

	fn draw_remote_form_card(&mut self, x: f32, y: f32, width: f32) -> f32 {
		let mut y = y;
		let form_progress = (
			self
			. back_progress_matching(|target| matches!(target, BackTarget::RemoteForm))
		);
		if let Some(progress) = form_progress {
			self.painter.push_layer(
				14.0 * progress,
				0.0,
				1.0,
				(x + width * 0.5, y),
				1.0 - progress,
			);
		}
		if self.remote_form.is_some() {
			let form_height = self.remote_form_height(width);
			let card = Rect::new(x, y, width, form_height);
			self.painter.rounded_rect(card, 14.0, theme::ELEVATED);
			self.draw_rounded_border(card, 14.0, theme::BORDER);
			self.painter.text_in(
				Rect::new(card.x + 18.0, card.y + 18.0, 300.0, 22.0),
				"Connection details",
				style(15.0, w600(), theme::TEXT),
				Align::Left,
			);
			let inner_x = card.x + 18.0;
			let inner_w = card.w - 36.0;

			let form = self.remote_form.clone().unwrap_or_else(crate::ui::RemoteForm::new);
			// Name
			self.painter.text_in(
				Rect::new(inner_x, card.y + 54.0, 200.0, 18.0),
				"Display name",
				style(12.5, w500(), theme::TEXT_SECONDARY),
				Align::Left,
			);
			self.draw_text_field(
				Rect::new(inner_x, card.y + 78.0, inner_w, 40.0),
				Field::RemoteName,
				&form.name,
				"Koofr",
				false,
			);
			// URL
			self.painter.text_in(
				Rect::new(inner_x, card.y + 142.0, 200.0, 18.0),
				"WebDAV URL",
				style(12.5, w500(), theme::TEXT_SECONDARY),
				Align::Left,
			);
			let preset_label = "Use Koofr preset";
			let preset_w = self.painter.measure_text(preset_label, 12.0, w500()) + 42.0;
			self.draw_secondary_button(
				Rect::new(card.right() - 18.0 - preset_w, card.y + 137.0, preset_w, 26.0),
				preset_label,
				Some(Icon::Cloud),
				Some(Action::KoofrPreset),
			);
			self.draw_text_field(
				Rect::new(inner_x, card.y + 166.0, inner_w, 40.0),
				Field::RemoteUrl,
				&form.url,
				"https://app.koofr.net/dav/Koofr/",
				false,
			);
			// Optional folder inside the server
			self.painter.text_in(
				Rect::new(inner_x, card.y + 230.0, 200.0, 18.0),
				"Folder (optional)",
				style(12.5, w500(), theme::TEXT_SECONDARY),
				Align::Left,
			);
			self.painter.text_in(
				Rect::new(inner_x + 132.0, card.y + 230.0, inner_w - 132.0, 18.0),
				"Relative to the URL above, e.g. Music/Legato",
				style(11.5, w400(), theme::TEXT_MUTED),
				Align::Left,
			);
			self.draw_text_field(
				Rect::new(inner_x, card.y + 254.0, inner_w, 40.0),
				Field::RemoteFolder,
				&form.folder,
				"Leave blank for the whole server",
				false,
			);
			// Username / password
			let gap = 12.0;
			let half = (inner_w - gap) * 0.5;
			self.painter.text_in(
				Rect::new(inner_x, card.y + 320.0, half, 18.0),
				"Username",
				style(12.5, w500(), theme::TEXT_SECONDARY),
				Align::Left,
			);
			self.painter.text_in(
				Rect::new(inner_x + half + gap, card.y + 320.0, half, 18.0),
				"Password / app password",
				style(12.5, w500(), theme::TEXT_SECONDARY),
				Align::Left,
			);
			self.draw_text_field(
				Rect::new(inner_x, card.y + 344.0, half, 40.0),
				Field::RemoteUsername,
				&form.username,
				"Usually your email",
				false,
			);
			let password_placeholder = if form.id.is_some() { "Leave blank to keep saved" } else { "App password for Koofr" };
			self.draw_text_field(
				Rect::new(inner_x + half + gap, card.y + 344.0, half, 40.0),
				Field::RemotePassword,
				&form.password,
				password_placeholder,
				true,
			);
			// Error and buttons
			let error_offset = if let Some(error) = self.remote_form_error.clone() {
				self.painter.text_in(
					Rect::new(inner_x, card.y + 412.0, inner_w, 20.0),
					&error,
					style(12.0, w500(), theme::DANGER),
					Align::Left,
				);
				22.0
			} else {
				0.0
			};
			let button_y = card.y + 412.0 + error_offset;
			let test_label = "Test connection";
			let test_w = self.painter.measure_text(test_label, 13.5, w500()) + 54.0;
			let save_label = "Save";
			let save_w = 88.0;
			let cancel_label = "Cancel";
			let cancel_w = self.painter.measure_text(cancel_label, 13.5, w500()) + 44.0;
			if self.remote_form_buttons_wrapped(width) {
				self.draw_secondary_button(
					Rect::new(inner_x, button_y, inner_w, 38.0),
					test_label,
					Some(Icon::Wifi),
					Some(Action::RemoteTestForm),
				);
				let gap = 10.0;
				let row_y = button_y + 48.0;
				let button_w = (inner_w - gap) * 0.5;
				self.draw_secondary_button(
					Rect::new(inner_x, row_y, button_w, 38.0),
					cancel_label,
					None,
					Some(Action::RemoteCancelForm),
				);
				self.draw_primary_button(
					Rect::new(inner_x + button_w + gap, row_y, button_w, 38.0),
					save_label,
					Some(Icon::Check),
					Action::RemoteSaveForm,
				);
			} else {
				self.draw_secondary_button(
					Rect::new(inner_x, button_y, test_w, 38.0),
					test_label,
					Some(Icon::Wifi),
					Some(Action::RemoteTestForm),
				);
				let save_x = card.right() - 18.0 - save_w;
				self.draw_secondary_button(
					Rect::new(save_x - 8.0 - cancel_w, button_y, cancel_w, 38.0),
					cancel_label,
					None,
					Some(Action::RemoteCancelForm),
				);
				self.draw_primary_button(
					Rect::new(save_x, button_y, save_w, 38.0),
					save_label,
					Some(Icon::Check),
					Action::RemoteSaveForm,
				);
			}
			y += form_height + 16.0;
		}
		if form_progress.is_some() {
			self.painter.pop_layer();
		}
		y
	}

	fn draw_connections_tab(&mut self, snapshot: &Arc<AppSnapshot>, origin: (f32, f32, f32)) {
		let (x, mut y, width) = origin;
		let description = "Connect a WebDAV server to stream music without downloading it first. Played tracks are cached locally for faster replay. Add a folder to expose only that part of the server. Koofr works with the preset below and an app password.";
		let description_h = self.draw_wrapped(
			x,
			y,
			width,
			description,
			style(13.5, w400(), theme::TEXT_SECONDARY),
			Align::Left,
		);
		y += description_h + 14.0;

		let new_label = "New connection";
		let koofr_label = "Set up Koofr";
		let new_w = self.painter.measure_text(new_label, 13.5, w600()) + 56.0;
		let koofr_w = self.painter.measure_text(koofr_label, 13.5, w500()) + 56.0;
		self.draw_primary_button(
			Rect::new(x, y, new_w, 42.0),
			new_label,
			Some(Icon::Plus),
			Action::NewRemote,
		);
		self.draw_secondary_button(
			Rect::new(x + new_w + 10.0, y, koofr_w, 42.0),
			koofr_label,
			Some(Icon::Cloud),
			Some(Action::KoofrPreset),
		);
		y += 42.0 + 16.0;

		y = self.draw_remote_form_card(x, y, width);

		self.painter.text_in(
			Rect::new(x, y, width, 24.0),
			"Saved connections",
			style(15.0, w600(), theme::TEXT),
			Align::Left,
		);
		y += 26.0;
		if snapshot.settings.remotes.is_empty() {
			let empty = Rect::new(x, y, width, 62.0);
			self.painter.rounded_rect(empty, 12.0, Color::alpha(0xffffff, 0.025));
			self.draw_wrapped(
				empty.x + 18.0,
				empty.y + 10.0,
				empty.w - 36.0,
				"No WebDAV connections yet. Add one above, or start with the Koofr preset. Passwords are kept in your system credential store.",
				style(13.0, w400(), theme::TEXT_MUTED),
				Align::Left,
			);
			return;
		}
		for remote in &snapshot.settings.remotes {
			let row = Rect::new(x, y, width, 80.0);
			self.painter.rounded_rect(row, 12.0, theme::ELEVATED);
			let tile = Rect::new(row.x + 14.0, row.y + 20.0, 40.0, 40.0);
			self.painter.rounded_rect(tile, 12.0, theme::ACCENT_SOFT);
			icons::draw(
				&mut self.painter,
				tile.x + 20.0,
				tile.y + 20.0,
				Icon::Cloud,
				21.0,
				theme::ACCENT,
			);
			let buttons_space = 118.0;
			let text_w = row.w - 68.0 - buttons_space;
			self.painter.text_in(
				Rect::new(row.x + 66.0, row.y + 14.0, text_w, 22.0),
				&remote.name,
				style(14.5, w600(), theme::TEXT),
				Align::Left,
			);
			let root_url = remote.root_url().unwrap_or_else(|_| remote.url.clone());
			let subtitle = if remote.username.is_empty() {
				root_url
			} else {
				format!("{}  ·  {}", root_url, remote.username)
			};
			self.painter.text_in(
				Rect::new(row.x + 66.0, row.y + 37.0, text_w, 20.0),
				&subtitle,
				style(12.5, w400(), theme::TEXT_SECONDARY),
				Align::Left,
			);
			self.row_icon_button(
				Rect::new(row.right() - 14.0 - 34.0, row.y + 23.0, 34.0, 34.0),
				Icon::Trash,
				15.0,
				Action::RemoveRemote(remote.id.clone()),
				true,
			);
			self.row_icon_button(
				Rect::new(row.right() - 14.0 - 34.0 * 2.0 - 2.0, row.y + 23.0, 34.0, 34.0),
				Icon::Edit,
				15.0,
				Action::EditRemote(remote.id.clone()),
				false,
			);
			self.row_icon_button(
				Rect::new(row.right() - 14.0 - 34.0 * 3.0 - 4.0, row.y + 23.0, 34.0, 34.0),
				Icon::Wifi,
				16.0,
				Action::TestSavedRemote(remote.id.clone()),
				false,
			);
			y += 88.0;
		}
	}

	// ------------------------------------------------------------------
	// Audio
	// ------------------------------------------------------------------

	fn draw_audio_tab(&mut self, snapshot: &Arc<AppSnapshot>, origin: (f32, f32, f32)) {
		let (x, mut y, width) = origin;
		let description = "Choose where Legato sends audio. Changes apply immediately.";
		let description_h = self.draw_wrapped(
			x,
			y,
			width,
			description,
			style(13.5, w400(), theme::TEXT_SECONDARY),
			Align::Left,
		);
		y += description_h + 10.0;
		if snapshot.audio_devices.is_empty() {
			let empty = Rect::new(x, y, width, 56.0);
			self.painter.rounded_rect(empty, 12.0, Color::alpha(0xffffff, 0.025));
			self.painter.text_in(
				Rect::new(empty.x + 18.0, empty.y, empty.w - 36.0, empty.h),
				"No audio output devices found. Connect one and restart Legato.",
				style(13.0, w400(), theme::TEXT_MUTED),
				Align::Left,
			);
			y += 66.0;
		} else {
			for (index, device) in snapshot.audio_devices.iter().enumerate() {
				let row = Rect::new(x, y, width, 52.0);
				let selected = snapshot.active_output_device.as_deref() == Some(device.as_str());
				let id = self.reserve_id();
				let hovered = self.is_hovered(id);
				self.painter.rounded_rect(
					row,
					12.0,
					if selected {
						theme::ACCENT_SOFT
					} else if hovered {
						theme::HOVER_STRONG
					} else {
						theme::ELEVATED
					},
				);
				if selected {
					self.draw_rounded_border(row, 12.0, theme::ACCENT.with_alpha(0.45));
				}
				let center_y = row.y + row.h * 0.5;
				let radio_x = row.x + 24.0;
				self.painter.circle(
					radio_x,
					center_y,
					8.0,
					if selected { theme::ACCENT } else { theme::TEXT_MUTED },
				);
				self.painter.circle(radio_x, center_y, 5.5, theme::ELEVATED);
				if selected {
					self.painter.circle(radio_x, center_y, 3.5, theme::ACCENT_BRIGHT);
				}
				icons::draw(
					&mut self.painter,
					row.x + 52.0,
					center_y,
					Icon::Speaker,
					18.0,
					if selected { theme::ACCENT } else { theme::TEXT_SECONDARY },
				);
				self.painter.text_in(
					Rect::new(row.x + 74.0, row.y, row.w - 74.0 - 46.0, row.h),
					device,
					style(
						14.5,
						if selected { w600() } else { w500() },
						if selected { theme::TEXT } else { Color::hex(0xe6e2da) },
					),
					Align::Left,
				);
				if selected {
					icons::draw(
						&mut self.painter,
						row.right() - 24.0,
						center_y,
						Icon::Check,
						15.0,
						theme::ACCENT,
					);
				}
				self.push_hotspot(id, row, Action::SelectDevice(index), CursorKind::PointingHand);
				y += 60.0;
			}
			y += 8.0;
		}
		y += 10.0;
		let normalization = snapshot.settings.loudness_normalization;
		let card = Rect::new(x, y, width, 72.0);
		let id = self.reserve_id();
		let hovered = self.is_hovered(id);
		self.painter.rounded_rect(
			card,
			12.0,
			if hovered { theme::HOVER_STRONG } else { theme::ELEVATED },
		);
		if !hovered {
			self.draw_rounded_border(card, 12.0, theme::BORDER_SOFT);
		}
		self.painter.text_in(
			Rect::new(card.x + 18.0, card.y + 10.0, card.w - 90.0, 22.0),
			"Normalize track loudness",
			style(14.5, w600(), theme::TEXT),
			Align::Left,
		);
		self.painter.text_in(
			Rect::new(card.x + 18.0, card.y + 33.0, card.w - 90.0, 18.0),
			"Match tracks to -14 LUFS with -1 dBTP peak protection.",
			style(12.0, w400(), theme::TEXT_SECONDARY),
			Align::Left,
		);
		self.painter.text_in(
			Rect::new(card.x + 18.0, card.y + 50.0, card.w - 90.0, 16.0),
			"Takes effect for upcoming tracks.",
			style(11.5, w400(), theme::TEXT_MUTED),
			Align::Left,
		);
		let switch = Rect::new(card.right() - 18.0 - 40.0, card.y + 25.0, 40.0, 22.0);
		self.painter.rounded_rect(
			switch,
			11.0,
			if normalization {
				theme::ACCENT
			} else {
				Color::alpha(0xffffff, 0.12)
			},
		);
		let knob_x = if normalization {
			switch.x + switch.w - 11.0
		} else {
			switch.x + 11.0
		};
		self.painter.circle(knob_x, switch.y + switch.h * 0.5, 8.0, theme::TEXT);
		self.push_hotspot(
			id,
			card,
			Action::ToggleLoudnessNormalization,
			CursorKind::PointingHand,
		);
		y += 72.0 + 16.0;
		let note = "Legato plays through the system's shared output. Exclusive, bit-perfect playback is on the roadmap.";
		self.draw_wrapped(x, y, width, note, style(12.0, w400(), theme::TEXT_MUTED), Align::Left);
	}

	// ------------------------------------------------------------------
	// Storage
	// ------------------------------------------------------------------

	fn draw_storage_tab(&mut self, snapshot: &Arc<AppSnapshot>, origin: (f32, f32, f32)) {
		let (x, mut y, width) = origin;
		let description = "Played WebDAV tracks are copied into a local cache so they can be replayed quickly, even if the connection is slow.";
		let description_h = self.draw_wrapped(
			x,
			y,
			width,
			description,
			style(13.5, w400(), theme::TEXT_SECONDARY),
			Align::Left,
		);
		y += description_h + 16.0;

		let card = Rect::new(x, y, width, 92.0);
		self.painter.rounded_rect(card, 14.0, theme::ELEVATED);
		let tile = Rect::new(card.x + 16.0, card.y + 24.0, 44.0, 44.0);
		self.painter.rounded_rect(tile, 12.0, theme::BG);
		icons::draw(
			&mut self.painter,
			tile.x + 22.0,
			tile.y + 22.0,
			Icon::Disk,
			22.0,
			theme::ACCENT,
		);
		let text_x = card.x + 74.0;
		let text_w = card.w - 74.0 - 22.0;
		self.painter.text_in(
			Rect::new(text_x, card.y + 12.0, text_w, 20.0),
			"WebDAV cache",
			style(14.5, w600(), theme::TEXT),
			Align::Left,
		);
		self.painter.text_in(
			Rect::new(text_x, card.y + 32.0, text_w, 18.0),
			&snapshot.cache.dir.to_string_lossy(),
			style(12.5, w400(), theme::TEXT_SECONDARY),
			Align::Left,
		);
		let limit_label = format_cache_size(snapshot.cache.limit_mb);
		let track_label = if snapshot.cache.entries == 1 { "track" } else { "tracks" };
		let stats = format!(
			"{} of {limit_label} used  ·  {} cached {track_label}",
			format_bytes(snapshot.cache.used_bytes),
			snapshot.cache.entries
		);
		self.painter.text_in(
			Rect::new(text_x, card.y + 51.0, text_w, 18.0),
			&stats,
			style(12.0, w400(), theme::TEXT_MUTED),
			Align::Left,
		);
		let bar = Rect::new(text_x, card.y + 76.0, text_w, 4.0);
		self.painter.rounded_rect(bar, 2.0, Color::alpha(0xffffff, 0.09));
		let limit_bytes = snapshot.cache.limit_mb.saturating_mul(1024 * 1024).max(1);
		let ratio = (snapshot.cache.used_bytes as f32 / limit_bytes as f32).clamp(0.0, 1.0);
		if ratio > 0.0 {
			self.painter.rounded_rect(
				Rect::new(bar.x, bar.y, (bar.w * ratio).max(4.0), bar.h),
				2.0,
				theme::ACCENT,
			);
		}
		y += 92.0 + 18.0;

		self.painter.text_in(
			Rect::new(x, y, width, 24.0),
			"Cache limit",
			style(15.0, w600(), theme::TEXT),
			Align::Left,
		);
		y += 26.0;
		let mut chip_x = x;
		for choice in CACHE_LIMIT_CHOICES_MB {
			let label = format_cache_size(choice);
			let chip_w = self.painter.measure_text(&label, 12.5, w600()) + 28.0;
			let rect = Rect::new(chip_x, y, chip_w, 34.0);
			let selected = snapshot.settings.cache_limit_mb == choice;
			let id = self.reserve_id();
			let hovered = self.is_hovered(id);
			if selected {
				self.painter.rounded_rect(rect, 9.0, theme::ACCENT);
			} else {
				self.painter.rounded_rect(
					rect,
					9.0,
					if hovered { theme::HOVER_STRONG } else { theme::ELEVATED },
				);
				if !hovered {
					self.draw_rounded_border(rect, 9.0, theme::BORDER_SOFT);
				}
			}
			self.painter.text_in(
				rect,
				&label,
				style(
					12.5,
					w600(),
					if selected {
						theme::ACCENT_DARK
					} else if hovered {
						theme::TEXT
					} else {
						theme::TEXT_SECONDARY
					},
				),
				Align::Center,
			);
			self.push_hotspot(id, rect, Action::CacheLimit(choice), CursorKind::PointingHand);
			chip_x += chip_w + 8.0;
		}
		y += 34.0 + 18.0;

		self.painter.text_in(
			Rect::new(x, y, width, 24.0),
			"Cache folder",
			style(15.0, w600(), theme::TEXT),
			Align::Left,
		);
		y += 26.0;
		let reset_w = 76.0;
		let apply_w = 86.0;
		let input_rect = Rect::new(x, y, width - apply_w - reset_w - 16.0, 42.0);
		let cache_value = self.cache_dir_input.clone();
		let placeholder = snapshot.cache.dir.to_string_lossy().into_owned();
		self.draw_text_field(input_rect, Field::CacheDir, &cache_value, &placeholder, false);
		self.draw_secondary_button(
			Rect::new(x + input_rect.w + 8.0, y, reset_w, 42.0),
			"Reset",
			None,
			Some(Action::CacheDirReset),
		);
		self.draw_primary_button(
			Rect::new(x + input_rect.w + 8.0 + reset_w + 8.0, y, apply_w, 42.0),
			"Apply",
			Some(Icon::Check),
			Action::CacheDirApply,
		);
		y += 42.0 + 8.0;
		let note = "Leave the field blank and choose Apply to return to the default folder. Changing the folder does not move files that are already cached.";
		let note_h = self.draw_wrapped(
			x,
			y,
			width,
			note,
			style(12.0, w400(), theme::TEXT_MUTED),
			Align::Left,
		);
		y += note_h + 18.0;

		let about = Rect::new(x, y, width, 82.0);
		self.painter.rounded_rect(about, 12.0, Color::alpha(0xffffff, 0.025));
		self.draw_rounded_border(about, 12.0, theme::BORDER_SOFT);
		self.painter.text_in(
			Rect::new(about.x + 18.0, about.y + 12.0, about.w - 36.0, 22.0),
			&format!("Legato v{}", snapshot.version),
			style(14.5, w600(), theme::TEXT),
			Align::Left,
		);
		self.painter.text_in(
			Rect::new(about.x + 18.0, about.y + 36.0, about.w - 36.0, 20.0),
			"GPL-3.0-only  ·  Built in Rust with wgpu and a custom UI layer.",
			style(12.5, w400(), theme::TEXT_SECONDARY),
			Align::Left,
		);
		self.painter.text_in(
			Rect::new(about.x + 18.0, about.y + 56.0, about.w - 36.0, 18.0),
			"Bundled font: Inter (SIL Open Font License 1.1).",
			style(11.5, w400(), theme::TEXT_MUTED),
			Align::Left,
		);
	}

	// ------------------------------------------------------------------
	// Shared settings widgets
	// ------------------------------------------------------------------

	fn row_icon_button(
		&mut self,
		rect: Rect,
		icon: Icon,
		size: f32,
		action: Action,
		danger: bool,
	) -> u64 {
		let id = self.reserve_id();
		let hovered = self.is_hovered(id);
		if hovered {
			self.painter.rounded_rect(
				rect,
				8.0,
				if danger { theme::DANGER_SOFT } else { theme::HOVER_STRONG },
			);
		}
		let color = if hovered {
			if danger { theme::DANGER } else { theme::TEXT }
		} else {
			theme::TEXT_SECONDARY
		};
		icons::draw(
			&mut self.painter,
			rect.x + rect.w * 0.5,
			rect.y + rect.h * 0.5,
			icon,
			size,
			color,
		);
		self.push_hotspot(id, rect, action, CursorKind::PointingHand);
		id
	}

	fn draw_text_field(
		&mut self,
		rect: Rect,
		field: Field,
		value: &str,
		placeholder: &str,
		masked: bool,
	) {
		let id = self.reserve_id();
		let focused = self.focused == Some(field);
		let hovered = self.is_hovered(id);
		let focus_progress = if focused { self.back_focus_dismiss_progress() } else { 0.0 };
		let bg = if focused { Color::hex(0x26262b) } else { theme::INPUT_BG };
		self.painter.rounded_rect(rect, 10.0, bg);
		let border = if focused {
			theme::ACCENT.mix(theme::BORDER, focus_progress)
		} else if hovered {
			Color::hex(0x4c4c55)
		} else {
			theme::BORDER
		};
		self.draw_rounded_border(rect, 10.0, border);

		let text_rect = Rect::new(rect.x + 12.0, rect.y, rect.w - 24.0, rect.h);
		let display = if masked {
			"\u{2022}".repeat(value.chars().count())
		} else {
			value.to_string()
		};
		let text_style = style(14.0, w400(), theme::TEXT);
		let selection = self.selection(field, value.len());
		let leading = self.draw_text_field_visual(
			rect,
			text_rect,
			value,
			&display,
			placeholder,
			text_style,
			focused,
			selection,
		);
		self.text_field_leading.insert(field, leading);
		self.text_fields.push(TextFieldInfo {
			key: field.key(),
			x: rect.x,
			y: rect.y,
			width: rect.w,
			height: rect.h,
			text: value.to_string(),
			placeholder: placeholder.to_string(),
			selection_start: byte_to_utf16(value, selection.start),
			selection_end: byte_to_utf16(value, selection.end),
			secret: masked,
			url: field == Field::RemoteUrl,
		});
		self.push_hotspot(id, rect, Action::Focus(field), CursorKind::Text);
	}

	fn draw_text_field_visual(
		&mut self,
		rect: Rect,
		text_rect: Rect,
		value: &str,
		display: &str,
		placeholder: &str,
		text_style: crate::paint::TextStyle,
		focused: bool,
		selection: crate::ui::TextSelection,
	) -> usize {
		let selection_start_chars = value[..selection.start].chars().count();
		let selection_end_chars = value[..selection.end].chars().count();
		let mut leading = 0_usize;
		if focused && selection_start_chars > 0 {
			while leading < selection_start_chars {
				let caret_byte = char_byte_at(&display, leading + selection_end_chars);
				let prefix = (
					char_byte_at(&display, leading)..caret_byte
				);
				let width = (
					self
					. painter
					. measure_text(&display[prefix], 14.0, w400())
				);
				if width <= text_rect.w - 8.0 {
					break;
				}
				leading += 1;
			}
		}
		let leading_byte = char_byte_at(&display, leading);
		let caret_byte = char_byte_at(&display, leading + selection_end_chars);
		let shown = display[leading_byte..].to_string();
		if shown.is_empty() {
			self.painter.text_in(
				text_rect,
				placeholder,
				style(14.0, w400(), theme::TEXT_FAINT),
				Align::Left,
			);
		} else {
			self.painter.text_in(text_rect, &shown, text_style, Align::Left);
		}
		if focused && selection.start != selection.end {
			let start_byte = char_byte_at(&display, leading + selection_start_chars);
			let start_x = text_rect.x + (
				self
				. painter
				. measure_text(&display[leading_byte..start_byte], 14.0, w400())
			);
			let end_x = text_rect.x + (
				self
				. painter
				. measure_text(&display[leading_byte..caret_byte], 14.0, w400())
			);
			let alpha = 0.26 * (1.0 - self.back_focus_dismiss_progress());
			if alpha > 0.001 {
				self.painter.rounded_rect(
					Rect::new(start_x, rect.y + 10.0, (end_x - start_x).max(2.0), rect.h - 20.0),
					4.0,
					theme::ACCENT.with_alpha(alpha),
				);
			}
		}
		if focused && fresh_caret(self) {
			let caret_width = (
				self
				. painter
				. measure_text(&display[leading_byte..caret_byte], 14.0, w400())
			);
			let caret_x = (text_rect.x + caret_width + 1.5).min(text_rect.right() - 1.0);
			let center_y = rect.y + rect.h * 0.5;
			let alpha = 1.0 - self.back_focus_dismiss_progress();
			if alpha > 0.02 {
				self.painter.line(
					caret_x,
					center_y - 9.0,
					caret_x,
					center_y + 9.0,
					1.6,
					theme::ACCENT_BRIGHT.with_alpha(alpha),
				);
			}
		}
		leading
	}
}

fn char_byte_at(text: &str, char_index: usize) -> usize {
	text
	. char_indices()
	. nth(char_index)
	. map(|(index, _)| index)
	. unwrap_or(text.len())
}

fn format_cache_size(limit_mb: u64) -> String {
	if limit_mb >= 1024 && limit_mb % 1024 == 0 {
		format!("{} GB", limit_mb / 1024)
	} else {
		format!("{limit_mb} MB")
	}
}

fn format_bytes(bytes: u64) -> String {
	let mib = bytes as f64 / (1024.0 * 1024.0);
	if mib >= 1024.0 {
		format!("{:.2} GB", mib / 1024.0)
	} else if mib >= 10.0 {
		format!("{mib:.1} MB")
	} else {
		format!("{mib:.2} MB")
	}
}
