use std::sync::Arc;
use std::time::Instant;

use legato_engine::model::{AppSnapshot, Command, ExplorerLocation};

use crate::paint::Rect;

use super::{
	CachedExplorerView,
	MainView,
	PendingExplorerReveal,
	SettingsTab,
	Ui,
	UiLayout,
	explorer_auto_select_location,
	reveal_scroll_for_index,
	reveal_track_index,
	views,
};

pub(crate) const BACKWARD_DIRECTION: f32 = 1.0;
pub(crate) const FORWARD_DIRECTION: f32 = -1.0;
pub(crate) const FORWARD_LOADING_DELAY_MS: f32 = 150.0;
pub(crate) const FORWARD_LOADING_FADE_MS: f32 = 120.0;
pub(crate) const FORWARD_LOADING_SWEEP_MS: f32 = 900.0;
const FORWARD_ANIMATION_MS: f32 = 160.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TransitionStyle {
	Depth,
	TabSlide,
}

#[derive(Clone, Debug)]
pub(crate) struct PreviewState {
	pub view: MainView,
	pub snapshot: Arc<AppSnapshot>,
	pub sidebar_scroll: f32,
	pub sources_scroll: f32,
	pub explorer_scroll: f32,
	pub queue_scroll: f32,
	pub settings_scroll: f32,
	pub settings_tab: SettingsTab,
	pub explorer_selected: Option<usize>,
}

#[derive(Clone, Debug)]
pub(crate) struct PendingForward {
	pub outgoing: PreviewState,
	pub target_view: MainView,
	pub trigger_sequence: u64,
	pub target_sequence: Option<u64>,
	pub reveal: Option<PendingExplorerReveal>,
	pub direction: f32,
	pub started: Instant,
}

#[derive(Clone, Debug)]
pub(crate) struct ForwardAnimation {
	pub progress: f32,
	pub direction: f32,
	pub started: Instant,
	pub outgoing: PreviewState,
	pub incoming: PreviewState,
	pub style: TransitionStyle,
}

pub(crate) fn transition_layer_offsets(
	progress: f32,
	direction: f32,
	main_width: f32,
) -> (f32, f32) {
	let progress = progress.clamp(0.0, 1.0);
	let outgoing = direction * 0.28 * main_width * progress;
	let incoming = -direction * 0.08 * main_width * (1.0 - progress);
	(outgoing, incoming)
}

pub(crate) fn tab_slide_offsets(
	progress: f32,
	direction: f32,
	main_width: f32,
) -> (f32, f32) {
	let progress = progress.clamp(0.0, 1.0);
	let outgoing = direction * main_width * progress;
	let incoming = -direction * main_width * (1.0 - progress);
	(outgoing, incoming)
}

pub(crate) fn transition_scales(progress: f32) -> (f32, f32) {
	let progress = progress.clamp(0.0, 1.0);
	(1.0 - 0.06 * progress, 0.94 + 0.06 * progress)
}

fn main_tab_index(view: MainView) -> u8 {
	match view {
		MainView::Queue => 0,
		MainView::Sources | MainView::Explorer => 2,
		MainView::Settings => 3,
	}
}

fn tab_slide_direction(from: MainView, to: MainView) -> Option<f32> {
	let from = main_tab_index(from);
	let to = main_tab_index(to);
	if from == to {
		None
	} else if to > from {
		Some(FORWARD_DIRECTION)
	} else {
		Some(BACKWARD_DIRECTION)
	}
}

pub(crate) fn loading_indicator_fade(elapsed_ms: f32) -> f32 {
	let progress = (
		(elapsed_ms - FORWARD_LOADING_DELAY_MS) / FORWARD_LOADING_FADE_MS
	).clamp(0.0, 1.0);
	progress * progress * (3.0 - 2.0 * progress)
}

pub(crate) fn loading_indicator_offset(
	elapsed_ms: f32,
	track_width: f32,
	segment_width: f32,
) -> f32 {
	let sweep_elapsed = (elapsed_ms - FORWARD_LOADING_DELAY_MS).max(0.0);
	let phase = (sweep_elapsed % FORWARD_LOADING_SWEEP_MS) / FORWARD_LOADING_SWEEP_MS;
	let eased = phase * phase * (3.0 - 2.0 * phase);
	(track_width - segment_width).max(0.0) * eased
}

pub(crate) fn next_forward_target_sequence(
	trigger_sequence: u64,
	tracked_sequence: Option<u64>,
	snapshot_sequence: u64,
) -> Option<u64> {
	if snapshot_sequence <= trigger_sequence {
		return tracked_sequence;
	}
	if let Some(tracked) = tracked_sequence {
		if snapshot_sequence < tracked {
			return Some(tracked);
		}
	}
	Some(snapshot_sequence)
}

pub(crate) fn forward_target_ready(
	trigger_sequence: u64,
	target_sequence: Option<u64>,
	snapshot_sequence: u64,
	loading: bool,
) -> bool {
	target_sequence.is_some_and(|target| {
		snapshot_sequence > trigger_sequence && target == snapshot_sequence && !loading
	})
}

impl Ui {
	pub(crate) fn capture_preview(&self, view: MainView) -> PreviewState {
		PreviewState {
			view,
			snapshot: self.snapshot.clone(),
			sidebar_scroll: self.sidebar_scroll,
			sources_scroll: self.sources_scroll,
			explorer_scroll: self.explorer_scroll,
			queue_scroll: self.queue_scroll,
			settings_scroll: self.settings_scroll,
			settings_tab: self.settings_tab,
			explorer_selected: self.explorer_selected,
		}
	}

	pub(crate) fn preview_with_cached_explorer(
		&self,
		cached: &CachedExplorerView,
	) -> PreviewState {
		let mut snapshot = (*self.snapshot).clone();
		snapshot.explorer = cached.explorer.clone();
		let mut preview = self.capture_preview(MainView::Explorer);
		preview.snapshot = Arc::new(snapshot);
		preview.explorer_scroll = cached.scroll;
		preview.explorer_selected = None;
		preview
	}

	pub(crate) fn forward_direction_for_target(&self, target: &ExplorerLocation) -> f32 {
		if self.view == MainView::Explorer {
			if let Some(current) = self.snapshot.explorer.location.as_ref() {
				if explorer_depth(target) < explorer_depth(current) {
					return BACKWARD_DIRECTION;
				}
			}
		}
		FORWARD_DIRECTION
	}

	pub(crate) fn forward_transition_active(&self) -> bool {
		self.forward_pending.is_some() || self.forward_animation.is_some()
	}

	pub(crate) fn begin_tab_slide(
		&mut self,
		target_view: MainView,
		settings_tab: Option<SettingsTab>,
	) -> bool {
		if self.layout_mode != UiLayout::Mobile {
			return false;
		}
		let Some(direction) = tab_slide_direction(self.view, target_view) else {
			return false;
		};
		if self.back_gesture.is_some() || self.forward_transition_active() {
			return true;
		}
		let outgoing = self.capture_preview(self.view);
		let mut incoming = self.capture_preview(target_view);
		if let Some(tab) = settings_tab {
			incoming.settings_tab = tab;
			if target_view == MainView::Settings {
				incoming.settings_scroll = 0.0;
			}
		}
		self.context_menu = None;
		self.queue_menu = None;
		self.text_menu = None;
		self.focused = None;
		self.pending_explorer_reveal = None;
		self.held_explorer_preview = None;
		self.last_click = None;
		self.touch_pending = None;
		self.touch_scroll = None;
		self.touch_inertia = None;
		self.active = None;
		self.cancel_autoscroll();
		self.clear_overscroll();
		self.forward_animation = Some(ForwardAnimation {
			progress: 0.0,
			direction,
			started: Instant::now(),
			outgoing,
			incoming,
			style: TransitionStyle::TabSlide,
		});
		true
	}

	pub(crate) fn begin_forward_navigation(
		&mut self,
		command: Option<Command>,
		target_view: MainView,
		reveal: Option<PendingExplorerReveal>,
		direction: f32,
	) -> bool {
		if (
			self.back_gesture.is_some()
			|| self.forward_pending.is_some()
			|| self.forward_animation.is_some()
		) {
			return false;
		}
		let auto_select = explorer_auto_select_location(
			command.as_ref(),
			target_view,
			reveal.is_some(),
		);
		let outgoing = self.capture_preview(self.view);
		self.context_menu = None;
		self.queue_menu = None;
		self.text_menu = None;
		self.focused = None;
		self.pending_explorer_reveal = None;
		self.pending_explorer_auto_select = auto_select;
		self.held_explorer_preview = None;
		self.explorer_selected = None;
		self.last_click = None;
		self.touch_pending = None;
		self.touch_scroll = None;
		self.touch_inertia = None;
		self.active = None;
		self.cancel_autoscroll();
		self.clear_overscroll();
		let Some(command) = command else {
			if let Some(reveal) = &reveal {
				self.apply_reveal_preview(reveal);
			}
			let incoming = self.capture_preview(target_view);
			self.forward_animation = Some(ForwardAnimation {
				progress: 0.0,
				direction,
				started: Instant::now(),
				outgoing,
				incoming,
				style: TransitionStyle::Depth,
			});
			return true;
		};
		self.forward_pending = Some(PendingForward {
			outgoing,
			target_view,
			trigger_sequence: self.snapshot.explorer.sequence,
			target_sequence: None,
			reveal,
			direction,
			started: Instant::now(),
		});
		self.engine.send(command);
		true
	}

	pub(crate) fn update_forward_navigation(&mut self) {
		if self.forward_pending.is_none() {
			return;
		}
		let sequence = self.snapshot.explorer.sequence;
		let loading = self.snapshot.explorer.loading;
		let Some(pending) = self.forward_pending.as_mut() else {
			return;
		};
		pending.target_sequence = next_forward_target_sequence(
			pending.trigger_sequence,
			pending.target_sequence,
			sequence,
		);
		if !forward_target_ready(
			pending.trigger_sequence,
			pending.target_sequence,
			sequence,
			loading,
		) {
			return;
		}
		let pending = self.forward_pending.take().unwrap();
		if let Some(reveal) = &pending.reveal {
			self.apply_reveal_preview(reveal);
		}
		let incoming = self.capture_preview(pending.target_view);
		self.forward_animation = Some(ForwardAnimation {
			progress: 0.0,
			direction: pending.direction,
			started: Instant::now(),
			outgoing: pending.outgoing,
			incoming,
			style: TransitionStyle::Depth,
		});
	}

	pub(crate) fn finish_forward_animation(&mut self, now: Instant) -> bool {
		let Some(animation) = self.forward_animation.take() else {
			return false;
		};
		self.apply_preview_state(&animation.incoming);
		if self.pending_back_gesture.is_some() {
			let fallback = explorer_preview_from_preview(&animation.outgoing);
			self.resume_pending_back_gesture(fallback, now);
		}
		true
	}

	pub(crate) fn abort_pending_forward_navigation(&mut self) {
		let Some(pending) = self.forward_pending.take() else {
			return;
		};
		self.pending_explorer_auto_select = None;
		self.pending_back_gesture = None;
		if pending.outgoing.view != MainView::Explorer || self.view != MainView::Explorer {
			return;
		}
		if let Some(location) = pending.outgoing.snapshot.explorer.location.clone() {
			self.held_explorer_preview = Some(CachedExplorerView {
				location,
				explorer: pending.outgoing.snapshot.explorer.clone(),
				scroll: pending.outgoing.explorer_scroll,
			});
		}
		self.engine.send(Command::GoBack);
	}

	fn apply_preview_state(&mut self, incoming: &PreviewState) {
		self.view = incoming.view;
		self.sidebar_scroll = incoming.sidebar_scroll;
		self.sources_scroll = incoming.sources_scroll;
		self.explorer_scroll = incoming.explorer_scroll;
		self.queue_scroll = incoming.queue_scroll;
		self.settings_scroll = incoming.settings_scroll;
		self.settings_tab = incoming.settings_tab;
		self.explorer_selected = incoming.explorer_selected;
		self.pending_explorer_reveal = None;
		self.held_explorer_preview = None;
		if self.view == MainView::Explorer {
			self.remember_explorer_scroll();
		}
	}

	pub(crate) fn advance_forward_transition(&mut self, now: Instant) {
		let Some(animation) = self.forward_animation.as_ref() else {
			return;
		};
		let elapsed = now.saturating_duration_since(animation.started).as_secs_f32();
		let duration = (FORWARD_ANIMATION_MS / 1000.0).max(0.001);
		let t = (elapsed / duration).clamp(0.0, 1.0);
		if t < 1.0 {
			let progress = 1.0 - (1.0 - t).powi(3);
			if let Some(animation) = self.forward_animation.as_mut() {
				animation.progress = progress;
			}
			return;
		}
		self.finish_forward_animation(now);
	}

	fn apply_reveal_preview(&mut self, reveal: &PendingExplorerReveal) {
		if self.snapshot.explorer.location.as_ref() != Some(&reveal.location) {
			return;
		}
		let Some(index) = (
			reveal_track_index(&self.snapshot.explorer.entries, &reveal.track_id)
		) else {
			return;
		};
		self.explorer_selected = Some(index);
		let main = self.layout.main;
		if main.w <= 20.0 || main.h <= 20.0 {
			return;
		}
		let list_rect = Rect::new(
			main.x + 16.0,
			main.y + 126.0,
			(main.w - 32.0).max(10.0),
			(main.bottom() - main.y - 126.0 - 8.0).max(10.0),
		);
		let content_height = (
			self.snapshot.explorer.entries.len() as f32 * views::EXPLORER_ROW_HEIGHT
		);
		let max_scroll = (content_height - list_rect.h + 8.0).max(0.0);
		self.explorer_scroll = reveal_scroll_for_index(index, list_rect.h, max_scroll);
	}
}

fn explorer_preview_from_preview(preview: &PreviewState) -> Option<CachedExplorerView> {
	if preview.view != MainView::Explorer {
		return None;
	}
	let location = preview.snapshot.explorer.location.clone()?;
	Some(CachedExplorerView {
		location,
		explorer: preview.snapshot.explorer.clone(),
		scroll: preview.explorer_scroll,
	})
}

fn explorer_depth(location: &ExplorerLocation) -> usize {
	match location {
		ExplorerLocation::Local { relative, .. } => {
			1 + relative.split('/').filter(|part| !part.is_empty()).count()
		}
		ExplorerLocation::WebDav { crumbs, .. } => crumbs.len().max(1),
		ExplorerLocation::Saf { segments, .. } => 1 + segments.len(),
	}
}

#[cfg(test)]
mod tests {
	use super::{
		BACKWARD_DIRECTION,
		FORWARD_DIRECTION,
		FORWARD_LOADING_DELAY_MS,
		FORWARD_LOADING_FADE_MS,
		FORWARD_LOADING_SWEEP_MS,
		forward_target_ready,
		loading_indicator_fade,
		loading_indicator_offset,
		next_forward_target_sequence,
		tab_slide_direction,
		tab_slide_offsets,
		transition_layer_offsets,
		transition_scales,
	};
	use crate::ui::MainView;
	use legato_engine::model::{Crumb, ExplorerLocation, SafSegment};

	#[test]
	fn explorer_depth_tracks_nesting_for_all_sources() {
		let local = ExplorerLocation::Local {
			root_id: "root".to_string(),
			relative: "Album/Disc".to_string(),
		};
		assert_eq!(super::explorer_depth(&local), 3);
		let root = ExplorerLocation::Local {
			root_id: "root".to_string(),
			relative: String::new(),
		};
		assert_eq!(super::explorer_depth(&root), 1);
		let remote = ExplorerLocation::WebDav {
			server_id: "dav".to_string(),
			url: "https://example.test/Album".to_string(),
			crumbs: vec![
				Crumb {
					name: "Server".to_string(),
					url: "https://example.test/".to_string(),
				},
				Crumb {
					name: "Album".to_string(),
					url: "https://example.test/Album".to_string(),
				},
			],
		};
		assert_eq!(super::explorer_depth(&remote), 2);
		let saf = ExplorerLocation::Saf {
			root_id: "root".to_string(),
			segments: vec![SafSegment {
				name: "Album".to_string(),
				document_id: "1".to_string(),
			}],
		};
		assert_eq!(super::explorer_depth(&saf), 2);
	}

	#[test]
	fn transition_offsets_mirror_for_forward_navigation() {
		let width = 500.0;
		let (back_out, back_in) = transition_layer_offsets(0.5, BACKWARD_DIRECTION, width);
		assert!((back_out - 0.14 * width).abs() < 0.001);
		assert!((back_in + 0.04 * width).abs() < 0.001);
		let (forward_out, forward_in) = transition_layer_offsets(0.5, FORWARD_DIRECTION, width);
		assert!((forward_out + 0.14 * width).abs() < 0.001);
		assert!((forward_in - 0.04 * width).abs() < 0.001);
		let (forward_out_end, forward_in_end) = (
			transition_layer_offsets(1.0, FORWARD_DIRECTION, width)
		);
		assert!((forward_out_end + 0.28 * width).abs() < 0.001);
		assert_eq!(forward_in_end, 0.0);
		let (back_out_start, back_in_start) = (
			transition_layer_offsets(0.0, BACKWARD_DIRECTION, width)
		);
		assert_eq!(back_out_start, 0.0);
		assert!((back_in_start + 0.08 * width).abs() < 0.001);
		let (out_scale, in_scale) = transition_scales(0.0);
		assert_eq!((out_scale, in_scale), (1.0, 0.94));
		let (out_scale, in_scale) = transition_scales(1.0);
		assert!((out_scale - 0.94).abs() < 0.001);
		assert_eq!(in_scale, 1.0);
	}

	#[test]
	fn tab_slide_direction_follows_bottom_bar_order() {
		assert_eq!(
			tab_slide_direction(MainView::Queue, MainView::Sources),
			Some(FORWARD_DIRECTION),
		);
		assert_eq!(
			tab_slide_direction(MainView::Queue, MainView::Settings),
			Some(FORWARD_DIRECTION),
		);
		assert_eq!(
			tab_slide_direction(MainView::Sources, MainView::Settings),
			Some(FORWARD_DIRECTION),
		);
		assert_eq!(
			tab_slide_direction(MainView::Settings, MainView::Sources),
			Some(BACKWARD_DIRECTION),
		);
		assert_eq!(
			tab_slide_direction(MainView::Settings, MainView::Queue),
			Some(BACKWARD_DIRECTION),
		);
		assert_eq!(
			tab_slide_direction(MainView::Explorer, MainView::Queue),
			Some(BACKWARD_DIRECTION),
		);
		assert_eq!(tab_slide_direction(MainView::Explorer, MainView::Sources), None);
		assert_eq!(tab_slide_direction(MainView::Queue, MainView::Queue), None);
	}

	#[test]
	fn tab_slide_moves_full_pages_without_parallax() {
		let width = 400.0;
		assert_eq!(
			tab_slide_offsets(0.0, FORWARD_DIRECTION, width),
			(0.0, width),
		);
		assert_eq!(
			tab_slide_offsets(0.5, FORWARD_DIRECTION, width),
			(-200.0, 200.0),
		);
		assert_eq!(
			tab_slide_offsets(1.0, FORWARD_DIRECTION, width),
			(-width, 0.0),
		);
		let (outgoing, incoming) = tab_slide_offsets(0.25, FORWARD_DIRECTION, width);
		assert!((outgoing + 100.0).abs() < 0.001);
		assert!((incoming - 300.0).abs() < 0.001);
		assert!((incoming - outgoing - width).abs() < 0.001);
		assert_eq!(
			tab_slide_offsets(0.5, BACKWARD_DIRECTION, width),
			(200.0, -200.0),
		);
		assert_eq!(
			tab_slide_offsets(1.0, BACKWARD_DIRECTION, width),
			(width, 0.0),
		);
	}

	#[test]
	fn loading_indicator_waits_then_sweeps_across_track() {
		assert_eq!(loading_indicator_fade(0.0), 0.0);
		assert_eq!(loading_indicator_fade(FORWARD_LOADING_DELAY_MS), 0.0);
		let mid_fade = loading_indicator_fade(
			FORWARD_LOADING_DELAY_MS + FORWARD_LOADING_FADE_MS * 0.5,
		);
		assert!((mid_fade - 0.5).abs() < 0.001);
		assert_eq!(
			loading_indicator_fade(FORWARD_LOADING_DELAY_MS + FORWARD_LOADING_FADE_MS),
			1.0,
		);
		let track = 400.0;
		let segment = 80.0;
		assert_eq!(
			loading_indicator_offset(FORWARD_LOADING_DELAY_MS, track, segment),
			0.0,
		);
		let quarter = loading_indicator_offset(
			FORWARD_LOADING_DELAY_MS + FORWARD_LOADING_SWEEP_MS * 0.25,
			track,
			segment,
		);
		assert!(quarter > 0.0 && quarter < track - segment);
		let end = (
			loading_indicator_offset(
				FORWARD_LOADING_DELAY_MS + FORWARD_LOADING_SWEEP_MS * 0.999,
				track,
				segment,
			)
		);
		assert!((end - (track - segment)).abs() < 2.0);
	}

	#[test]
	fn forward_navigation_waits_for_a_new_load_sequence_to_finish() {
		let trigger = 7;
		assert_eq!(next_forward_target_sequence(trigger, None, trigger), None);
		assert_eq!(next_forward_target_sequence(trigger, None, 8), Some(8));
		let tracked = Some(8);
		assert!(!forward_target_ready(trigger, tracked, 8, true));
		assert!(forward_target_ready(trigger, tracked, 8, false));
		assert_eq!(next_forward_target_sequence(trigger, tracked, 8), Some(8));
		assert_eq!(next_forward_target_sequence(trigger, tracked, 9), Some(9));
		assert_eq!(next_forward_target_sequence(trigger, None, 8), Some(8));
		assert!(forward_target_ready(trigger, Some(8), 8, false));
		assert!(!forward_target_ready(trigger, None, 8, false));
	}
}
