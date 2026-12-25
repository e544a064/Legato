use std::time::Instant;

use legato_engine::model::{AppSnapshot, ExplorerLocation, ExplorerSnapshot};

use super::{MainView, Ui, forward, source_exists};

const BACK_COMMIT_MS: f32 = 160.0;
const BACK_CANCEL_MS: f32 = 180.0;
const BACK_SWIPE_TRAVEL_FRACTION: f32 = 0.5;
const BACK_CATCHUP_TAU: f32 = 0.04;
const BACK_CATCHUP_EPSILON: f32 = 0.002;
const MAX_CACHED_EXPLORER_VIEWS: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum BackTarget {
	Exit,
	ClearQueueConfirm,
	TextMenu,
	ContextMenu,
	QueueMenu,
	RemoteForm,
	Focus,
	ExplorerBack {
		location: Option<ExplorerLocation>,
	},
	ExplorerToSources,
	SourcesToQueue,
	SettingsToQueue,
}

#[derive(Clone, Debug)]
pub(crate) struct CachedExplorerView {
	pub location: ExplorerLocation,
	pub explorer: ExplorerSnapshot,
	pub scroll: f32,
}

#[derive(Clone, Debug)]
struct BackSettle {
	from: f32,
	to: f32,
	started: Instant,
	duration_ms: f32,
}

#[derive(Clone, Copy, Debug)]
struct BackTouch {
	start_x: f32,
	direction: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PendingBackGesture {
	progress: f32,
	touch: Option<BackTouch>,
	commit_requested: bool,
}

impl PendingBackGesture {
	fn new(progress: f32, touch: Option<BackTouch>) -> Self {
		Self {
			progress,
			touch,
			commit_requested: false,
		}
	}

	fn apply_framework_progress(&mut self, progress: f32) -> bool {
		if progress >= 0.999 {
			return false;
		}
		self.progress = progress.clamp(0.0, 1.0);
		self.touch = None;
		true
	}

	fn apply_touch_progress(&mut self, x: f32, width: f32) -> bool {
		let Some(touch) = self.touch else {
			return false;
		};
		self.progress = back_touch_progress(touch.start_x, touch.direction, x, width);
		true
	}

	fn into_back_gesture(
		self,
		target: BackTarget,
		explorer_preview: Option<CachedExplorerView>,
		now: Instant,
	) -> BackGesture {
		let mut gesture = BackGesture {
			target,
			progress: self.progress,
			visual_progress: 0.0,
			catching_up: self.progress > 0.001,
			last_progress_time: now,
			settle: None,
			explorer_preview,
			touch: self.touch,
		};
		if self.commit_requested {
			gesture.begin_commit(now);
		}
		gesture
	}
}

#[derive(Clone, Debug)]
pub(crate) struct BackGesture {
	pub target: BackTarget,
	pub progress: f32,
	pub visual_progress: f32,
	settle: Option<BackSettle>,
	pub explorer_preview: Option<CachedExplorerView>,
	touch: Option<BackTouch>,
	catching_up: bool,
	last_progress_time: Instant,
}

impl BackGesture {
	pub(crate) fn is_settling(&self) -> bool {
		self.settle.is_some()
	}

	fn apply_framework_progress(&mut self, progress: f32) -> bool {
		if self.is_settling() || progress >= 0.999 {
			return false;
		}
		self.progress = progress.clamp(0.0, 1.0);
		if !self.catching_up {
			self.visual_progress = self.progress;
		}
		self.touch = None;
		true
	}

	fn apply_touch_progress(&mut self, x: f32, width: f32) -> bool {
		if self.is_settling() {
			return false;
		}
		let Some(touch) = self.touch else {
			return false;
		};
		self.progress = back_touch_progress(touch.start_x, touch.direction, x, width);
		if !self.catching_up {
			self.visual_progress = self.progress;
		}
		true
	}

	fn begin_commit(&mut self, now: Instant) {
		let from = self.visual_progress;
		self.progress = from;
		self.catching_up = false;
		self.settle = Some(BackSettle {
			from,
			to: 1.0,
			started: now,
			duration_ms: if (1.0 - from).abs() <= 0.001 { 0.0 } else { BACK_COMMIT_MS },
		});
	}
}

impl Ui {
	pub fn has_back_action(&self) -> bool {
		!matches!(self.back_target(), BackTarget::Exit)
	}

	pub(crate) fn back_target(&self) -> BackTarget {
		if self.clear_queue_confirm {
			return BackTarget::ClearQueueConfirm;
		}
		if self.text_menu.is_some() {
			return BackTarget::TextMenu;
		}
		if self.context_menu.is_some() {
			return BackTarget::ContextMenu;
		}
		if self.queue_menu.is_some() {
			return BackTarget::QueueMenu;
		}
		if self.remote_form.is_some() && self.view == MainView::Settings {
			return BackTarget::RemoteForm;
		}
		if self.focused.is_some() {
			return BackTarget::Focus;
		}
		match self.view {
			MainView::Queue => BackTarget::Exit,
			MainView::Sources => BackTarget::SourcesToQueue,
			MainView::Settings => BackTarget::SettingsToQueue,
			MainView::Explorer => {
				let at_source_root = match self.snapshot.explorer.location.as_ref() {
					Some(ExplorerLocation::Local { relative, .. }) => relative.is_empty(),
					Some(ExplorerLocation::WebDav { crumbs, .. }) => crumbs.len() <= 1,
					Some(ExplorerLocation::Saf { segments, .. }) => segments.is_empty(),
					None => true,
				};
				if (
					!at_source_root
					&& self.snapshot.explorer.can_go_back
					&& !self.snapshot.explorer.loading
				) {
					BackTarget::ExplorerBack {
						location: self.snapshot.explorer.back_location.clone(),
					}
				} else {
					BackTarget::ExplorerToSources
				}
			}
		}
	}

	fn prepare_for_back_gesture(&mut self) {
		self.clear_touch_gestures();
		self.active = None;
		self.cancel_autoscroll();
		self.clear_overscroll();
	}

	fn explorer_preview_for_target(&self, target: &BackTarget) -> Option<CachedExplorerView> {
		self.explorer_preview_for_target_with_fallback(target, None)
	}

	fn explorer_preview_for_target_with_fallback(
		&self,
		target: &BackTarget,
		fallback: Option<CachedExplorerView>,
	) -> Option<CachedExplorerView> {
		match target {
			BackTarget::ExplorerBack { location } => {
				if let Some(fallback) = fallback {
					if location.as_ref() == Some(&fallback.location) {
						return Some(fallback);
					}
				}
				Some(self.explorer_preview_for(location.as_ref()))
			}
			_ => None,
		}
	}

	pub(crate) fn resume_pending_back_gesture(
		&mut self,
		fallback: Option<CachedExplorerView>,
		now: Instant,
	) -> bool {
		let Some(pending) = self.pending_back_gesture.take() else {
			return false;
		};
		let target = self.back_target();
		if matches!(target, BackTarget::Exit) {
			return false;
		}
		let explorer_preview = (
			self.explorer_preview_for_target_with_fallback(&target, fallback)
		);
		self.back_gesture = Some(pending.into_back_gesture(target, explorer_preview, now));
		true
	}

	fn start_back_gesture(
		&mut self,
		target: BackTarget,
		progress: f32,
		settle: Option<BackSettle>,
		touch: Option<BackTouch>,
	) {
		let explorer_preview = self.explorer_preview_for_target(&target);
		let now = Instant::now();
		self.back_gesture = Some(BackGesture {
			target,
			progress,
			visual_progress: progress,
			catching_up: false,
			last_progress_time: now,
			settle,
			explorer_preview,
			touch,
		});
	}

	pub fn back_gesture_started(
		&mut self,
		progress: f32,
		touch_x: Option<f32>,
		swipe_edge: i32,
	) {
		let touch = back_touch_from_event(touch_x, swipe_edge);
		let progress = progress.clamp(0.0, 1.0);
		self.pending_back_gesture = None;
		self.back_gesture = None;
		self.prepare_for_back_gesture();
		if self.forward_pending.is_some() || self.forward_animation.is_some() {
			self.pending_back_gesture = Some(PendingBackGesture::new(progress, touch));
			return;
		}
		let target = self.back_target();
		if matches!(target, BackTarget::Exit) {
			return;
		}
		self.start_back_gesture(target, progress, None, touch);
	}

	pub fn back_gesture_progressed(&mut self, progress: f32) {
		if let Some(pending) = self.pending_back_gesture.as_mut() {
			pending.apply_framework_progress(progress);
			return;
		}
		if let Some(gesture) = self.back_gesture.as_mut() {
			gesture.apply_framework_progress(progress);
		}
	}

	pub(crate) fn back_gesture_touch_moved(&mut self, x: f32) {
		let width = self.layout.width;
		if let Some(pending) = self.pending_back_gesture.as_mut() {
			pending.apply_touch_progress(x, width);
			return;
		}
		if let Some(gesture) = self.back_gesture.as_mut() {
			gesture.apply_touch_progress(x, width);
		}
	}

	pub fn begin_back_commit(&mut self) -> bool {
		if self.pending_back_gesture.is_some() {
			if self.forward_pending.is_some() {
				self.pending_back_gesture = None;
				self.abort_pending_forward_navigation();
			} else if let Some(pending) = self.pending_back_gesture.as_mut() {
				pending.commit_requested = true;
			}
			return true;
		}
		if self.forward_transition_active() {
			return true;
		}
		if self.back_gesture.is_some() {
			return self.commit_back_gesture();
		}
		let target = self.back_target();
		self.begin_back_target(target)
	}

	pub(crate) fn begin_back_target(&mut self, target: BackTarget) -> bool {
		if self.forward_transition_active() {
			return true;
		}
		if self.back_gesture.is_some() {
			return self.commit_back_gesture();
		}
		if matches!(target, BackTarget::Exit) {
			return false;
		}
		self.prepare_for_back_gesture();
		let settle = Some(BackSettle {
			from: 0.0,
			to: 1.0,
			started: Instant::now(),
			duration_ms: BACK_COMMIT_MS,
		});
		self.start_back_gesture(target, 0.0, settle, None);
		true
	}

	pub fn back_gesture_cancelled(&mut self) {
		if self.pending_back_gesture.take().is_some() {
			return;
		}
		let Some(gesture) = self.back_gesture.as_ref() else {
			return;
		};
		if gesture.is_settling() {
			return;
		}
		if gesture.visual_progress <= 0.001 {
			self.back_gesture = None;
			return;
		}
		let from = gesture.visual_progress;
		if let Some(gesture) = self.back_gesture.as_mut() {
			gesture.progress = from;
			gesture.catching_up = false;
			gesture.settle = Some(BackSettle {
				from,
				to: 0.0,
				started: Instant::now(),
				duration_ms: BACK_CANCEL_MS,
			});
		}
	}

	/// Starts the commit animation for an active gesture.
	/// Returns false when no gesture is active, so callers should invoke back immediately.
	pub fn commit_back_gesture(&mut self) -> bool {
		if self.pending_back_gesture.is_some() {
			if self.forward_pending.is_some() {
				self.pending_back_gesture = None;
				self.abort_pending_forward_navigation();
			} else if let Some(pending) = self.pending_back_gesture.as_mut() {
				pending.commit_requested = true;
			}
			return true;
		}
		let Some(gesture) = self.back_gesture.as_ref() else {
			return false;
		};
		if gesture.is_settling() {
			return true;
		}
		let now = Instant::now();
		if let Some(gesture) = self.back_gesture.as_mut() {
			gesture.begin_commit(now);
		}
		true
	}

	pub(crate) fn advance_back_gesture(&mut self, now: Instant) {
		let Some(gesture) = self.back_gesture.as_mut() else {
			return;
		};
		if let Some(settle) = gesture.settle.as_ref() {
			let duration = (settle.duration_ms / 1000.0).max(0.001);
			let elapsed = now.saturating_duration_since(settle.started).as_secs_f32();
			let t = (elapsed / duration).clamp(0.0, 1.0);
			if t < 1.0 {
				let eased = 1.0 - (1.0 - t).powi(3);
				let progress = (
					settle.from + (settle.to - settle.from) * eased
				).clamp(0.0, 1.0);
				gesture.progress = progress;
				gesture.visual_progress = progress;
				return;
			}
			let commit = settle.to > 0.5;
			let Some(BackGesture {
				target,
				explorer_preview,
				..
			}) = self.back_gesture.take() else {
				return;
			};
			if !commit {
				return;
			}
			if matches!(&target, BackTarget::ExplorerBack { .. }) {
				if let Some(preview) = explorer_preview {
					self.explorer_scroll = preview.scroll;
					self.held_explorer_preview = Some(preview);
				}
			}
			if !self.apply_back_target(target) {
				self.back_exit_requested = true;
			}
			return;
		}
		if gesture.catching_up {
			let dt = (
				now.saturating_duration_since(gesture.last_progress_time)
					. as_secs_f32()
					. clamp(0.0, 0.05)
			);
			gesture.last_progress_time = now;
			let (visual, catching_up) = back_catch_up_progress(
				gesture.visual_progress,
				gesture.progress,
				dt,
			);
			gesture.visual_progress = visual;
			gesture.catching_up = catching_up;
		}
	}

	pub fn take_back_exit_requested(&mut self) -> bool {
		std::mem::take(&mut self.back_exit_requested)
	}

	pub fn back_animation_active(&self) -> bool {
		self.back_gesture.is_some()
		|| self.pending_back_gesture.is_some()
		|| self.forward_animation.is_some()
		|| self.forward_pending.as_ref().is_some_and(|pending| {
			pending.started.elapsed().as_secs_f32() * 1000.0 >= forward::FORWARD_LOADING_DELAY_MS
		})
	}

	pub(crate) fn back_progress_matching(
		&self,
		matches: impl FnOnce(&BackTarget) -> bool,
	) -> Option<f32> {
		self
		. back_gesture
		. as_ref()
		. filter(|gesture| matches(&gesture.target))
		. map(|gesture| gesture.visual_progress)
	}

	pub(crate) fn back_focus_dismiss_progress(&self) -> f32 {
		self
		. back_progress_matching(|target| {
			matches!(target, BackTarget::Focus | BackTarget::RemoteForm)
		})
		. unwrap_or(0.0)
	}

	pub(crate) fn cache_explorer_view(&mut self, explorer: &ExplorerSnapshot, scroll: f32) {
		if explorer.loading || explorer.error.is_some() {
			return;
		}
		let Some(location) = explorer.location.clone() else {
			return;
		};
		let entry = CachedExplorerView {
			location: location.clone(),
			explorer: explorer.clone(),
			scroll,
		};
		if let Some(index) = (
			self
			. explorer_view_cache
			. iter()
			. position(|cached| cached.location == location)
		) {
			self.explorer_view_cache.remove(index);
		}
		self.explorer_view_cache.push(entry);
		if self.explorer_view_cache.len() > MAX_CACHED_EXPLORER_VIEWS {
			self.explorer_view_cache.remove(0);
		}
	}

	pub(crate) fn prune_explorer_views(&mut self, snapshot: &AppSnapshot) {
		let exists = |location: &ExplorerLocation| {
			source_exists(&snapshot.settings, &location.source_key())
		};
		self
		. explorer_view_cache
		. retain(|cached| exists(&cached.location));
		if let Some(held) = self.held_explorer_preview.as_ref() {
			if !exists(&held.location) || self.view != MainView::Explorer {
				self.held_explorer_preview = None;
			}
		}
	}

	pub(crate) fn active_held_explorer_view(&self) -> Option<CachedExplorerView> {
		if self.view != MainView::Explorer {
			return None;
		}
		self.held_explorer_preview.clone()
	}

	fn explorer_preview_for(&self, location: Option<&ExplorerLocation>) -> CachedExplorerView {
		let Some(location) = location else {
			return CachedExplorerView {
				location: self.snapshot.explorer.location.clone().unwrap_or_else(|| {
					ExplorerLocation::Local {
						root_id: String::new(),
						relative: String::new(),
					}
				}),
				explorer: self.snapshot.explorer.clone(),
				scroll: self.explorer_scroll,
			};
		};
		if let Some(cached) = (
			self
			. explorer_view_cache
			. iter()
			. find(|cached| &cached.location == location)
		) {
			return cached.clone();
		}
		let mut explorer = self.snapshot.explorer.clone();
		explorer.location = Some(location.clone());
		if let Some(index) = (
			explorer
			. breadcrumbs
			. iter()
			. position(|crumb| crumb.location.as_ref() == Some(location))
		) {
			explorer.title = explorer.breadcrumbs[index].name.clone();
			explorer.breadcrumbs.truncate(index + 1);
		}
		explorer.entries.clear();
		explorer.loading = true;
		explorer.error = None;
		explorer.can_go_back = explorer.breadcrumbs.len() > 1;
		explorer.can_go_forward = false;
		explorer.back_location = explorer
		. breadcrumbs
		. get(explorer.breadcrumbs.len().saturating_sub(2))
		. and_then(|crumb| crumb.location.clone());
		CachedExplorerView {
			location: location.clone(),
			explorer,
			scroll: 0.0,
		}
	}
}

fn back_catch_up_progress(visual: f32, live: f32, dt: f32) -> (f32, bool) {
	let factor = 1.0 - (-dt / BACK_CATCHUP_TAU).exp();
	let next = visual + (live - visual) * factor;
	if (live - next).abs() <= BACK_CATCHUP_EPSILON {
		(live, false)
	} else {
		(next, true)
	}
}

fn back_touch_from_event(touch_x: Option<f32>, swipe_edge: i32) -> Option<BackTouch> {
	match (touch_x, swipe_edge) {
		(Some(start_x), 0) => Some(BackTouch {
			start_x,
			direction: 1.0,
		}),
		(Some(start_x), 1) => Some(BackTouch {
			start_x,
			direction: -1.0,
		}),
		_ => None,
	}
}

fn back_touch_progress(start_x: f32, direction: f32, x: f32, width: f32) -> f32 {
	let width = if width > 0.0 { width } else { 400.0 };
	let travel = (width * BACK_SWIPE_TRAVEL_FRACTION).max(120.0);
	let distance = (x - start_x) * direction;
	(distance / travel).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
	use std::time::Instant;

	use super::{
		BACK_COMMIT_MS,
		BackGesture,
		BackSettle,
		BackTarget,
		BackTouch,
		PendingBackGesture,
		back_catch_up_progress,
		back_touch_progress,
	};

	#[test]
	fn back_touch_progress_follows_both_edges_and_reverses() {
		assert_eq!(back_touch_progress(0.0, 1.0, 100.0, 400.0), 0.5);
		assert_eq!(back_touch_progress(0.0, 1.0, 250.0, 400.0), 1.0);
		assert_eq!(back_touch_progress(0.0, 1.0, 60.0, 400.0), 0.3);
		assert_eq!(back_touch_progress(400.0, -1.0, 300.0, 400.0), 0.5);
		assert_eq!(back_touch_progress(400.0, -1.0, 380.0, 400.0), 0.1);
		assert_eq!(back_touch_progress(0.0, 1.0, -20.0, 400.0), 0.0);
	}

	#[test]
	fn framework_progress_updates_touch_tracked_gesture() {
		let mut gesture = BackGesture {
			target: BackTarget::SettingsToQueue,
			progress: 0.0,
			visual_progress: 0.0,
			settle: None,
			explorer_preview: None,
			touch: Some(BackTouch {
				start_x: 0.0,
				direction: 1.0,
			}),
			catching_up: false,
			last_progress_time: Instant::now(),
		};
		assert!(gesture.apply_touch_progress(100.0, 400.0));
		assert!((gesture.progress - 0.5).abs() < 0.001);
		assert!((gesture.visual_progress - 0.5).abs() < 0.001);
		assert!(gesture.apply_framework_progress(0.37));
		assert!((gesture.progress - 0.37).abs() < 0.001);
		assert!((gesture.visual_progress - 0.37).abs() < 0.001);
		assert!(!gesture.apply_touch_progress(200.0, 400.0));
		assert!((gesture.progress - 0.37).abs() < 0.001);
		assert!(!gesture.apply_framework_progress(1.0));
		assert!((gesture.progress - 0.37).abs() < 0.001);
	}

	#[test]
	fn pending_back_progress_survives_forward_resolution() {
		let mut pending = PendingBackGesture::new(
			0.2,
			Some(BackTouch {
				start_x: 0.0,
				direction: 1.0,
			}),
		);
		assert!(pending.apply_touch_progress(100.0, 400.0));
		assert!((pending.progress - 0.5).abs() < 0.001);
		assert!(pending.apply_framework_progress(0.63));
		let gesture = pending.into_back_gesture(
			BackTarget::ExplorerToSources,
			None,
			Instant::now(),
		);
		assert_eq!(gesture.target, BackTarget::ExplorerToSources);
		assert!((gesture.progress - 0.63).abs() < 0.001);
		assert_eq!(gesture.visual_progress, 0.0);
		assert!(gesture.catching_up);
		assert!(!gesture.is_settling());
	}

	#[test]
	fn back_catch_up_eases_toward_live_progress() {
		let mut visual = 0.0;
		let mut catching_up = true;
		let mut steps = 0;
		while catching_up && steps < 60 {
			let (next, active) = back_catch_up_progress(visual, 0.6, 0.016);
			assert!(next >= visual);
			visual = next;
			catching_up = active;
			steps += 1;
		}
		assert!(!catching_up);
		assert_eq!(visual, 0.6);
		assert!(steps > 2);
		let (moving, active) = back_catch_up_progress(0.2, 0.8, 0.016);
		assert!(active);
		assert!(moving > 0.2 && moving < 0.8);
	}

	#[test]
	fn pending_back_commit_waits_for_forward_resolution() {
		let mut pending = PendingBackGesture::new(0.4, None);
		pending.commit_requested = true;
		let gesture = pending.into_back_gesture(
			BackTarget::ExplorerBack { location: None },
			None,
			Instant::now(),
		);
		assert!(gesture.is_settling());
		assert_eq!(gesture.visual_progress, 0.0);
		assert_eq!(gesture.progress, 0.0);
	}

	#[test]
	fn settling_back_gesture_ignores_progress() {
		let settle = BackSettle {
			from: 0.2,
			to: 1.0,
			started: Instant::now(),
			duration_ms: BACK_COMMIT_MS,
		};
		let mut gesture = BackGesture {
			target: BackTarget::SourcesToQueue,
			progress: 0.2,
			visual_progress: 0.2,
			settle: Some(settle),
			explorer_preview: None,
			touch: Some(BackTouch {
				start_x: 0.0,
				direction: 1.0,
			}),
			catching_up: false,
			last_progress_time: Instant::now(),
		};
		assert!(!gesture.apply_framework_progress(0.6));
		assert!(!gesture.apply_touch_progress(150.0, 400.0));
		assert_eq!(gesture.progress, 0.2);
		assert_eq!(gesture.visual_progress, 0.2);
	}
}
