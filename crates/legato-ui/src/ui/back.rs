use std::time::Instant;

use legato_engine::model::{AppSnapshot, ExplorerLocation, ExplorerSnapshot, SourceKey};

use super::{MainView, Ui};

const BACK_COMMIT_MS: f32 = 160.0;
const BACK_CANCEL_MS: f32 = 180.0;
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

#[derive(Clone, Debug)]
pub(crate) struct BackGesture {
	pub target: BackTarget,
	pub progress: f32,
	settle: Option<BackSettle>,
	pub explorer_preview: Option<CachedExplorerView>,
}

impl BackGesture {
	pub(crate) fn is_settling(&self) -> bool {
		self.settle.is_some()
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

	pub fn back_gesture_started(&mut self, progress: f32) {
		let target = self.back_target();
		self.touch_pending = None;
		self.touch_scroll = None;
		self.touch_inertia = None;
		self.active = None;
		if matches!(target, BackTarget::Exit) {
			self.back_gesture = None;
			return;
		}
		let explorer_preview = match &target {
			BackTarget::ExplorerBack { location } => {
				Some(self.explorer_preview_for(location.as_ref()))
			}
			_ => None,
		};
		self.back_gesture = Some(BackGesture {
			target,
			progress: progress.clamp(0.0, 1.0),
			settle: None,
			explorer_preview,
		});
	}

	pub fn back_gesture_progressed(&mut self, progress: f32) {
		if let Some(gesture) = self.back_gesture.as_mut() {
			if !gesture.is_settling() {
				gesture.progress = progress.clamp(0.0, 1.0);
			}
		}
	}

	pub fn back_gesture_cancelled(&mut self) {
		let Some(gesture) = self.back_gesture.as_ref() else {
			return;
		};
		if gesture.is_settling() {
			return;
		}
		if gesture.progress <= 0.001 {
			self.back_gesture = None;
			return;
		}
		let from = gesture.progress;
		if let Some(gesture) = self.back_gesture.as_mut() {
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
		let Some(gesture) = self.back_gesture.as_ref() else {
			return false;
		};
		if gesture.is_settling() {
			return true;
		}
		let from = gesture.progress;
		let duration_ms = if (1.0 - from).abs() <= 0.001 { 0.0 } else { BACK_COMMIT_MS };
		if let Some(gesture) = self.back_gesture.as_mut() {
			gesture.settle = Some(BackSettle {
				from,
				to: 1.0,
				started: Instant::now(),
				duration_ms,
			});
		}
		true
	}

	pub(crate) fn advance_back_gesture(&mut self, now: Instant) {
		let Some(gesture) = self.back_gesture.as_ref() else {
			return;
		};
		let Some(settle) = gesture.settle.as_ref() else {
			return;
		};
		let duration = (settle.duration_ms / 1000.0).max(0.001);
		let elapsed = now.saturating_duration_since(settle.started).as_secs_f32();
		let t = (elapsed / duration).clamp(0.0, 1.0);
		if t < 1.0 {
			let eased = 1.0 - (1.0 - t).powi(3);
			let progress = (settle.from + (settle.to - settle.from) * eased).clamp(0.0, 1.0);
			if let Some(gesture) = self.back_gesture.as_mut() {
				gesture.progress = progress;
			}
			return;
		}
		let commit = settle.to > 0.5;
		let Some(gesture) = self.back_gesture.take() else {
			return;
		};
		if !commit {
			return;
		}
		if matches!(gesture.target, BackTarget::ExplorerBack { .. }) {
			if let Some(preview) = gesture.explorer_preview {
				self.explorer_scroll = preview.scroll;
				self.held_explorer_preview = Some(preview);
			}
		}
		if !self.handle_back() {
			self.back_exit_requested = true;
		}
	}

	pub fn take_back_exit_requested(&mut self) -> bool {
		std::mem::take(&mut self.back_exit_requested)
	}

	pub fn back_animation_active(&self) -> bool {
		self.back_gesture.is_some()
	}

	pub(crate) fn back_progress_matching(
		&self,
		matches: impl FnOnce(&BackTarget) -> bool,
	) -> Option<f32> {
		self
		. back_gesture
		. as_ref()
		. filter(|gesture| matches(&gesture.target))
		. map(|gesture| gesture.progress)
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
		let source_exists = |location: &ExplorerLocation| match location.source_key() {
			SourceKey::Local(id) => {
				snapshot
				. settings
				. local_roots
				. iter()
				. any(|root| root.id == id)
			}
			SourceKey::WebDav(id) => {
				snapshot
				. settings
				. remotes
				. iter()
				. any(|remote| remote.id == id)
			}
			SourceKey::Saf(id) => {
				snapshot
				. settings
				. saf_roots
				. iter()
				. any(|root| root.id == id)
			}
		};
		self
		. explorer_view_cache
		. retain(|cached| source_exists(&cached.location));
		if let Some(held) = self.held_explorer_preview.as_ref() {
			if !source_exists(&held.location) || self.view != MainView::Explorer {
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
