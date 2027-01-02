use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use legato_engine::EngineHandle;
use legato_engine::model::{
	AppSnapshot,
	Command,
	ExplorerEntry,
	ExplorerEntryKind,
	ExplorerLocation,
	PlaybackStatus,
	Settings,
	SourceKey,
	Track,
};

use crate::paint::{Align, Painter, Rect};

mod back;
mod forward;
mod views;

pub(crate) use back::{BackGesture, BackTarget, CachedExplorerView, PendingBackGesture};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiMouseButton {
	Left,
	Right,
	Middle,
	Back,
	Forward,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchPhase {
	Started,
	Moved,
	Ended,
	Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiLayout {
	Desktop,
	Mobile,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiScreen {
	Queue,
	Sources,
	Explorer,
	Settings,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UiInsets {
	pub top: f32,
	pub right: f32,
	pub bottom: f32,
	pub left: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlatformRequest {
	PickSafFolder,
	PickLocalFolder,
	ReadClipboard,
	WriteClipboard(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextFieldInfo {
	pub key: &'static str,
	pub x: f32,
	pub y: f32,
	pub width: f32,
	pub height: f32,
	pub text: String,
	pub placeholder: String,
	pub selection_start: usize,
	pub selection_end: usize,
	pub secret: bool,
	pub url: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TextSelection {
	start: usize,
	end: usize,
}

impl TextSelection {
	fn collapsed(at: usize) -> Self {
		Self { start: at, end: at }
	}

	fn normalized(first: usize, second: usize, len: usize) -> Self {
		let first = clamp_index(first, len);
		let second = clamp_index(second, len);
		Self {
			start: first.min(second),
			end: first.max(second),
		}
	}
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyInput {
	Backspace,
	Delete,
	Enter,
	Escape,
	Tab,
	Space,
	Up,
	Down,
	Left,
	Right,
	Home,
	End,
	PageUp,
	PageDown,
	F1,
	F5,
	ContextMenu,
	Character(String),
}

#[derive(Clone, Debug)]
pub enum UiInput {
	PointerMoved { x: f32, y: f32 },
	PointerDown { x: f32, y: f32, button: UiMouseButton },
	PointerUp { x: f32, y: f32, button: UiMouseButton },
	PointerLeft,
	Touch { phase: TouchPhase, x: f32, y: f32 },
	Wheel { x: f32, y: f32, delta_y: f32 },
	Modifiers { ctrl: bool, shift: bool, alt: bool },
	Key { key: KeyInput, ctrl: bool, shift: bool, alt: bool, repeat: bool },
	Text(String),
	Paste(String),
	TextFieldChanged {
		key: String,
		text: String,
		selection_start: usize,
		selection_end: usize,
	},
	TextFieldSubmit {
		key: String,
	},
	SelectAll,
	DeleteSelection,
	LocalFolderPicked(String),
	FocusLost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorKind {
	Default,
	PointingHand,
	Text,
	Grabbing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MainView {
	Queue,
	Sources,
	Explorer,
	Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FocusZone {
	Main,
	Sidebar,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct HeldModifiers {
	pub ctrl: bool,
	pub shift: bool,
	pub alt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ModifierHintKind {
	CtrlTransport,
	CtrlVolume,
	ShiftSeek,
	ShiftReorder,
	AltHistory,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ModifierHintGeometry {
	pub prev_next: Option<Rect>,
	pub volume: Option<Rect>,
	pub seek: Option<Rect>,
	pub history: Option<Rect>,
	pub queue_row: Option<Rect>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SidebarItem {
	Queue,
	Local(String),
	Saf(String),
	Remote(String),
	Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingsTab {
	Folders,
	Connections,
	Audio,
	Storage,
}

impl SettingsTab {
	pub(crate) const ALL: [SettingsTab; 4] = [
		Self::Folders,
		Self::Connections,
		Self::Audio,
		Self::Storage,
	];

	pub(crate) fn label(self) -> &'static str {
		match self {
			Self::Folders => "Music folders",
			Self::Connections => "WebDAV",
			Self::Audio => "Audio",
			Self::Storage => "Storage",
		}
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Field {
	AddFolder,
	RemoteName,
	RemoteUrl,
	RemoteFolder,
	RemoteUsername,
	RemotePassword,
	CacheDir,
}

impl Field {
	pub(crate) fn key(self) -> &'static str {
		match self {
			Self::AddFolder => "add_folder",
			Self::RemoteName => "remote_name",
			Self::RemoteUrl => "remote_url",
			Self::RemoteFolder => "remote_folder",
			Self::RemoteUsername => "remote_username",
			Self::RemotePassword => "remote_password",
			Self::CacheDir => "cache_dir",
		}
	}

	pub(crate) fn from_key(key: &str) -> Option<Self> {
		match key {
			"add_folder" => Some(Self::AddFolder),
			"remote_name" => Some(Self::RemoteName),
			"remote_url" => Some(Self::RemoteUrl),
			"remote_folder" => Some(Self::RemoteFolder),
			"remote_username" => Some(Self::RemoteUsername),
			"remote_password" => Some(Self::RemotePassword),
			"cache_dir" => Some(Self::CacheDir),
			_ => None,
		}
	}
}

#[derive(Clone, Debug)]
pub(crate) struct RemoteForm {
	pub id: Option<String>,
	pub name: String,
	pub url: String,
	pub folder: String,
	pub username: String,
	pub password: String,
}

impl RemoteForm {
	pub fn new() -> Self {
		Self {
			id: None,
			name: String::new(),
			url: String::new(),
			folder: String::new(),
			username: String::new(),
			password: String::new(),
		}
	}
}

#[derive(Clone, Debug)]
pub(crate) struct ContextMenu {
	pub x: f32,
	pub y: f32,
	pub track: Track,
	pub selected: usize,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TextFieldMenu {
	pub x: f32,
	pub y: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct QueueMenu {
	pub x: f32,
	pub y: f32,
	pub queue_id: u64,
	pub selected: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClickTarget {
	Explorer(usize),
	Queue(u64),
}

#[derive(Clone, Debug)]
pub(crate) enum ActiveInteraction {
	Seek { preview_ms: u64 },
	Volume { value: f32 },
	QueueDrag { queue_id: u64, start_y: f32, target_index: Option<usize> },
	ScrollbarDrag {
		target: ScrollTarget,
		track_y: f32,
		travel: f32,
		grab_offset: f32,
		max_scroll: f32,
	},
}

#[derive(Clone, Debug)]
pub(crate) enum Action {
	ShowQueue,
	ShowSources,
	OpenLocalRoot { root_id: String },
	OpenSafRoot { root_id: String },
	OpenRemote { server_id: String },
	ShowSettings { tab: SettingsTab },
	PickSafFolder,
	BrowseLocalFolder,
	RemoveSafRoot(String),
	SidebarAddLocal,
	SidebarAddRemote,
	SettingsTab(SettingsTab),
	Back,
	Forward,
	Refresh,
	OpenFolder(ExplorerLocation),
	SelectExplorer(usize),
	ActivateExplorer(usize),
	TrackPlayNow(usize),
	TrackPlayNext(usize),
	TrackAddToQueue(usize),
	TrackMenu(usize),
	ContextPlayNow,
	ContextPlayNext,
	ContextAddToQueue,
	DismissMenu,
	TextMenuPaste,
	TextMenuSelectAll,
	TextMenuCopy,
	TextMenuCut,
	DismissTextMenu,
	SelectQueue(u64),
	QueueActivate(u64),
	QueueRemove(u64),
	QueueReveal(u64),
	ShowQueueMenu(u64),
	DismissQueueMenu,
	QueueDragStart(u64),
	Scrollbar(ScrollTarget),
	ToggleKeepAwake,
	ClearQueue,
	ConfirmClearQueue,
	DismissClearQueue,
	TransportPlayPause,
	TransportNext,
	TransportPrevious,
	ToggleShuffle,
	CycleRepeat,
	SeekBar,
	ToggleMute,
	ToggleLoudnessNormalization,
	VolumeBar,
	Focus(Field),
	AddFolderSubmit,
	RemoveLocalRoot(String),
	NewRemote,
	KoofrPreset,
	EditRemote(String),
	RemoveRemote(String),
	TestSavedRemote(String),
	RemoteTestForm,
	RemoteSaveForm,
	RemoteCancelForm,
	SelectDevice(usize),
	CacheLimit(u64),
	CacheDirApply,
	CacheDirReset,
	DismissNotice(u64),
	DismissShortcuts,
	WelcomeAddFolder,
	WelcomeConnections,
}

#[derive(Clone, Debug)]
pub(crate) struct Hotspot {
	pub id: u64,
	pub rect: Rect,
	pub action: Action,
	pub cursor: CursorKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScrollTarget {
	Sidebar,
	Sources,
	Explorer,
	Queue,
	Settings,
}

#[derive(Clone, Debug)]
pub(crate) struct ScrollArea {
	pub rect: Rect,
	pub target: ScrollTarget,
	pub max_scroll: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ScrollbarGeometry {
	pub target: ScrollTarget,
	pub track: Rect,
	pub thumb: Rect,
	pub max_scroll: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ExplorerLetterSection {
	pub label: char,
	pub start_index: usize,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct QueueGeometry {
	pub rows_top: f32,
	pub row_height: f32,
	pub len: usize,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Layout {
	pub width: f32,
	pub height: f32,
	pub sidebar: Rect,
	pub main: Rect,
	pub bottom: Rect,
	pub player: Rect,
	pub nav: Rect,
	pub mobile: bool,
}

#[derive(Clone, Debug)]
struct TouchPending {
	started: Instant,
	start: (f32, f32),
	hotspot: Option<Hotspot>,
	moved: bool,
	long_press_fired: bool,
}

#[derive(Clone, Debug)]
struct TouchScroll {
	target: ScrollTarget,
	max_scroll: f32,
	viewport_height: f32,
	start_y: f32,
	start_position: f32,
	last_position: f32,
	last_time: Instant,
	velocity: f32,
}

#[derive(Clone, Debug)]
struct ScrollInertia {
	target: ScrollTarget,
	max_scroll: f32,
	viewport_height: f32,
	velocity: f32,
	last_time: Instant,
}

#[derive(Clone, Copy, Debug)]
struct TouchTabsScroll {
	start_x: f32,
	start_scroll: f32,
}

#[derive(Clone, Copy, Debug)]
struct SettingsTabsScrollAnimation {
	from: f32,
	to: f32,
	started: Instant,
}

#[derive(Clone, Debug)]
struct TouchScrollbarPending {
	target: ScrollTarget,
	start: (f32, f32),
	hotspot: Option<Hotspot>,
}

#[derive(Clone, Copy, Debug)]
struct AutoScrollState {
	target: ScrollTarget,
	origin: (f32, f32),
	pointer: (f32, f32),
	max_scroll: f32,
	last_time: Instant,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct OverscrollState {
	target: Option<ScrollTarget>,
	offset: f32,
	velocity: f32,
	limit: f32,
	return_at: Option<Instant>,
	last_time: Option<Instant>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct OverscrollRow {
	pub offset_y: f32,
	pub extra_height: f32,
}

#[derive(Clone, Debug, PartialEq)]
struct ExplorerScrollAnchor {
	location: ExplorerLocation,
	first_index: usize,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ExplorerScrollMemory {
	anchors: HashMap<SourceKey, ExplorerScrollAnchor>,
}

impl ExplorerScrollMemory {
	fn remember(&mut self, location: &ExplorerLocation, first_index: usize) {
		self.anchors.insert(
			location.source_key(),
			ExplorerScrollAnchor {
				location: location.clone(),
				first_index,
			},
		);
	}

	fn restore_scroll(&self, location: &ExplorerLocation) -> f32 {
		self
		. anchors
		. get(&location.source_key())
		. filter(|anchor| &anchor.location == location)
		. map_or(0.0, |anchor| {
			anchor.first_index as f32 * views::EXPLORER_ROW_HEIGHT
		})
	}

	fn prune(&mut self, snapshot: &AppSnapshot) {
		self.anchors.retain(|key, _| source_exists(&snapshot.settings, key));
	}
}

fn source_exists(settings: &Settings, key: &SourceKey) -> bool {
	match key {
		SourceKey::Local(id) => settings.local_roots.iter().any(|root| &root.id == id),
		SourceKey::WebDav(id) => settings.remotes.iter().any(|remote| &remote.id == id),
		SourceKey::Saf(id) => settings.saf_roots.iter().any(|root| &root.id == id),
	}
}

fn first_visible_explorer_index(scroll: f32) -> usize {
	(scroll.max(0.0) / views::EXPLORER_ROW_HEIGHT).floor() as usize
}

fn sidebar_items(snapshot: &AppSnapshot) -> Vec<SidebarItem> {
	let mut items = vec![SidebarItem::Queue];
	items.extend(snapshot.settings.local_roots.iter().map(|root| SidebarItem::Local(root.id.clone())));
	items.extend(snapshot.settings.saf_roots.iter().map(|root| SidebarItem::Saf(root.id.clone())));
	items.extend(
		snapshot
		. settings
		. remotes
		. iter()
		. map(|remote| SidebarItem::Remote(remote.id.clone())),
	);
	items.push(SidebarItem::Settings);
	items
}

fn source_items(snapshot: &AppSnapshot) -> Vec<SidebarItem> {
	let mut items: Vec<SidebarItem> = Vec::new();
	items.extend(snapshot.settings.local_roots.iter().map(|root| SidebarItem::Local(root.id.clone())));
	items.extend(snapshot.settings.saf_roots.iter().map(|root| SidebarItem::Saf(root.id.clone())));
	items.extend(
		snapshot
		. settings
		. remotes
		. iter()
		. map(|remote| SidebarItem::Remote(remote.id.clone())),
	);
	items
}

fn active_modifier_hints(
	modifiers: HeldModifiers,
	mobile: bool,
	suppressed: bool,
	focus_zone: FocusZone,
	view: MainView,
	queue_selected: bool,
	history_available: bool,
) -> Vec<ModifierHintKind> {
	if mobile || suppressed {
		return Vec::new();
	}
	let ctrl_only = modifiers.ctrl && !modifiers.shift && !modifiers.alt;
	let shift_only = modifiers.shift && !modifiers.ctrl && !modifiers.alt;
	let alt_only = modifiers.alt && !modifiers.ctrl && !modifiers.shift;
	if ctrl_only {
		return vec![ModifierHintKind::CtrlTransport, ModifierHintKind::CtrlVolume];
	}
	if shift_only {
		let mut hints = vec![ModifierHintKind::ShiftSeek];
		if view == MainView::Queue && focus_zone == FocusZone::Main && queue_selected {
			hints.push(ModifierHintKind::ShiftReorder);
		}
		return hints;
	}
	if alt_only && view == MainView::Explorer && focus_zone == FocusZone::Main && history_available {
		return vec![ModifierHintKind::AltHistory];
	}
	Vec::new()
}

fn action_focuses_main_content(action: &Action) -> bool {
	matches!(
		action,
		Action::ShowQueue
			| Action::ShowSources
			| Action::OpenLocalRoot { .. }
			| Action::OpenSafRoot { .. }
			| Action::OpenRemote { .. }
			| Action::ShowSettings { .. }
	)
}

fn focus_zone_shortcut(
	focus_zone: FocusZone,
	key: &KeyInput,
	ctrl: bool,
	shift: bool,
	alt: bool,
) -> Option<FocusZone> {
	if ctrl || shift || alt {
		return None;
	}
	match (focus_zone, key) {
		(FocusZone::Main, KeyInput::Left) => Some(FocusZone::Sidebar),
		(FocusZone::Sidebar, KeyInput::Right) => Some(FocusZone::Main),
		_ => None,
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MainRightAction {
	None,
	SelectFallback,
	OpenItemMenu,
}

fn is_plain_right(key: &KeyInput, ctrl: bool, shift: bool, alt: bool) -> bool {
	!ctrl && !shift && !alt && matches!(key, KeyInput::Right)
}

fn menu_dismiss_key(key: &KeyInput) -> bool {
	matches!(
		key,
		KeyInput::Escape | KeyInput::Backspace | KeyInput::Left
	)
}

fn main_right_action(
	view: MainView,
	has_selection: bool,
	menu_item_selected: bool,
) -> MainRightAction {
	match view {
		MainView::Queue | MainView::Explorer | MainView::Sources => {
			if !has_selection {
				MainRightAction::SelectFallback
			} else if view != MainView::Sources && menu_item_selected {
				MainRightAction::OpenItemMenu
			} else {
				MainRightAction::None
			}
		}
		MainView::Settings => MainRightAction::None,
	}
}

fn queue_context_menu_index(
	selected: Option<usize>,
	current: Option<usize>,
	len: usize,
) -> Option<usize> {
	if len == 0 {
		return None;
	}
	Some(
		selected
		. filter(|index| *index < len)
		. or(current)
		.unwrap_or(0)
		.min(len - 1),
	)
}

fn explorer_auto_select_location(
	command: Option<&Command>,
	target_view: MainView,
	has_reveal: bool,
) -> Option<ExplorerLocation> {
	if target_view != MainView::Explorer || has_reveal {
		return None;
	}
	match command {
		Some(Command::OpenSource(location))
		| Some(Command::OpenLocation(location)) => Some(location.clone()),
		_ => None,
	}
}

fn preferred_list_selection(
	selected: Option<usize>,
	preferred: Option<usize>,
	len: usize,
) -> Option<usize> {
	if len == 0 {
		return None;
	}
	selected
	. filter(|index| *index < len)
	. or_else(|| preferred.filter(|index| *index < len))
	. or(Some(0))
}

fn list_navigation(
	current: Option<usize>,
	len: usize,
	key: &KeyInput,
	page: usize,
) -> Option<usize> {
	if len == 0 {
		return None;
	}
	let last = len - 1;
	let page = page.max(1);
	match key {
		KeyInput::Up => Some(current.map(|index| index.saturating_sub(1)).unwrap_or(last)),
		KeyInput::Down => Some(current.map(|index| (index + 1).min(last)).unwrap_or(0)),
		KeyInput::PageUp => {
			Some(current.map(|index| index.saturating_sub(page)).unwrap_or(last))
		}
		KeyInput::PageDown => {
			Some(current.map(|index| (index + page).min(last)).unwrap_or(0))
		}
		KeyInput::Home => Some(0),
		KeyInput::End => Some(last),
		_ => current,
	}
}

pub struct Ui {
	pub(crate) engine: EngineHandle,
	pub(crate) snapshot: Arc<AppSnapshot>,
	pub(crate) painter: Painter,
	pub(crate) scale_factor: f64,
	pub(crate) view: MainView,
	pub(crate) settings_tab: SettingsTab,
	pub(crate) layout: Layout,

	pub(crate) pointer: (f32, f32),
	pub(crate) pointer_inside: bool,
	pub(crate) hovered_id: Option<u64>,
	pub(crate) hover_started: Instant,
	pub(crate) hotspots: Vec<Hotspot>,
	pub(crate) tooltip_targets: Vec<TooltipTarget>,
	pub(crate) scroll_areas: Vec<ScrollArea>,
	pub(crate) scrollbars: Vec<ScrollbarGeometry>,
	scrollbar_growth: f32,
	scrollbar_growth_target: Option<ScrollTarget>,
	scrollbar_last_time: Instant,
	scrollbar_animating: bool,
	scrollbar_index_progress: f32,
	scrollbar_index_active: bool,
	scrollbar_index_last_time: Instant,
	pub(crate) next_hotspot_id: u64,
	pub(crate) active: Option<ActiveInteraction>,
	pub(crate) last_click: Option<(Instant, (f32, f32), ClickTarget)>,
	pub(crate) layout_mode: UiLayout,
	pub(crate) insets: UiInsets,
	pub(crate) platform_requests: Vec<PlatformRequest>,
	pub(crate) keep_awake_supported: bool,
	pub(crate) keep_awake: bool,
	pub(crate) text_fields: Vec<TextFieldInfo>,
	pub(crate) text_selections: HashMap<Field, TextSelection>,
	pub(crate) text_field_leading: HashMap<Field, usize>,
	pub(crate) text_activation: u64,
	pub(crate) text_menu: Option<TextFieldMenu>,
	touch_pending: Option<TouchPending>,
	touch_scroll: Option<TouchScroll>,
	touch_tabs: Option<TouchTabsScroll>,
	touch_scrollbar: Option<TouchScrollbarPending>,
	touch_inertia: Option<ScrollInertia>,
	autoscroll: Option<AutoScrollState>,

	pub(crate) sidebar_scroll: f32,
	pub(crate) sources_scroll: f32,
	pub(crate) explorer_scroll: f32,
	pub(crate) explorer_scroll_memory: ExplorerScrollMemory,
	pub(crate) queue_scroll: f32,
	pub(crate) settings_scroll: f32,
	pub(crate) settings_tabs_scroll: f32,
	pub(crate) settings_tabs_revealed: Option<SettingsTab>,
	pub(crate) settings_tabs_viewport: Rect,
	pub(crate) settings_tabs_max_scroll: f32,
	settings_tabs_animation: Option<SettingsTabsScrollAnimation>,
	overscroll: OverscrollState,

	pub(crate) focus_zone: FocusZone,
	pub(crate) modifiers: HeldModifiers,
	pub(crate) hint_geometry: ModifierHintGeometry,
	pub(crate) sidebar_selected: Option<SidebarItem>,
	pub(crate) sources_selected: Option<SidebarItem>,
	pub(crate) sidebar_item_rects: Vec<(SidebarItem, Rect)>,
	pub(crate) sidebar_viewport: Rect,
	pub(crate) sidebar_max_scroll: f32,
	pub(crate) sources_item_rects: Vec<(SidebarItem, Rect)>,
	pub(crate) sources_viewport: Rect,
	pub(crate) sources_max_scroll: f32,
	pub(crate) explorer_location: Option<ExplorerLocation>,
	pub(crate) explorer_selected: Option<usize>,
	pub(crate) pending_explorer_reveal: Option<PendingExplorerReveal>,
	pub(crate) pending_explorer_auto_select: Option<ExplorerLocation>,
	pub(crate) explorer_list_rect: Rect,
	pub(crate) queue_selected: Option<u64>,
	pub(crate) queue_geometry: Option<QueueGeometry>,
	pub(crate) context_menu: Option<ContextMenu>,
	pub(crate) queue_menu: Option<QueueMenu>,
	pub(crate) back_gesture: Option<BackGesture>,
	pub(crate) pending_back_gesture: Option<PendingBackGesture>,
	pub(crate) forward_pending: Option<forward::PendingForward>,
	pub(crate) forward_animation: Option<forward::ForwardAnimation>,
	pub(crate) explorer_view_cache: Vec<CachedExplorerView>,
	pub(crate) held_explorer_preview: Option<CachedExplorerView>,
	pub(crate) back_exit_requested: bool,
	pub(crate) clear_queue_confirm: bool,
	pub(crate) clear_queue_confirm_confirm: bool,
	pub(crate) shortcuts_open: bool,
	pub(crate) lock_screen: bool,

	pub(crate) seek_rect: Rect,
	pub(crate) volume_rect: Rect,

	pub(crate) focused: Option<Field>,
	pub(crate) folder_input: String,
	pub(crate) cache_dir_input: String,
	pub(crate) remote_form: Option<RemoteForm>,
	pub(crate) remote_form_error: Option<String>,
	pub(crate) last_caret_toggle: Instant,
	pub(crate) snapshot_received_at: Instant,
	pub(crate) queue_feedback: QueueFeedback,
}

const DOUBLE_CLICK_TIME: Duration = Duration::from_millis(420);
const QUEUE_PULSE_DURATION: Duration = Duration::from_millis(520);
const QUEUE_TRACK_FEEDBACK_DURATION: Duration = Duration::from_millis(900);
const QUEUE_TRACK_GLOW_DURATION: Duration = Duration::from_millis(380);
const QUEUE_TRACK_CHECK_HOLD: Duration = Duration::from_millis(600);
const QUEUE_TRACK_CHECK_FADE: Duration = Duration::from_millis(300);
const OVERSCROLL_GAIN: f32 = 0.55;
const OVERSCROLL_MIN_LIMIT: f32 = 48.0;
const OVERSCROLL_MAX_LIMIT: f32 = 96.0;
const OVERSCROLL_VIEWPORT_RATIO: f32 = 0.14;
const OVERSCROLL_RETURN_DELAY_MS: u64 = 80;
const OVERSCROLL_SPRING_STIFFNESS: f32 = 240.0;
const OVERSCROLL_SPRING_DAMPING: f32 = 28.0;
const OVERSCROLL_INERTIA_TRANSFER: f32 = 0.12;
const OVERSCROLL_PAGE_PULL_RATIO: f32 = 0.22;
const SCROLLBAR_HOT_ZONE_HALF_WIDTH: f32 = 8.0;
const SCROLLBAR_HOT_ZONE_PADDING_Y: f32 = 6.0;
const SCROLLBAR_TOUCH_HOT_ZONE_HALF_WIDTH: f32 = 11.0;
const SCROLLBAR_TOUCH_HOT_ZONE_PADDING_Y: f32 = 8.0;
const AUTOSCROLL_DEAD_ZONE: f32 = 8.0;
const AUTOSCROLL_GAIN: f32 = 12.0;
const AUTOSCROLL_MAX_SPEED: f32 = 2800.0;
const EXPLORER_INDEX_OPEN_SECS: f32 = 0.26;
const EXPLORER_INDEX_CLOSE_SECS: f32 = 0.16;
const EXPLORER_INDEX_OVERSHOOT: f32 = 1.6;
const EXPLORER_RAIL_WIDTH: f32 = 16.0;
const EXPLORER_BUBBLE_RADIUS: f32 = 19.0;
const EXPLORER_BUBBLE_GAP: f32 = 7.0;
const EXPLORER_BUBBLE_FLAT_SCALE: f32 = 0.22;
const QUEUE_FEEDBACK_SETTLE_GRACE: Duration = Duration::from_millis(50);
const MAX_QUEUE_PULSES: usize = 3;
const TOOLTIP_DELAY: Duration = Duration::from_millis(420);
const TOOLTIP_SETTLE_GRACE: Duration = Duration::from_millis(80);
const TOUCH_LONG_PRESS: Duration = Duration::from_millis(550);
const TOUCH_MOVE_THRESHOLD: f32 = 8.0;
const TOUCH_INERTIA_MIN_VELOCITY: f32 = 45.0;
const SETTINGS_TABS_SCROLL_MS: f32 = 180.0;

#[derive(Clone, Debug)]
pub(crate) struct PendingExplorerReveal {
	pub location: ExplorerLocation,
	pub track_id: String,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TooltipTarget {
	pub id: u64,
	pub rect: Rect,
	pub label: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct QueueTrackFeedback {
	pub action: TrackMenuAction,
	pub glow: f32,
	pub check_alpha: f32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct QueueFeedback {
	pulses: Vec<Instant>,
	confirmed_track: Option<(String, TrackMenuAction, Instant)>,
}

impl QueueFeedback {
	pub(crate) fn record_pulse(&mut self, now: Instant) {
		self
		. pulses
		. retain(|started| now.saturating_duration_since(*started) < QUEUE_PULSE_DURATION);
		if self.pulses.len() >= MAX_QUEUE_PULSES {
			self.pulses.remove(0);
		}
		self.pulses.push(now);
	}

	pub(crate) fn record_track_feedback(
		&mut self,
		track_id: &str,
		action: TrackMenuAction,
		now: Instant,
	) {
		self.confirmed_track = Some((track_id.to_string(), action, now));
	}

	pub(crate) fn pulse_progress(&self, now: Instant) -> Vec<f32> {
		let duration = QUEUE_PULSE_DURATION.as_secs_f32();
		self
		. pulses
		. iter()
		. filter_map(|started| {
			let elapsed = now.saturating_duration_since(*started);
			(elapsed < QUEUE_PULSE_DURATION).then(|| elapsed.as_secs_f32() / duration)
		})
		. collect()
	}

	pub(crate) fn track_feedback(
		&self,
		track_id: &str,
		now: Instant,
	) -> Option<QueueTrackFeedback> {
		let (confirmed_id, action, started) = self.confirmed_track.as_ref()?;
		if confirmed_id != track_id {
			return None;
		}
		let elapsed = now.saturating_duration_since(*started);
		if elapsed >= QUEUE_TRACK_FEEDBACK_DURATION {
			return None;
		}
		let glow_elapsed = elapsed.min(QUEUE_TRACK_GLOW_DURATION).as_secs_f32();
		let glow = 1.0 - glow_elapsed / QUEUE_TRACK_GLOW_DURATION.as_secs_f32();
		let fade_elapsed = elapsed.saturating_sub(QUEUE_TRACK_CHECK_HOLD).as_secs_f32();
		let fade = (fade_elapsed / QUEUE_TRACK_CHECK_FADE.as_secs_f32()).min(1.0);
		let check_alpha = 1.0 - fade;
		Some(QueueTrackFeedback {
			action: *action,
			glow,
			check_alpha,
		})
	}

	pub(crate) fn is_active(&self, now: Instant) -> bool {
		let pulses_active = (
			self
			. pulses
			. iter()
			. any(|started| feedback_within(*started, now, QUEUE_PULSE_DURATION))
		);
		let track_active = (
			self
			. confirmed_track
			. as_ref()
			. is_some_and(|(_, _, started)| {
				feedback_within(*started, now, QUEUE_TRACK_FEEDBACK_DURATION)
			})
		);
		pulses_active || track_active
	}
}

fn feedback_within(started: Instant, now: Instant, duration: Duration) -> bool {
	now.saturating_duration_since(started) <= duration + QUEUE_FEEDBACK_SETTLE_GRACE
}

fn queue_grew(previous_len: usize, next_len: usize) -> bool {
	next_len > previous_len
}

fn tooltip_ready(started: Instant, now: Instant) -> bool {
	now.saturating_duration_since(started) >= TOOLTIP_DELAY
}

fn tooltip_pending(started: Instant, now: Instant) -> bool {
	now.saturating_duration_since(started) < TOOLTIP_DELAY + TOOLTIP_SETTLE_GRACE
}

impl Ui {
	pub fn new(
		engine: EngineHandle,
		snapshot: Arc<AppSnapshot>,
		device: &wgpu::Device,
		queue: &wgpu::Queue,
		format: wgpu::TextureFormat,
		scale_factor: f64,
	) -> Self {
		let painter = Painter::new(device, queue, format);
		let explorer_location = snapshot.explorer.location.clone();
		let start_in_sidebar = snapshot.queue.items.is_empty();
		let mut ui = Self {
			engine,
			snapshot,
			painter,
			scale_factor,
			view: MainView::Queue,
			settings_tab: SettingsTab::Folders,
			layout: Layout::default(),
			focus_zone: if start_in_sidebar {
				FocusZone::Sidebar
			} else {
				FocusZone::Main
			},
			modifiers: HeldModifiers::default(),
			hint_geometry: ModifierHintGeometry::default(),
			pointer: (-1.0, -1.0),
			pointer_inside: false,
			hovered_id: None,
			hover_started: Instant::now(),
			hotspots: Vec::new(),
			tooltip_targets: Vec::new(),
			scroll_areas: Vec::new(),
			scrollbars: Vec::new(),
			scrollbar_growth: 0.0,
			scrollbar_growth_target: None,
			scrollbar_last_time: Instant::now(),
			scrollbar_animating: false,
			scrollbar_index_progress: 0.0,
			scrollbar_index_active: false,
			scrollbar_index_last_time: Instant::now(),
			next_hotspot_id: 1,
			active: None,
			last_click: None,
			layout_mode: UiLayout::Desktop,
			insets: UiInsets::default(),
			platform_requests: Vec::new(),
			keep_awake_supported: false,
			keep_awake: false,
			text_fields: Vec::new(),
			text_selections: HashMap::new(),
			text_field_leading: HashMap::new(),
			text_activation: 0,
			text_menu: None,
			touch_pending: None,
			touch_scroll: None,
			touch_tabs: None,
			touch_scrollbar: None,
			touch_inertia: None,
			autoscroll: None,
			sidebar_scroll: 0.0,
			sources_scroll: 0.0,
			explorer_scroll: 0.0,
			explorer_scroll_memory: ExplorerScrollMemory::default(),
			queue_scroll: 0.0,
			settings_scroll: 0.0,
			settings_tabs_scroll: 0.0,
			settings_tabs_revealed: None,
			settings_tabs_viewport: Rect::default(),
			settings_tabs_max_scroll: 0.0,
			settings_tabs_animation: None,
			overscroll: OverscrollState::default(),
			sidebar_selected: None,
			sources_selected: None,
			sidebar_item_rects: Vec::new(),
			sidebar_viewport: Rect::default(),
			sidebar_max_scroll: 0.0,
			sources_item_rects: Vec::new(),
			sources_viewport: Rect::default(),
			sources_max_scroll: 0.0,
			explorer_location,
			explorer_selected: None,
			pending_explorer_reveal: None,
			pending_explorer_auto_select: None,
			explorer_list_rect: Rect::default(),
			queue_selected: None,
			queue_geometry: None,
			context_menu: None,
			queue_menu: None,
			back_gesture: None,
			pending_back_gesture: None,
			forward_pending: None,
			forward_animation: None,
			explorer_view_cache: Vec::new(),
			held_explorer_preview: None,
			back_exit_requested: false,
			clear_queue_confirm: false,
			clear_queue_confirm_confirm: false,
			shortcuts_open: false,
			lock_screen: false,
			seek_rect: Rect::default(),
			volume_rect: Rect::default(),
			focused: None,
			folder_input: String::new(),
			cache_dir_input: String::new(),
			remote_form: None,
			remote_form_error: None,
			last_caret_toggle: Instant::now(),
			snapshot_received_at: Instant::now(),
			queue_feedback: QueueFeedback::default(),
		};
		if start_in_sidebar {
			ui.ensure_sidebar_selection();
		}
		ui
	}

	pub fn set_layout(&mut self, layout_mode: UiLayout) {
		self.layout_mode = layout_mode;
	}

	pub fn set_lock_screen(&mut self, locked: bool) {
		self.lock_screen = locked;
	}

	pub fn recreate_painter(
		&mut self,
		device: &wgpu::Device,
		queue: &wgpu::Queue,
		format: wgpu::TextureFormat,
	) {
		self.painter = Painter::new(device, queue, format);
	}

	pub fn set_insets(&mut self, insets: UiInsets) -> bool {
		let changed = self.insets != insets;
		self.insets = insets;
		changed
	}

	pub fn take_platform_requests(&mut self) -> Vec<PlatformRequest> {
		std::mem::take(&mut self.platform_requests)
	}

	pub fn set_keep_awake_supported(&mut self, supported: bool) {
		self.keep_awake_supported = supported;
		if !supported {
			self.keep_awake = false;
		}
	}

	pub fn keep_awake_enabled(&self) -> bool {
		self.keep_awake_supported && self.keep_awake
	}

	pub fn scale_factor(&self) -> f64 {
		self.scale_factor
	}

	pub fn set_scale_factor(&mut self, scale_factor: f64) {
		if scale_factor > 0.0 {
			self.scale_factor = scale_factor;
		}
	}

	pub fn snapshot(&self) -> Arc<AppSnapshot> {
		self.snapshot.clone()
	}

	pub fn set_snapshot(&mut self, snapshot: Arc<AppSnapshot>) {
		let previous_queue_len = self.snapshot.queue.items.len();
		let previous_location = self.snapshot.explorer.location.clone();
		let new_location = snapshot.explorer.location.clone();
		if previous_location != new_location {
			let previous_key = previous_location.as_ref().map(ExplorerLocation::source_key);
			let new_key = new_location.as_ref().map(ExplorerLocation::source_key);
			if self.view == MainView::Explorer {
				self.remember_explorer_scroll();
				if (
					self.snapshot.explorer.location.is_some()
					&& !self.snapshot.explorer.loading
					&& self.snapshot.explorer.error.is_none()
				) {
					let explorer = self.snapshot.explorer.clone();
					self.cache_explorer_view(&explorer, self.explorer_scroll);
				}
			}
			let cached_scroll = new_location.as_ref().and_then(|location| {
				self
				. explorer_view_cache
				. iter()
				. find(|cached| &cached.location == location)
				. map(|cached| cached.scroll)
			});
			if let Some(scroll) = cached_scroll {
				self.explorer_scroll = scroll;
			} else if previous_key.is_some() && previous_key == new_key {
				if let Some(location) = &new_location {
					self.explorer_scroll_memory.remember(location, 0);
				}
				self.explorer_scroll = 0.0;
			} else {
				self.explorer_scroll = new_location.as_ref().map_or(0.0, |location| {
					self.explorer_scroll_memory.restore_scroll(location)
				});
			}
			self.explorer_location = new_location;
			self.explorer_selected = None;
			self.context_menu = None;
			self.queue_menu = None;
			self.clear_overscroll_for(ScrollTarget::Explorer);
			self.cancel_autoscroll();
		}
		self.explorer_scroll_memory.prune(&snapshot);
		self.prune_explorer_views(&snapshot);
		if let Some(held) = self.held_explorer_preview.as_ref() {
			if (
				snapshot.explorer.location.as_ref() == Some(&held.location)
				&& !snapshot.explorer.loading
			) {
				self.held_explorer_preview = None;
			}
		}
		if let Some(selected) = self.explorer_selected {
			if selected >= snapshot.explorer.entries.len() {
				self.explorer_selected = None;
			}
		}
		if let Some(selected) = self.queue_selected {
			if !snapshot.queue.items.iter().any(|entry| entry.id == selected) {
				self.queue_selected = None;
			}
		}
		if let Some(menu) = self.queue_menu {
			if !snapshot.queue.items.iter().any(|entry| entry.id == menu.queue_id) {
				self.queue_menu = None;
			}
		}
		if let Some(ActiveInteraction::QueueDrag { queue_id, .. }) = &self.active {
			if !snapshot.queue.items.iter().any(|entry| entry.id == *queue_id) {
				self.active = None;
			}
		}
		if let Some(form) = &self.remote_form {
			if let Some(id) = &form.id {
				if !snapshot.settings.remotes.iter().any(|remote| &remote.id == id) {
					self.remote_form = None;
				}
			}
		}
		self.snapshot = snapshot;
		let now = Instant::now();
		self.snapshot_received_at = now;
		if queue_grew(previous_queue_len, self.snapshot.queue.items.len()) {
			self.queue_feedback.record_pulse(now);
		}
		if previous_queue_len != self.snapshot.queue.items.len() {
			self.clear_overscroll_for(ScrollTarget::Queue);
			self.cancel_autoscroll();
		}
		if self.snapshot.explorer.loading {
			self.cancel_autoscroll_for(ScrollTarget::Explorer);
		}
		if self.clear_queue_confirm && clear_queue_prompt(&self.snapshot).is_none() {
			self.clear_queue_confirm = false;
		}
		let sidebar = sidebar_items(&self.snapshot);
		if self.sidebar_selected.as_ref().is_some_and(|item| !sidebar.contains(item)) {
			self.sidebar_selected = None;
		}
		let sources = source_items(&self.snapshot);
		if self.sources_selected.as_ref().is_some_and(|item| !sources.contains(item)) {
			self.sources_selected = None;
		}
		self.apply_pending_explorer_auto_select();
		self.update_forward_navigation();
	}

	fn apply_pending_explorer_auto_select(&mut self) {
		let Some(expected) = self.pending_explorer_auto_select.as_ref() else {
			return;
		};
		if self.snapshot.explorer.location.as_ref() != Some(expected) {
			return;
		}
		if self.snapshot.explorer.loading {
			return;
		}
		let should_select = (
			self.focus_zone == FocusZone::Main
			&& self.snapshot.explorer.error.is_none()
			&& !self.snapshot.explorer.entries.is_empty()
			&& self.explorer_selected.is_none()
		);
		self.pending_explorer_auto_select = None;
		if should_select {
			self.explorer_selected = Some(0);
			self.explorer_scroll = 0.0;
			self.clear_overscroll_for(ScrollTarget::Explorer);
		}
	}

	fn remember_explorer_scroll(&mut self) {
		if (
			self.snapshot.explorer.loading
			|| self.snapshot.explorer.error.is_some()
			|| self.snapshot.explorer.entries.is_empty()
		) {
			return;
		}
		let Some(location) = self.snapshot.explorer.location.as_ref() else {
			return;
		};
		let first_index = first_visible_explorer_index(self.explorer_scroll);
		self.explorer_scroll_memory.remember(location, first_index);
	}

	pub fn cursor(&self) -> CursorKind {
		if self.autoscroll.is_some() {
			return CursorKind::Default;
		}
		if (
			matches!(
				self.active,
				Some(
					ActiveInteraction::Seek { .. }
					| ActiveInteraction::Volume { .. }
					| ActiveInteraction::QueueDrag { .. }
					| ActiveInteraction::ScrollbarDrag { .. }
				)
			)
		) {
			return CursorKind::Grabbing;
		}
		if !self.pointer_inside {
			return CursorKind::Default;
		}
		self
		. topmost_hotspot(self.pointer.0, self.pointer.1)
		. map(|hotspot| hotspot.cursor)
		. unwrap_or(CursorKind::Default)
	}

	pub fn needs_continuous_redraw(&self) -> bool {
		self.snapshot.playback.status == PlaybackStatus::Playing
		|| self.focused.is_some()
		|| self.back_gesture.is_some()
		|| self.pending_back_gesture.is_some()
		|| self.forward_pending.is_some()
		|| self.forward_animation.is_some()
		|| self.active.is_some()
		|| self.touch_pending.is_some()
		|| self.touch_inertia.is_some()
		|| self.overscroll.target.is_some()
		|| self.scrollbar_animating
		|| self.scrollbar_index_animating()
		|| self.autoscroll.is_some()
		|| self.settings_tabs_animation.is_some()
		|| self.queue_feedback.is_active(Instant::now())
		|| self.tooltip_waiting(Instant::now())
	}

	pub fn fast_animation_active(&self) -> bool {
		self.back_animation_active()
		|| self.overscroll.target.is_some()
		|| self.scrollbar_animating
		|| self.scrollbar_index_animating()
		|| self.autoscroll.is_some()
		|| self.settings_tabs_animation.is_some()
	}

	fn scrollbar_index_animating(&self) -> bool {
		(self.scrollbar_index_active && self.scrollbar_index_progress < 1.0)
		|| (!self.scrollbar_index_active && self.scrollbar_index_progress > 0.0)
	}

	pub(crate) fn set_hovered_id(&mut self, hovered_id: Option<u64>) {
		if self.hovered_id != hovered_id {
			self.hovered_id = hovered_id;
			self.hover_started = Instant::now();
		}
	}

	pub(crate) fn tooltip_visible(&self, now: Instant) -> bool {
		tooltip_ready(self.hover_started, now)
	}

	fn tooltip_waiting(&self, now: Instant) -> bool {
		if (
			!self.pointer_inside
			|| self.active.is_some()
			|| self.context_menu.is_some()
			|| self.clear_queue_confirm
			|| self.shortcuts_open
		) {
			return false;
		}
		let Some(hovered_id) = self.hovered_id else {
			return false;
		};
		let hovering_tooltip = (
			self
			. tooltip_targets
			. iter()
			. any(|target| target.id == hovered_id)
		);
		if !hovering_tooltip {
			return false;
		}
		tooltip_pending(self.hover_started, now)
	}

	pub fn handle_input(&mut self, input: UiInput) {
		if self.back_gesture.is_some() || self.pending_back_gesture.is_some() {
			if let UiInput::Touch { phase: TouchPhase::Moved, x, .. } = &input {
				self.back_gesture_touch_moved(*x);
			}
			return;
		}
		if self.forward_transition_active() {
			return;
		}
		match input {
			UiInput::PointerMoved { x, y } => {
				self.pointer = (x, y);
				self.pointer_inside = true;
				if let Some(autoscroll) = self.autoscroll.as_mut() {
					autoscroll.pointer = (x, y);
					return;
				}
				self.update_hover();
				self.update_pointer_interactions(x, y);
			}
			UiInput::PointerDown { x, y, button } => {
				self.pointer = (x, y);
				self.pointer_inside = true;
				self.update_hover();
				self.pointer_down(x, y, button);
			}
			UiInput::PointerUp { x, y, button } => {
				self.pointer = (x, y);
				self.update_pointer_up(x, y, button);
				self.update_hover();
			}
			UiInput::PointerLeft => {
				self.pointer_inside = false;
				self.set_hovered_id(None);
			}
			UiInput::Touch { phase, x, y } => {
				self.handle_touch(phase, x, y);
			}
			UiInput::Wheel { x, y, delta_y } => {
				self.pointer = (x, y);
				self.cancel_autoscroll();
				if (
					self.context_menu.is_some()
					|| self.clear_queue_confirm
					|| self.shortcuts_open
				) {
					return;
				}
				self.handle_wheel(x, y, delta_y);
			}
			UiInput::Modifiers { ctrl, shift, alt } => {
				self.modifiers = HeldModifiers { ctrl, shift, alt };
			}
			UiInput::Key { key, ctrl, shift, alt, repeat } => {
				self.modifiers = HeldModifiers { ctrl, shift, alt };
				self.handle_key(key, ctrl, shift, alt, repeat);
			}
			UiInput::Text(text) => {
				if self.focused.is_some() {
					self.append_focused_text(&text);
				}
			}
			UiInput::Paste(text) => {
				if self.focused.is_some() {
					self.paste_focused_text(&text);
				}
			}
			UiInput::TextFieldChanged { key, text, selection_start, selection_end } => {
				self.apply_text_field_change(&key, text, selection_start, selection_end);
			}
			UiInput::TextFieldSubmit { key } => {
				if let Some(field) = Field::from_key(&key) {
					if self.focused == Some(field) {
						self.submit_field(field);
					}
				}
			}
			UiInput::SelectAll => {
				self.select_all_focused();
			}
			UiInput::DeleteSelection => {
				self.delete_focused_selection();
			}
			UiInput::LocalFolderPicked(path) => {
				self.folder_input = sanitize_single_line_text(&path);
				self.perform_action(Action::AddFolderSubmit);
			}
			UiInput::FocusLost => {
				self.focused = None;
				self.modifiers = HeldModifiers::default();
				self.cancel_autoscroll();
			}
		}
	}

	pub fn wants_text_input(&self) -> bool {
		self.focused.is_some()
	}

	pub fn focused_text_field(&self) -> Option<TextFieldInfo> {
		let focused = self.focused?;
		self
		. text_fields
		. iter()
		. find(|field| field.key == focused.key())
		. cloned()
	}

	pub fn selected_text(&self) -> Option<String> {
		let field = self.focused?;
		let value = self.focused_value(field)?;
		let selection = self.selection(field, value.len());
		Some(value[selection.start..selection.end].to_string())
	}

	fn activate_text_field(&mut self, field: Field) {
		self.focused = Some(field);
		self.text_activation = self.text_activation.wrapping_add(1);
		self.last_caret_toggle = Instant::now();
	}

	pub fn text_activation(&self) -> u64 {
		self.text_activation
	}

	fn has_text_selection(&self) -> bool {
		let Some(field) = self.focused else {
			return false;
		};
		let Some(value) = self.focused_value(field) else {
			return false;
		};
		let selection = self.selection(field, value.len());
		selection.start != selection.end
	}

	pub fn current_screen(&self) -> UiScreen {
		match self.view {
			MainView::Queue => UiScreen::Queue,
			MainView::Sources => UiScreen::Sources,
			MainView::Explorer => UiScreen::Explorer,
			MainView::Settings => UiScreen::Settings,
		}
	}

	pub fn restore_screen(&mut self, screen: UiScreen) {
		self.cancel_autoscroll();
		self.clear_overscroll();
		self.view = match screen {
			UiScreen::Queue => MainView::Queue,
			UiScreen::Sources => MainView::Sources,
			UiScreen::Explorer => MainView::Explorer,
			UiScreen::Settings => MainView::Settings,
		};
	}

	pub fn handle_back(&mut self) -> bool {
		if self.forward_transition_active() {
			return true;
		}
		let target = self.back_target();
		self.apply_back_target(target)
	}

	pub(crate) fn apply_back_target(&mut self, target: BackTarget) -> bool {
		match target {
			BackTarget::Exit => false,
			BackTarget::ClearQueueConfirm => {
				self.clear_queue_confirm = false;
				true
			}
			BackTarget::TextMenu => {
				self.text_menu = None;
				true
			}
			BackTarget::ContextMenu => {
				self.context_menu = None;
				true
			}
			BackTarget::QueueMenu => {
				self.queue_menu = None;
				true
			}
			BackTarget::RemoteForm => {
				self.remote_form = None;
				self.remote_form_error = None;
				self.focused = None;
				self.text_menu = None;
				true
			}
			BackTarget::Focus => {
				self.focused = None;
				self.text_menu = None;
				true
			}
			BackTarget::ExplorerBack { .. } => {
				self.pending_explorer_reveal = None;
				self.engine.send(Command::GoBack);
				true
			}
			BackTarget::ExplorerToSources => {
				self.show_sources();
				true
			}
			BackTarget::SourcesToQueue | BackTarget::SettingsToQueue => {
				self.show_queue();
				true
			}
		}
	}

	fn handle_touch(&mut self, phase: TouchPhase, x: f32, y: f32) {
		match phase {
			TouchPhase::Started => self.touch_started(x, y),
			TouchPhase::Moved => self.touch_moved(x, y),
			TouchPhase::Ended => self.touch_ended(x, y),
			TouchPhase::Cancelled => self.touch_cancelled(),
		}
	}

	fn touch_started(&mut self, x: f32, y: f32) {
		self.pointer = (x, y);
		self.pointer_inside = false;
		self.set_hovered_id(None);
		self.clear_touch_gestures();
		self.cancel_autoscroll();
		self.clear_overscroll();
		let hotspot = self.topmost_hotspot(x, y).cloned();
		if let Some(hotspot) = &hotspot {
			if matches!(
				hotspot.action,
				Action::SeekBar | Action::VolumeBar | Action::QueueDragStart(_)
			) {
				self.touch_pending = None;
				self.pointer_down(x, y, UiMouseButton::Left);
				return;
			}
		}
		if let Some(target) = self.scrollbar_touch_target(x, y) {
			self.touch_pending = None;
			self.touch_scrollbar = Some(TouchScrollbarPending {
				target,
				start: (x, y),
				hotspot,
			});
			return;
		}
		self.touch_pending = Some(TouchPending {
			started: Instant::now(),
			start: (x, y),
			hotspot,
			moved: false,
			long_press_fired: false,
		});
	}

	fn touch_moved(&mut self, x: f32, y: f32) {
		self.pointer = (x, y);
		self.pointer_inside = false;
		self.set_hovered_id(None);
		if self.active.is_some() {
			self.update_pointer_interactions(x, y);
			return;
		}
		if self.touch_tabs.is_some() {
			self.update_touch_tabs(x);
			return;
		}
		if self.touch_scrollbar.is_some() {
			let (start, target) = {
				let pending = self.touch_scrollbar.as_ref().unwrap();
				(pending.start, pending.target)
			};
			let distance = ((x - start.0).powi(2) + (y - start.1).powi(2)).sqrt();
			if distance > TOUCH_MOVE_THRESHOLD {
				self.touch_scrollbar = None;
				self.touch_pending = None;
				self.begin_scrollbar_drag(target, start.1);
				self.update_scrollbar_drag(y);
			}
			return;
		}
		if self.touch_scroll.is_some() {
			self.update_touch_scroll(y);
			return;
		}
		let Some(pending) = self.touch_pending.as_ref() else {
			return;
		};
		if pending.moved {
			return;
		}
		let distance = (
			(x - pending.start.0).powi(2) + (y - pending.start.1).powi(2)
		).sqrt();
		if distance <= TOUCH_MOVE_THRESHOLD {
			return;
		}
		let start = pending.start;
		if let Some(pending) = self.touch_pending.as_mut() {
			pending.moved = true;
			pending.long_press_fired = false;
		}
		let horizontal = (x - start.0).abs() > (y - start.1).abs();
		if horizontal && self.settings_tabs_draggable_at(start.0, start.1) {
			self.settings_tabs_animation = None;
			self.touch_tabs = Some(TouchTabsScroll {
				start_x: start.0,
				start_scroll: self.settings_tabs_scroll,
			});
			self.update_touch_tabs(x);
			return;
		}
		let Some(area) = self.scroll_area_at(start.0, start.1) else {
			return;
		};
		let start_position = self.scroll_position(area.target);
		let now = Instant::now();
		self.text_menu = None;
		self.queue_menu = None;
		self.touch_scroll = Some(TouchScroll {
			target: area.target,
			max_scroll: area.max_scroll,
			viewport_height: area.rect.h,
			start_y: start.1,
			start_position,
			last_position: start_position,
			last_time: now,
			velocity: 0.0,
		});
		self.update_touch_scroll(y);
	}

	fn update_touch_scroll(&mut self, y: f32) {
		let now = Instant::now();
		let Some(scroll) = self.touch_scroll.as_ref() else {
			return;
		};
		let target = scroll.target;
		let max_scroll = scroll.max_scroll;
		let viewport_height = scroll.viewport_height;
		let start_y = scroll.start_y;
		let start_position = scroll.start_position;
		let last_position = scroll.last_position;
		let last_time = scroll.last_time;
		let mut scroll_velocity = scroll.velocity;
		let raw_next = start_position + (start_y - y);
		let bounce = overscroll_supported(target) && max_scroll > 0.5;
		let (next, elastic_offset) = if bounce && raw_next < 0.0 {
			let limit = overscroll_limit(viewport_height);
			(0.0, overscroll_from_raw(-raw_next, limit))
		} else if bounce && raw_next > max_scroll {
			let limit = overscroll_limit(viewport_height);
			(max_scroll, -overscroll_from_raw(raw_next - max_scroll, limit))
		} else {
			(raw_next.clamp(0.0, max_scroll), 0.0)
		};
		let dt = now.duration_since(last_time).as_secs_f32();
		if dt > 0.001 {
			let velocity = (next - last_position) / dt;
			scroll_velocity = scroll_velocity * 0.4 + velocity * 0.6;
		}
		let old_offset = if self.overscroll.target == Some(target) {
			self.overscroll.offset
		} else {
			0.0
		};
		if elastic_offset != 0.0 {
			if self.ensure_overscroll_target(target, viewport_height) {
				let offset_velocity = (
					(elastic_offset - old_offset) / dt.max(0.001)
				).clamp(-1600.0, 1600.0);
				let velocity = self.overscroll.velocity;
				self.overscroll.offset = elastic_offset;
				self.overscroll.velocity = velocity * 0.4 + offset_velocity * 0.6;
				self.overscroll.return_at = None;
				self.overscroll.last_time = Some(now);
			}
		} else if self.overscroll.target == Some(target) {
			self.clear_overscroll();
		}
		if let Some(scroll) = self.touch_scroll.as_mut() {
			scroll.last_position = next;
			scroll.last_time = now;
			scroll.velocity = scroll_velocity;
		}
		self.set_scroll_position(target, next, max_scroll);
	}

	fn settings_tabs_draggable_at(&self, x: f32, y: f32) -> bool {
		self.view == MainView::Settings
		&& self.layout.mobile
		&& self.settings_tabs_max_scroll > 0.5
		&& self.settings_tabs_viewport.contains(x, y)
	}

	fn update_touch_tabs(&mut self, x: f32) {
		let Some(drag) = self.touch_tabs else {
			return;
		};
		let max_scroll = self.settings_tabs_max_scroll;
		self.settings_tabs_scroll = (
			drag.start_scroll + (drag.start_x - x)
		).clamp(0.0, max_scroll);
	}

	fn touch_ended(&mut self, x: f32, y: f32) {
		self.pointer = (x, y);
		self.pointer_inside = false;
		self.set_hovered_id(None);
		if self.active.is_some() {
			self.update_pointer_up(x, y, UiMouseButton::Left);
			return;
		}
		if self.touch_tabs.take().is_some() {
			self.touch_pending = None;
			return;
		}
		if let Some(pending) = self.touch_scrollbar.take() {
			self.finish_touch_tap(pending.hotspot, pending.start);
			return;
		}
		if let Some(scroll) = self.touch_scroll.take() {
			let now = Instant::now();
			if (
				self.overscroll.target == Some(scroll.target)
				&& (
					self.overscroll.offset.abs() > 0.1
					|| self.overscroll.velocity.abs() > 10.0
				)
			) {
				self.release_overscroll(now);
			} else {
				self.clear_overscroll_for(scroll.target);
				if scroll.velocity.abs() > TOUCH_INERTIA_MIN_VELOCITY {
					self.touch_inertia = Some(ScrollInertia {
						target: scroll.target,
						max_scroll: scroll.max_scroll,
						viewport_height: scroll.viewport_height,
						velocity: scroll.velocity,
						last_time: now,
					});
				}
			}
			self.touch_pending = None;
			return;
		}
		let Some(pending) = self.touch_pending.take() else {
			return;
		};
		if pending.long_press_fired || pending.moved {
			return;
		}
		self.finish_touch_tap(pending.hotspot, pending.start);
	}

	fn finish_touch_tap(&mut self, hotspot: Option<Hotspot>, start: (f32, f32)) {
		if let Some(hotspot) = hotspot {
			self.pointer = start;
			let text_field = match &hotspot.action {
				Action::Focus(field) => Some(*field),
				_ => None,
			};
			self.dispatch_touch_tap(hotspot.action);
			if let Some(field) = text_field {
				self.place_caret_from_tap(field, start.0);
			}
		} else {
			self.focused = None;
			self.text_menu = None;
			self.queue_menu = None;
			if self.context_menu.is_some() {
				self.context_menu = None;
			}
		}
	}

	fn clear_touch_gestures(&mut self) {
		self.touch_pending = None;
		self.touch_scroll = None;
		self.touch_tabs = None;
		self.touch_scrollbar = None;
		self.touch_inertia = None;
	}

	fn touch_cancelled(&mut self) {
		self.clear_touch_gestures();
		self.active = None;
		self.clear_overscroll();
		self.pointer_inside = false;
		self.set_hovered_id(None);
	}

	fn dispatch_touch_tap(&mut self, action: Action) {
		match action {
			Action::SelectExplorer(index) => {
				self.explorer_selected = Some(index);
				self.context_menu = None;
				let is_folder = (
					self
					. snapshot
					. explorer
					. entries
					. get(index)
					. is_some_and(|entry| entry.kind == ExplorerEntryKind::Folder)
				);
				if is_folder {
					self.activate_explorer(index);
				}
			}
			Action::SelectQueue(queue_id) => {
				self.queue_selected = Some(queue_id);
				self.engine.send(Command::PlayQueueItem { queue_id });
			}
			action => self.perform_action(action),
		}
	}

	fn advance_touch(&mut self, now: Instant) {
		let long_press = self.touch_pending.as_ref().and_then(|pending| {
			if (
				!pending.moved
				&& !pending.long_press_fired
				&& now.duration_since(pending.started) >= TOUCH_LONG_PRESS
			) {
				Some(pending.start)
			} else {
				None
			}
		});
		if let Some((x, y)) = long_press {
			if let Some(pending) = self.touch_pending.as_mut() {
				pending.long_press_fired = true;
			}
			let field = self.topmost_hotspot(x, y).and_then(|hotspot| match &hotspot.action {
				Action::Focus(field) => Some(*field),
				_ => None,
			});
			if let Some(field) = field {
				self.context_menu = None;
				self.activate_text_field(field);
				self.text_menu = Some(TextFieldMenu { x, y });
				self.last_click = None;
			} else {
				self.open_context_menu(x, y);
			}
		}
		let Some(mut inertia) = self.touch_inertia.take() else {
			return;
		};
		let dt = now.duration_since(inertia.last_time).as_secs_f32().max(0.001);
		inertia.last_time = now;
		let current = self.scroll_position(inertia.target);
		let raw_next = current + inertia.velocity * dt;
		let max_scroll = inertia.max_scroll;
		let bounce = overscroll_supported(inertia.target) && max_scroll > 0.5;
		let at_top = raw_next <= 0.0 && inertia.velocity < 0.0;
		let at_bottom = raw_next >= max_scroll && inertia.velocity > 0.0;
		if bounce && (at_top || at_bottom) {
			let boundary = if at_top { 0.0 } else { max_scroll };
			self.set_scroll_position(inertia.target, boundary, max_scroll);
			let transferred = -inertia.velocity * OVERSCROLL_INERTIA_TRANSFER;
			self.begin_overscroll_impulse(
				inertia.target,
				inertia.viewport_height,
				transferred,
				now,
			);
			return;
		}
		let next = raw_next.clamp(0.0, max_scroll);
		let at_boundary = (
			(next <= 0.0 && inertia.velocity < 0.0)
			|| (next >= max_scroll && inertia.velocity > 0.0)
		);
		inertia.velocity *= (-6.0 * dt).exp();
		let stop = (
			at_boundary
			|| inertia.velocity.abs() < 20.0
			|| (next - current).abs() < 0.01
		);
		if at_boundary {
			inertia.velocity = 0.0;
		}
		self.set_scroll_position(inertia.target, next, max_scroll);
		if !stop {
			self.touch_inertia = Some(inertia);
		}
	}

	fn scroll_area_at(&self, x: f32, y: f32) -> Option<ScrollArea> {
		self
		. scroll_areas
		. iter()
		. rev()
		. find(|area| area.rect.contains(x, y))
		. cloned()
	}

	fn scroll_position(&self, target: ScrollTarget) -> f32 {
		match target {
			ScrollTarget::Sidebar => self.sidebar_scroll,
			ScrollTarget::Sources => self.sources_scroll,
			ScrollTarget::Explorer => self.explorer_scroll,
			ScrollTarget::Queue => self.queue_scroll,
			ScrollTarget::Settings => self.settings_scroll,
		}
	}

	fn set_scroll_position(&mut self, target: ScrollTarget, value: f32, max_scroll: f32) {
		let value = value.clamp(0.0, max_scroll.max(0.0));
		match target {
			ScrollTarget::Sidebar => self.sidebar_scroll = value,
			ScrollTarget::Sources => self.sources_scroll = value,
			ScrollTarget::Explorer => {
				self.explorer_scroll = value;
				self.remember_explorer_scroll();
			}
			ScrollTarget::Queue => self.queue_scroll = value,
			ScrollTarget::Settings => self.settings_scroll = value,
		}
	}

	fn topmost_hotspot(&self, x: f32, y: f32) -> Option<&Hotspot> {
		self.hotspots.iter().rev().find(|hotspot| hotspot.rect.contains(x, y))
	}

	fn update_hover(&mut self) {
		let hovered = (
			self
			. topmost_hotspot(self.pointer.0, self.pointer.1)
			. map(|hotspot| hotspot.id)
		);
		self.set_hovered_id(hovered);
	}

	fn click_target(action: &Action) -> Option<ClickTarget> {
		match action {
			Action::SelectExplorer(index) => Some(ClickTarget::Explorer(*index)),
			Action::SelectQueue(queue_id) => Some(ClickTarget::Queue(*queue_id)),
			_ => None,
		}
	}

	fn alternate_action(&self, action: &Action) -> Option<Action> {
		match action {
			Action::SelectExplorer(index) => Some(Action::ActivateExplorer(*index)),
			Action::SelectQueue(queue_id) => Some(Action::QueueActivate(*queue_id)),
			_ => None,
		}
	}

	fn pointer_down(&mut self, x: f32, y: f32, button: UiMouseButton) {
		if self.autoscroll.is_some() {
			self.cancel_autoscroll();
			return;
		}
		if self.shortcuts_open {
			if button == UiMouseButton::Left {
				self.shortcuts_open = false;
			}
			return;
		}
		if self.clear_queue_confirm && button != UiMouseButton::Left {
			return;
		}
		if !self.layout.mobile {
			if self.layout.sidebar.contains(x, y) {
				self.focus_zone = FocusZone::Sidebar;
			} else if (
				self.layout.main.contains(x, y) || self.layout.bottom.contains(x, y)
			) {
				self.focus_zone = FocusZone::Main;
			}
		}
		if let Some(command) = mouse_navigation(button, self.view) {
			if (
				button == UiMouseButton::Back
				&& matches!(self.back_target(), BackTarget::ExplorerBack { .. })
			) {
				self.begin_back_commit();
				return;
			}
			if button == UiMouseButton::Forward {
				if self.snapshot.explorer.can_go_forward {
					self.begin_forward_navigation(
						Some(command),
						MainView::Explorer,
						None,
						forward::FORWARD_DIRECTION,
					);
				}
				return;
			}
			self.pending_explorer_reveal = None;
			self.engine.send(command);
			return;
		}
		if button == UiMouseButton::Right {
			self.open_context_menu(x, y);
			return;
		}
		if button == UiMouseButton::Middle {
			if (
				self.context_menu.is_none()
				&& self.queue_menu.is_none()
				&& self.text_menu.is_none()
				&& !self.clear_queue_confirm
			) {
				self.begin_autoscroll(x, y);
			}
			return;
		}
		if button != UiMouseButton::Left {
			return;
		}
		if self.active.is_some() {
			return;
		}
		let Some(hotspot) = self.topmost_hotspot(x, y).cloned() else {
			self.focused = None;
			self.text_menu = None;
			self.queue_menu = None;
			if self.context_menu.is_some() {
				self.context_menu = None;
			}
			return;
		};
		if let Action::SeekBar = hotspot.action {
			let duration = self.snapshot.playback.duration_ms;
			if duration > 0 {
				let preview = self.seek_position_for_x(x, duration);
				self.active = Some(ActiveInteraction::Seek { preview_ms: preview });
				self.last_click = None;
			}
			return;
		}
		if let Action::VolumeBar = hotspot.action {
			let value = self.volume_for_x(x);
			self.active = Some(ActiveInteraction::Volume { value });
			self.engine.send(Command::SetVolume { volume: value });
			self.last_click = None;
			return;
		}
		if let Action::QueueDragStart(queue_id) = hotspot.action {
			self.clear_overscroll();
			self.active = Some(ActiveInteraction::QueueDrag {
				queue_id,
				start_y: y,
				target_index: None,
			});
			self.last_click = None;
			return;
		}
		if let Action::Scrollbar(target) = hotspot.action {
			self.begin_scrollbar_drag(target, y);
			return;
		}
		if !matches!(hotspot.action, Action::Focus(_)) {
			if self.focused.is_some() {
				self.focused = None;
			}
		}
		if let Some(alternate) = self.alternate_action(&hotspot.action) {
			let now = Instant::now();
			let target = Self::click_target(&hotspot.action);
			let is_double = (
				self
				. last_click
				. as_ref()
				. is_some_and(|(time, position, previous)| {
					Some(*previous) == target
					&& now.duration_since(*time) <= DOUBLE_CLICK_TIME
					&& (position.0 - x).abs() < 6.0
					&& (position.1 - y).abs() < 6.0
				})
			);
			if is_double {
				self.last_click = None;
				self.perform_action(alternate);
				return;
			}
			if let Some(target) = target {
				self.last_click = Some((now, (x, y), target));
			}
		} else {
			self.last_click = None;
		}
		let text_field = match &hotspot.action {
			Action::Focus(field) => Some(*field),
			_ => None,
		};
		self.perform_action(hotspot.action);
		if let Some(field) = text_field {
			self.place_caret_from_tap(field, x);
		}
	}

	fn update_pointer_interactions(&mut self, x: f32, y: f32) {
		match self.active.clone() {
			Some(ActiveInteraction::Seek { .. }) => {
				let duration = self.snapshot.playback.duration_ms;
				if duration > 0 {
					let preview = self.seek_position_for_x(x, duration);
					self.active = Some(ActiveInteraction::Seek { preview_ms: preview });
				}
			}
			Some(ActiveInteraction::Volume { .. }) => {
				let value = self.volume_for_x(x);
				self.active = Some(ActiveInteraction::Volume { value });
				self.engine.send(Command::SetVolume { volume: value });
			}
			Some(ActiveInteraction::QueueDrag { queue_id, start_y, target_index }) => {
				let target = if (y - start_y).abs() > 3.0 {
					self.queue_drop_index(y)
				} else {
					target_index
				};
				self.active = Some(ActiveInteraction::QueueDrag {
					queue_id,
					start_y,
					target_index: target,
				});
			}
			Some(ActiveInteraction::ScrollbarDrag { .. }) => {
				self.update_scrollbar_drag(y);
			}
			None => {}
		}
	}

	fn update_pointer_up(&mut self, _x: f32, y: f32, button: UiMouseButton) {
		if button != UiMouseButton::Left {
			return;
		}
		match self.active.take() {
			Some(ActiveInteraction::Seek { preview_ms }) => {
				if (
					self.snapshot.queue.current().is_some()
					&& self.snapshot.playback.duration_ms > 0
				) {
					self.engine.send(Command::Seek { position_ms: preview_ms });
				}
			}
			Some(ActiveInteraction::Volume { .. }) => {}
			Some(ActiveInteraction::QueueDrag { queue_id, target_index, .. }) => {
				let fallback = self.queue_drop_index(y);
				let target = target_index.or(fallback);
				if let Some(target_index) = target {
					let current_index = (
						self
						. snapshot
						. queue
						. items
						. iter()
						. position(|entry| entry.id == queue_id)
					);
					if current_index.is_some_and(|index| index != target_index) {
						self.engine.send(
							Command::MoveQueueItem { queue_id, to_index: target_index },
						);
					}
				}
			}
			Some(ActiveInteraction::ScrollbarDrag { .. }) => {}
			None => {}
		}
	}

	fn scrollbar_for_target(&self, target: ScrollTarget) -> Option<ScrollbarGeometry> {
		self
		. scrollbars
		. iter()
		. rev()
		. find(|scrollbar| scrollbar.target == target)
		. copied()
	}

	fn scrollbar_touch_target(&self, x: f32, y: f32) -> Option<ScrollTarget> {
		self
		. scrollbars
		. iter()
		. rev()
		. find(|scrollbar| {
			scrollbar_touch_hit_rect(scrollbar.track).contains(x, y)
		})
		. map(|scrollbar| scrollbar.target)
	}

	fn advance_scrollbar_growth(&mut self, now: Instant) {
		let dt = now.duration_since(self.scrollbar_last_time).as_secs_f32().clamp(0.0, 0.05);
		self.scrollbar_last_time = now;
		let dragging = match &self.active {
			Some(ActiveInteraction::ScrollbarDrag { target, .. }) => Some(*target),
			_ => None,
		};
		let hovered = if (
			dragging.is_none()
			&& self.layout_mode == UiLayout::Desktop
			&& !self.layout.mobile
			&& self.pointer_inside
		) {
			self
			. scrollbars
			. iter()
			. rev()
			. find(|scrollbar| {
				scrollbar_hit_rect(scrollbar.track).contains(self.pointer.0, self.pointer.1)
			})
			. map(|scrollbar| scrollbar.target)
		} else {
			None
		};
		self.scrollbar_animating = false;
		let pending_touch = self.touch_scrollbar.as_ref().map(|pending| pending.target);
		let autoscroll = self.autoscroll.map(|autoscroll| autoscroll.target);
		if let Some(target) = dragging.or(pending_touch).or(autoscroll).or(hovered) {
			if self.scrollbar_growth_target != Some(target) {
				self.scrollbar_growth_target = Some(target);
				self.scrollbar_growth = 0.0;
			}
			if self.scrollbar_growth < 1.0 {
				self.scrollbar_growth = (self.scrollbar_growth + dt / 0.10).min(1.0);
				self.scrollbar_animating = self.scrollbar_growth < 1.0;
			}
		} else if self.scrollbar_growth_target.is_some() && self.scrollbar_growth > 0.0 {
			self.scrollbar_growth = (self.scrollbar_growth - dt / 0.14).max(0.0);
			if self.scrollbar_growth <= 0.0 {
				self.scrollbar_growth_target = None;
			} else {
				self.scrollbar_animating = true;
			}
		}
	}

	fn animate_settings_tabs_scroll_to(&mut self, target: f32) {
		let target = target.clamp(0.0, self.settings_tabs_max_scroll);
		if (target - self.settings_tabs_scroll).abs() <= 0.5 {
			self.settings_tabs_scroll = target;
			self.settings_tabs_animation = None;
			return;
		}
		self.settings_tabs_animation = Some(SettingsTabsScrollAnimation {
			from: self.settings_tabs_scroll,
			to: target,
			started: Instant::now(),
		});
	}

	fn advance_settings_tabs_scroll(&mut self, now: Instant) {
		let Some(animation) = self.settings_tabs_animation else {
			return;
		};
		let elapsed_ms = (
			now.saturating_duration_since(animation.started).as_secs_f32() * 1000.0
		);
		let progress = (elapsed_ms / SETTINGS_TABS_SCROLL_MS).clamp(0.0, 1.0);
		self.settings_tabs_scroll = (
			settings_tabs_animation_scroll(animation.from, animation.to, progress)
		);
		if progress >= 1.0 {
			self.settings_tabs_scroll = animation.to;
			self.settings_tabs_animation = None;
		}
	}

	fn advance_explorer_index(&mut self, now: Instant) {
		let active = (
			self.autoscroll.is_some_and(|autoscroll| autoscroll.target == ScrollTarget::Explorer)
			|| matches!(
				&self.active,
				Some(ActiveInteraction::ScrollbarDrag { target, .. })
					if *target == ScrollTarget::Explorer
			)
		);
		if active && !self.scrollbar_index_active {
			self.scrollbar_index_active = true;
			self.scrollbar_index_last_time = now;
			return;
		}
		let dt = (
			now.duration_since(self.scrollbar_index_last_time)
			. as_secs_f32()
			. clamp(0.0, 0.05)
		);
		self.scrollbar_index_last_time = now;
		if active {
			self.scrollbar_index_progress = (
				self.scrollbar_index_progress + dt / EXPLORER_INDEX_OPEN_SECS
			).min(1.0);
		} else {
			self.scrollbar_index_active = false;
			self.scrollbar_index_progress = (
				self.scrollbar_index_progress - dt / EXPLORER_INDEX_CLOSE_SECS
			).max(0.0);
		}
	}

	fn begin_scrollbar_drag(&mut self, target: ScrollTarget, y: f32) {
		self.cancel_autoscroll();
		let Some(scrollbar) = self.scrollbar_for_target(target) else {
			return;
		};
		let thumb_height = scrollbar.thumb.h;
		let travel = (scrollbar.track.h - thumb_height).max(0.0);
		if travel <= 0.0 || scrollbar.max_scroll <= 0.5 {
			return;
		}
		let grab_offset = if (
			y >= scrollbar.thumb.y && y <= scrollbar.thumb.bottom()
		) {
			(y - scrollbar.thumb.y).clamp(0.0, thumb_height)
		} else {
			thumb_height * 0.5
		};
		self.clear_overscroll();
		self.clear_touch_gestures();
		self.active = Some(ActiveInteraction::ScrollbarDrag {
			target,
			track_y: scrollbar.track.y,
			travel,
			grab_offset,
			max_scroll: scrollbar.max_scroll,
		});
		self.update_scrollbar_drag(y);
		self.last_click = None;
	}

	fn update_scrollbar_drag(&mut self, y: f32) {
		let Some(ActiveInteraction::ScrollbarDrag {
			target,
			track_y,
			travel,
			grab_offset,
			max_scroll,
		}) = self.active.clone() else {
			return;
		};
		let scroll = scrollbar_scroll_from_drag(y, track_y, travel, grab_offset, max_scroll);
		self.set_scroll_position(target, scroll, max_scroll);
	}

	fn cancel_autoscroll(&mut self) {
		self.autoscroll = None;
	}

	fn cancel_autoscroll_for(&mut self, target: ScrollTarget) {
		if self.autoscroll.is_some_and(|autoscroll| autoscroll.target == target) {
			self.autoscroll = None;
		}
	}

	fn begin_autoscroll(&mut self, x: f32, y: f32) {
		let Some(area) = self.scroll_area_at(x, y) else {
			return;
		};
		if !matches!(area.target, ScrollTarget::Explorer | ScrollTarget::Queue) {
			return;
		}
		if area.max_scroll <= 0.5 {
			return;
		}
		self.clear_overscroll();
		self.clear_touch_gestures();
		self.active = None;
		self.text_menu = None;
		self.queue_menu = None;
		self.context_menu = None;
		self.focused = None;
		self.autoscroll = Some(AutoScrollState {
			target: area.target,
			origin: (x, y),
			pointer: (x, y),
			max_scroll: area.max_scroll,
			last_time: Instant::now(),
		});
	}

	fn advance_autoscroll(&mut self, now: Instant) {
		let Some(autoscroll) = self.autoscroll else {
			return;
		};
		let dt = (
			now.duration_since(autoscroll.last_time)
			. as_secs_f32()
			. clamp(0.0, 0.05)
		);
		if let Some(autoscroll) = self.autoscroll.as_mut() {
			autoscroll.last_time = now;
		}
		let max_scroll = (
			self
			. scroll_area_for_target(autoscroll.target)
			. map_or(autoscroll.max_scroll, |area| area.max_scroll)
		);
		if let Some(current) = self.autoscroll.as_mut() {
			current.max_scroll = max_scroll;
		}
		let velocity = autoscroll_velocity(autoscroll.pointer.1, autoscroll.origin.1);
		if velocity.abs() < 0.01 || dt <= 0.0 {
			return;
		}
		let current = self.scroll_position(autoscroll.target);
		let next = autoscroll_scroll_position(current, velocity, dt, max_scroll);
		if (next - current).abs() > 0.001 {
			self.set_scroll_position(autoscroll.target, next, max_scroll);
		}
	}

	fn seek_position_for_x(&self, x: f32, duration: u64) -> u64 {
		if self.seek_rect.w <= 0.0 {
			return 0;
		}
		let ratio = ((x - self.seek_rect.x) / self.seek_rect.w).clamp(0.0, 1.0);
		((ratio as f64 * duration as f64).round() as u64).min(duration)
	}

	fn volume_for_x(&self, x: f32) -> f32 {
		if self.volume_rect.w <= 0.0 {
			return self.snapshot.playback.volume;
		}
		((x - self.volume_rect.x) / self.volume_rect.w).clamp(0.0, 1.0)
	}

	fn queue_drop_index(&self, y: f32) -> Option<usize> {
		let geometry = self.queue_geometry?;
		if geometry.len == 0 || geometry.row_height <= 0.0 {
			return None;
		}
		let relative = y - geometry.rows_top + self.queue_scroll + geometry.row_height * 0.5;
		let index = (relative / geometry.row_height).floor() as i64;
		Some(index.clamp(0, geometry.len as i64 - 1) as usize)
	}

	fn open_context_menu(&mut self, x: f32, y: f32) {
		let Some(hotspot) = self.topmost_hotspot(x, y).cloned() else {
			self.context_menu = None;
			self.queue_menu = None;
			return;
		};
		match hotspot.action {
			Action::SelectExplorer(index) | Action::TrackMenu(index) => {
				let Some(track) = (
					self
					. snapshot
					. explorer
					. entries
					. get(index)
					. and_then(|entry| entry.track.clone())
				) else {
					self.context_menu = None;
					return;
				};
				self.explorer_selected = Some(index);
				self.context_menu = Some(ContextMenu { x, y, track, selected: 0 });
				self.queue_menu = None;
				self.last_click = None;
			}
			Action::SelectQueue(queue_id) | Action::ShowQueueMenu(queue_id) => {
				if self.snapshot.queue.items.iter().any(|entry| entry.id == queue_id) {
					self.queue_selected = Some(queue_id);
					self.context_menu = None;
					self.text_menu = None;
					self.queue_menu = Some(QueueMenu { x, y, queue_id, selected: 0 });
					self.last_click = None;
				} else {
					self.queue_menu = None;
				}
			}
			_ => {
				self.context_menu = None;
				self.queue_menu = None;
			}
		}
	}

	fn scroll_area_for_target(&self, target: ScrollTarget) -> Option<ScrollArea> {
		self
		. scroll_areas
		. iter()
		. rev()
		. find(|area| area.target == target)
		. cloned()
	}

	fn clear_overscroll(&mut self) {
		self.overscroll = OverscrollState::default();
	}

	fn clear_overscroll_for(&mut self, target: ScrollTarget) {
		if self.overscroll.target == Some(target) {
			self.clear_overscroll();
		}
	}

	pub(crate) fn overscroll_margin(&self, target: ScrollTarget, max_stretch: f32) -> f32 {
		if self.overscroll.target == Some(target) {
			self.overscroll.limit * 1.5 + max_stretch
		} else {
			0.0
		}
	}

	pub(crate) fn overscroll_deform_row(
		&self,
		target: ScrollTarget,
		viewport: Rect,
		row: Rect,
		max_stretch: f32,
	) -> Rect {
		if self.overscroll.target != Some(target) {
			return row;
		}
		let deform = overscroll_row(
			self.overscroll.offset,
			self.overscroll.limit,
			viewport,
			row.y + row.h * 0.5,
			max_stretch,
		);
		apply_overscroll_row(row, deform)
	}

	fn ensure_overscroll_target(&mut self, target: ScrollTarget, viewport_height: f32) -> bool {
		if !overscroll_supported(target) {
			return false;
		}
		let limit = overscroll_limit(viewport_height);
		if limit <= 0.0 {
			return false;
		}
		if self.overscroll.target == Some(target) {
			if (self.overscroll.limit - limit).abs() > 0.01 {
				let ratio = if self.overscroll.limit > 0.0 {
					limit / self.overscroll.limit
				} else {
					1.0
				};
				self.overscroll.offset *= ratio;
				self.overscroll.velocity *= ratio;
				self.overscroll.limit = limit;
			}
		} else {
			self.overscroll = OverscrollState {
				target: Some(target),
				limit,
				..OverscrollState::default()
			};
		}
		true
	}

	fn add_overscroll_pull(
		&mut self,
		target: ScrollTarget,
		viewport_height: f32,
		raw_delta: f32,
		now: Instant,
	) {
		if raw_delta == 0.0 || !self.ensure_overscroll_target(target, viewport_height) {
			return;
		}
		let limit = self.overscroll.limit;
		let raw = overscroll_raw(self.overscroll.offset, limit) + raw_delta;
		self.overscroll.offset = overscroll_from_raw(raw, limit);
		self.overscroll.velocity = 0.0;
		self.overscroll.return_at = Some(
			now + Duration::from_millis(OVERSCROLL_RETURN_DELAY_MS),
		);
		self.overscroll.last_time = Some(now);
	}

	fn begin_overscroll_impulse(
		&mut self,
		target: ScrollTarget,
		viewport_height: f32,
		velocity: f32,
		now: Instant,
	) {
		if velocity == 0.0 || !self.ensure_overscroll_target(target, viewport_height) {
			return;
		}
		self.overscroll.offset = 0.0;
		self.overscroll.velocity = velocity;
		self.overscroll.return_at = Some(now);
		self.overscroll.last_time = Some(now);
	}

	fn release_overscroll(&mut self, now: Instant) {
		if self.overscroll.target.is_none() {
			return;
		}
		if self.overscroll.offset.abs() < 0.1 && self.overscroll.velocity.abs() < 10.0 {
			self.clear_overscroll();
			return;
		}
		self.overscroll.return_at = Some(now);
		self.overscroll.last_time = Some(now);
	}

	fn advance_overscroll(&mut self, now: Instant) {
		let Some(return_at) = self.overscroll.return_at else {
			return;
		};
		if self.overscroll.target.is_none() || now < return_at {
			return;
		}
		let start = self.overscroll.last_time.map_or(return_at, |last| last.max(return_at));
		if now <= start {
			self.overscroll.last_time = Some(now);
			return;
		}
		let elapsed = now.duration_since(start).as_secs_f32().min(0.05);
		self.overscroll.last_time = Some(now);
		let mut offset = self.overscroll.offset;
		let mut velocity = self.overscroll.velocity;
		let steps = ((elapsed / 0.008).ceil() as usize).clamp(1, 8);
		let dt = elapsed / steps as f32;
		for _ in 0..steps {
			let (next_offset, next_velocity) = overscroll_spring_step(offset, velocity, dt);
			offset = next_offset;
			velocity = next_velocity;
		}
		if offset.abs() < 0.35 && velocity.abs() < 6.0 {
			self.clear_overscroll();
			return;
		}
		self.overscroll.offset = offset;
		self.overscroll.velocity = velocity;
	}

	fn handle_wheel(&mut self, x: f32, y: f32, delta_y: f32) {
		if self.settings_tabs_draggable_at(x, y) {
			let delta = -delta_y * 54.0;
			if delta == 0.0 {
				return;
			}
			self.settings_tabs_animation = None;
			self.settings_tabs_scroll = (
				self.settings_tabs_scroll + delta
			).clamp(0.0, self.settings_tabs_max_scroll);
			return;
		}
		let Some(area) = self.scroll_area_at(x, y) else {
			return;
		};
		let delta = -delta_y * 54.0;
		if delta == 0.0 {
			return;
		}
		let now = Instant::now();
		let target = area.target;
		let max_scroll = area.max_scroll;
		let viewport_height = area.rect.h;
		let bounce = overscroll_supported(target) && max_scroll > 0.5;
		if !bounce {
			let current = self.scroll_position(target);
			self.set_scroll_position(target, current + delta, max_scroll);
			return;
		}
		if self.overscroll.target == Some(target) && self.overscroll.offset != 0.0 {
			self.ensure_overscroll_target(target, viewport_height);
			let limit = self.overscroll.limit;
			let raw = overscroll_raw(self.overscroll.offset, limit);
			let next_raw = raw - delta;
			if next_raw == 0.0 {
				self.clear_overscroll();
				return;
			}
			if next_raw.signum() == raw.signum() {
				self.overscroll.offset = overscroll_from_raw(next_raw, limit);
				self.overscroll.velocity = 0.0;
				self.overscroll.return_at = Some(
					now + Duration::from_millis(OVERSCROLL_RETURN_DELAY_MS),
				);
				self.overscroll.last_time = Some(now);
				return;
			}
			self.clear_overscroll();
		}
		let current = self.scroll_position(target);
		let unscrolled = current + delta;
		if unscrolled < 0.0 {
			self.set_scroll_position(target, 0.0, max_scroll);
			self.add_overscroll_pull(target, viewport_height, -unscrolled, now);
		} else if unscrolled > max_scroll {
			self.set_scroll_position(target, max_scroll, max_scroll);
			self.add_overscroll_pull(
				target,
				viewport_height,
				-(unscrolled - max_scroll),
				now,
			);
		} else {
			self.clear_overscroll();
			self.set_scroll_position(target, unscrolled, max_scroll);
		}
	}

	fn focused_value(&self, field: Field) -> Option<&str> {
		match field {
			Field::AddFolder => Some(&self.folder_input),
			Field::CacheDir => Some(&self.cache_dir_input),
			Field::RemoteName => self.remote_form.as_ref().map(|form| form.name.as_str()),
			Field::RemoteUrl => self.remote_form.as_ref().map(|form| form.url.as_str()),
			Field::RemoteFolder => self.remote_form.as_ref().map(|form| form.folder.as_str()),
			Field::RemoteUsername => self.remote_form.as_ref().map(|form| form.username.as_str()),
			Field::RemotePassword => self.remote_form.as_ref().map(|form| form.password.as_str()),
		}
	}

	fn focused_value_mut(&mut self, field: Field) -> Option<&mut String> {
		match field {
			Field::AddFolder => Some(&mut self.folder_input),
			Field::CacheDir => Some(&mut self.cache_dir_input),
			Field::RemoteName => self.remote_form.as_mut().map(|form| &mut form.name),
			Field::RemoteUrl => self.remote_form.as_mut().map(|form| &mut form.url),
			Field::RemoteFolder => self.remote_form.as_mut().map(|form| &mut form.folder),
			Field::RemoteUsername => self.remote_form.as_mut().map(|form| &mut form.username),
			Field::RemotePassword => self.remote_form.as_mut().map(|form| &mut form.password),
		}
	}

	fn selection(&self, field: Field, len: usize) -> TextSelection {
		let selection = (
			self
			. text_selections
			. get(&field)
			. copied()
			. unwrap_or_else(|| TextSelection::collapsed(len))
		);
		TextSelection::normalized(selection.start, selection.end, len)
	}

	fn set_selection(&mut self, field: Field, selection: TextSelection, len: usize) {
		let selection = TextSelection::normalized(selection.start, selection.end, len);
		self.text_selections.insert(field, selection);
		self.last_caret_toggle = Instant::now();
	}

	fn clear_field_error(&mut self, field: Field) {
		if matches!(field, Field::RemoteUrl | Field::RemoteFolder) {
			self.remote_form_error = None;
		}
	}

	fn apply_text_field_change(
		&mut self,
		key: &str,
		text: String,
		selection_start: usize,
		selection_end: usize,
	) {
		let Some(field) = Field::from_key(key) else {
			return;
		};
		if self.focused != Some(field) {
			return;
		}
		let filtered = sanitize_single_line_text(&text);
		let len = filtered.len();
		let start = clamp_index(utf16_to_byte(&filtered, selection_start), len);
		let end = clamp_index(utf16_to_byte(&filtered, selection_end), len);
		if let Some(value) = self.focused_value_mut(field) {
			*value = filtered;
		}
		self.set_selection(field, TextSelection { start, end }, len);
		self.clear_field_error(field);
	}

	fn replace_focused_text(&mut self, text: &str) {
		let Some(field) = self.focused else {
			return;
		};
		let len = (
			self
			. focused_value(field)
			. map(str::len)
			. unwrap_or(0)
		);
		let selection = self.selection(field, len);
		let filtered = sanitize_single_line_text(text);
		if let Some(value) = self.focused_value_mut(field) {
			value.replace_range(selection.start..selection.end, &filtered);
		}
		let caret = selection.start + filtered.len();
		self.set_selection(field, TextSelection::collapsed(caret), caret);
		self.clear_field_error(field);
	}

	fn delete_focused_text(&mut self, backwards: bool) {
		let Some(field) = self.focused else {
			return;
		};
		let value = (
			self
			. focused_value(field)
			. map(str::to_string)
			. unwrap_or_default()
		);
		let selection = self.selection(field, value.len());
		let (start, end) = if selection.start != selection.end {
			(selection.start, selection.end)
		} else if backwards {
			(prev_char_boundary(&value, selection.end), selection.end)
		} else {
			(selection.end, next_char_boundary(&value, selection.end))
		};
		if start == end {
			return;
		}
		if let Some(value) = self.focused_value_mut(field) {
			value.replace_range(start..end, "");
		}
		self.set_selection(field, TextSelection::collapsed(start), start);
		self.clear_field_error(field);
	}

	fn move_focused_caret(&mut self, key: KeyInput, extend: bool) {
		let Some(field) = self.focused else {
			return;
		};
		let value = (
			self
			. focused_value(field)
			. map(str::to_string)
			. unwrap_or_default()
		);
		let selection = self.selection(field, value.len());
		let target = match key {
			KeyInput::Left => prev_char_boundary(&value, selection.end),
			KeyInput::Right => next_char_boundary(&value, selection.end),
			KeyInput::Home => 0,
			KeyInput::End => value.len(),
			_ => return,
		};
		let next = if extend {
			TextSelection { start: selection.start, end: target }
		} else {
			TextSelection::collapsed(target)
		};
		self.set_selection(field, next, value.len());
	}

	fn place_caret_from_tap(&mut self, field: Field, x: f32) {
		let Some(info) = (
			self
			. text_fields
			. iter()
			. find(|info| info.key == field.key())
			. cloned()
		) else {
			return;
		};
		let value = (
			self
			. focused_value(field)
			. map(str::to_string)
			. unwrap_or_default()
		);
		let display = if info.secret {
			"\u{2022}".repeat(value.chars().count())
		} else {
			value.clone()
		};
		let leading_chars = (
			self
			. text_field_leading
			. get(&field)
			. copied()
			. unwrap_or(0)
		);
		let leading_byte = (
			display
			. char_indices()
			. nth(leading_chars)
			. map(|(index, _)| index)
			. unwrap_or(display.len())
		);
		let weight = crate::theme::w400();
		let target_x = x - (info.x + 12.0);
		let mut caret_offset = display.len() - leading_byte;
		let mut best_distance = f32::MAX;
		for (offset, _) in display[leading_byte..].char_indices() {
			let width = (
				self
				. painter
				. measure_text(&display[leading_byte..leading_byte + offset], 14.0, weight)
			);
			let distance = (width - target_x).abs();
			if distance < best_distance {
				best_distance = distance;
				caret_offset = offset;
			}
		}
		let end_width = (
			self
			. painter
			. measure_text(&display[leading_byte..], 14.0, weight)
		);
		if (end_width - target_x).abs() < best_distance {
			caret_offset = display.len() - leading_byte;
		}
		let caret_chars = (
			leading_chars
			+ display[leading_byte..leading_byte + caret_offset]
			. chars()
			. count()
		);
		let caret_byte = (
			value
			. char_indices()
			. nth(caret_chars)
			. map(|(index, _)| index)
			. unwrap_or(value.len())
		);
		self.set_selection(field, TextSelection::collapsed(caret_byte), value.len());
	}

	fn select_all_focused(&mut self) {
		let Some(field) = self.focused else {
			return;
		};
		let len = (
			self
			. focused_value(field)
			. map(str::len)
			. unwrap_or(0)
		);
		self.set_selection(field, TextSelection { start: 0, end: len }, len);
	}

	fn delete_focused_selection(&mut self) {
		let Some(field) = self.focused else {
			return;
		};
		let len = (
			self
			. focused_value(field)
			. map(str::len)
			. unwrap_or(0)
		);
		let selection = self.selection(field, len);
		if selection.start == selection.end {
			return;
		}
		if let Some(value) = self.focused_value_mut(field) {
			value.replace_range(selection.start..selection.end, "");
		}
		self.set_selection(field, TextSelection::collapsed(selection.start), selection.start);
		self.clear_field_error(field);
	}

	fn append_focused_text(&mut self, text: &str) {
		self.replace_focused_text(text);
	}

	fn paste_focused_text(&mut self, text: &str) {
		self.replace_focused_text(text);
	}

	fn field_tab_order(&self) -> Vec<Field> {
		if self.view != MainView::Settings {
			return Vec::new();
		}
		match self.settings_tab {
			SettingsTab::Folders => vec![Field::AddFolder],
			SettingsTab::Connections => {
				if self.remote_form.is_some() {
					vec![
						Field::RemoteName,
						Field::RemoteUrl,
						Field::RemoteFolder,
						Field::RemoteUsername,
						Field::RemotePassword,
					]
				} else {
					Vec::new()
				}
			}
			SettingsTab::Audio => Vec::new(),
			SettingsTab::Storage => vec![Field::CacheDir],
		}
	}

	fn cycle_focus(&mut self, backwards: bool) {
		let order = self.field_tab_order();
		if order.is_empty() {
			self.focused = None;
			return;
		}
		let position = self.focused.and_then(|field| order.iter().position(|item| *item == field));
		let next = match position {
			Some(position) => {
				if backwards {
					(position + order.len() - 1) % order.len()
				} else {
					(position + 1) % order.len()
				}
			}
			None => if backwards { order.len() - 1 } else { 0 },
		};
		self.activate_text_field(order[next]);
	}

	fn handle_key(
		&mut self,
		key: KeyInput,
		ctrl: bool,
		shift: bool,
		alt: bool,
		repeat: bool,
	) {
		if self.autoscroll.is_some() {
			self.cancel_autoscroll();
			if key == KeyInput::Escape {
				return;
			}
		}
		if let Some(field) = self.focused {
			if ctrl && !alt && key == KeyInput::Character("a".to_string()) {
				self.select_all_focused();
				return;
			}
			match key {
				KeyInput::Character(text) if !ctrl && !alt => {
					self.append_focused_text(&text);
				}
				KeyInput::Space if !ctrl && !alt => {
					self.append_focused_text(" ");
				}
				KeyInput::Backspace if !alt => {
					self.delete_focused_text(true);
				}
				KeyInput::Delete if !alt => {
					self.delete_focused_text(false);
				}
				KeyInput::Left | KeyInput::Right | KeyInput::Home | KeyInput::End if !alt => {
					self.move_focused_caret(key, shift);
				}
				KeyInput::Enter => {
					self.submit_field(field);
				}
				KeyInput::Escape => {
					self.begin_back_target(BackTarget::Focus);
				}
				KeyInput::Tab => {
					self.cycle_focus(shift);
				}
				_ => {}
			}
			return;
		}
		if self.shortcuts_open {
			let closes = key == KeyInput::Escape
				|| key == KeyInput::F1
				|| matches!(&key, KeyInput::Character(text) if text == "?");
			if closes && !repeat {
				self.shortcuts_open = false;
			}
			return;
		}
		if self.clear_queue_confirm {
			self.handle_clear_queue_confirm_key(&key);
			return;
		}
		if self.context_menu.is_some() || self.queue_menu.is_some() {
			self.handle_menu_key(&key);
			return;
		}
		if repeat
			&& !matches!(
				key,
				KeyInput::Down
					| KeyInput::Up
					| KeyInput::PageUp
					| KeyInput::PageDown
					| KeyInput::Left
					| KeyInput::Right
			)
		{
			return;
		}
		if key == KeyInput::Tab {
			if !ctrl && !alt && !shift {
				self.toggle_focus_zone();
			}
			return;
		}
		if self.handle_global_shortcut(&key, ctrl, shift, alt, repeat) {
			return;
		}
		if key == KeyInput::Escape {
			if self.remote_form.is_some() && self.view == MainView::Settings {
				self.begin_back_target(BackTarget::RemoteForm);
			}
			return;
		}
		if let Some(zone) = focus_zone_shortcut(self.focus_zone, &key, ctrl, shift, alt) {
			if zone == FocusZone::Sidebar {
				self.focus_zone = FocusZone::Sidebar;
				self.ensure_sidebar_selection();
			} else if self.ensure_main_selection() {
				self.focus_zone = FocusZone::Main;
			}
			return;
		}
		if (
			self.focus_zone == FocusZone::Main
			&& is_plain_right(&key, ctrl, shift, alt)
		) {
			let (has_selection, menu_item_selected) = self.main_right_selection_state();
			match main_right_action(self.view, has_selection, menu_item_selected) {
				MainRightAction::SelectFallback => {
					self.ensure_main_selection();
				}
				MainRightAction::OpenItemMenu => {
					self.open_keyboard_context_menu();
				}
				MainRightAction::None => {}
			}
			return;
		}
		match self.focus_zone {
			FocusZone::Sidebar => {
				if matches!(
					key,
					KeyInput::Up
						| KeyInput::Down
						| KeyInput::PageUp
						| KeyInput::PageDown
						| KeyInput::Home
						| KeyInput::End
				) {
					self.move_sidebar_selection(key);
				} else if key == KeyInput::Enter {
					if let Some(item) = self.sidebar_selected.clone() {
						self.activate_sidebar_item(item);
					}
				}
			}
			FocusZone::Main => {
				self.handle_main_view_key(key, ctrl, shift, alt);
			}
		}
	}

	fn handle_global_shortcut(
		&mut self,
		key: &KeyInput,
		ctrl: bool,
		shift: bool,
		alt: bool,
		repeat: bool,
	) -> bool {
		if !ctrl && !alt {
			if key == &KeyInput::F1 && !repeat {
				self.shortcuts_open = true;
				return true;
			}
			if let KeyInput::Character(text) = key {
				if text == "?" && !repeat {
					self.shortcuts_open = true;
					return true;
				}
				if !repeat && text.eq_ignore_ascii_case("m") {
					self.engine.send(Command::ToggleMute);
					return true;
				}
				if !repeat && text.eq_ignore_ascii_case("s") {
					self.engine.send(Command::ToggleShuffle);
					return true;
				}
				if !repeat && text.eq_ignore_ascii_case("r") {
					self.engine.send(Command::CycleRepeat);
					return true;
				}
			}
			if key == &KeyInput::Space && !shift && !repeat {
				self.engine.send(Command::PlayPause);
				return true;
			}
		}
		if ctrl && !alt && !shift {
			match key {
				KeyInput::Left => {
					self.engine.send(Command::Previous);
					return true;
				}
				KeyInput::Right => {
					self.engine.send(Command::Next);
					return true;
				}
				KeyInput::Up => {
					self.adjust_volume(0.05);
					return true;
				}
				KeyInput::Down => {
					self.adjust_volume(-0.05);
					return true;
				}
				_ => {}
			}
		}
		if shift && !ctrl && !alt {
			match key {
				KeyInput::Left => {
					self.seek_relative(-5000);
					return true;
				}
				KeyInput::Right => {
					self.seek_relative(5000);
					return true;
				}
				_ => {}
			}
		}
		false
	}

	fn handle_main_view_key(
		&mut self,
		key: KeyInput,
		ctrl: bool,
		shift: bool,
		alt: bool,
	) {
		match self.view {
			MainView::Explorer => {
				if !ctrl && !alt {
					if matches!(
						key,
						KeyInput::Up
							| KeyInput::Down
							| KeyInput::PageUp
							| KeyInput::PageDown
							| KeyInput::Home
							| KeyInput::End
					) {
						self.move_explorer_selection(key);
						return;
					}
					if key == KeyInput::Enter && !shift {
						if let Some(index) = self.explorer_selected {
							self.activate_explorer(index);
						}
						return;
					}
					if key == KeyInput::Backspace && !shift {
						self.pending_explorer_reveal = None;
						self.engine.send(Command::GoParent);
						return;
					}
					if key == KeyInput::F5 && !shift {
						self.perform_action(Action::Refresh);
						return;
					}
					if key == KeyInput::ContextMenu {
						self.open_keyboard_context_menu();
						return;
					}
				}
				if alt && !ctrl && !shift {
					match key {
						KeyInput::Left => self.perform_action(Action::Back),
						KeyInput::Right => self.perform_action(Action::Forward),
						_ => {}
					}
				}
			}
			MainView::Queue => {
				if ctrl || alt {
					return;
				}
				if shift && matches!(key, KeyInput::Up | KeyInput::Down) {
					self.reorder_selected_queue(key == KeyInput::Up);
					return;
				}
				if matches!(
					key,
					KeyInput::Up
						| KeyInput::Down
						| KeyInput::PageUp
						| KeyInput::PageDown
						| KeyInput::Home
						| KeyInput::End
				) {
					self.move_queue_selection(key);
					return;
				}
				if key == KeyInput::Enter && !shift {
					if let Some(queue_id) = self.queue_selected {
						self.perform_action(Action::QueueActivate(queue_id));
					}
					return;
				}
				if key == KeyInput::Delete && !shift {
					if let Some(queue_id) = self.queue_selected {
						self.perform_action(Action::QueueRemove(queue_id));
					}
					return;
				}
				if key == KeyInput::ContextMenu {
					self.open_keyboard_context_menu();
				}
			}
			MainView::Sources => {
				if !ctrl && !alt {
					if matches!(
						key,
						KeyInput::Up
							| KeyInput::Down
							| KeyInput::PageUp
							| KeyInput::PageDown
							| KeyInput::Home
							| KeyInput::End
					) {
						self.move_sources_selection(key);
						return;
					}
					if key == KeyInput::Enter && !shift {
						if let Some(item) = self.sources_selected.clone() {
							self.activate_source_item(item);
						}
					}
				}
			}
			MainView::Settings => {
				if matches!(key, KeyInput::PageUp | KeyInput::PageDown) && !ctrl && !alt {
					self.scroll_page(key == KeyInput::PageDown);
				}
			}
		}
	}

	fn handle_clear_queue_confirm_key(&mut self, key: &KeyInput) {
		match key {
			KeyInput::Left | KeyInput::Right => {
				self.clear_queue_confirm_confirm = !self.clear_queue_confirm_confirm;
			}
			KeyInput::Enter => {
				if self.clear_queue_confirm_confirm {
					self.perform_action(Action::ConfirmClearQueue);
				} else {
					self.perform_action(Action::DismissClearQueue);
				}
			}
			KeyInput::Escape => {
				self.begin_back_target(BackTarget::ClearQueueConfirm);
			}
			_ => {}
		}
	}

	fn handle_menu_key(&mut self, key: &KeyInput) {
		if self.context_menu.is_some() {
			let mut action = None;
			let mut dismiss = false;
			if let Some(menu) = self.context_menu.as_mut() {
				if menu_dismiss_key(key) {
					dismiss = true;
				} else {
					match key {
						KeyInput::Up => menu.selected = (menu.selected + 2) % 3,
						KeyInput::Down => menu.selected = (menu.selected + 1) % 3,
						KeyInput::Enter => {
							action = Some(match menu.selected {
								0 => Action::ContextPlayNow,
								1 => Action::ContextPlayNext,
								_ => Action::ContextAddToQueue,
							});
						}
						_ => {}
					}
				}
			}
			if let Some(action) = action {
				self.perform_action(action);
			} else if dismiss {
				self.begin_back_target(BackTarget::ContextMenu);
			}
			return;
		}
		let Some(menu) = self.queue_menu.as_mut() else {
			return;
		};
		let reveal_enabled = (
			self
			.snapshot
			.queue
			.items
			.iter()
			.find(|entry| entry.id == menu.queue_id)
			.is_some_and(|entry| entry.track.explorer_location(&self.snapshot.settings).is_ok())
		);
		let mut action = None;
		let mut dismiss = false;
		if menu_dismiss_key(key) {
			dismiss = true;
		} else {
			match key {
				KeyInput::Up | KeyInput::Down => menu.selected = 1 - menu.selected.min(1),
				KeyInput::Enter => {
					if menu.selected == 0 && reveal_enabled {
						action = Some(Action::QueueReveal(menu.queue_id));
					} else if menu.selected == 1 {
						action = Some(Action::QueueRemove(menu.queue_id));
					}
				}
				_ => {}
			}
		}
		if let Some(action) = action {
			self.perform_action(action);
		} else if dismiss {
			self.begin_back_target(BackTarget::QueueMenu);
		}
	}

	fn adjust_volume(&mut self, delta: f32) {
		let volume = (self.snapshot.playback.volume + delta).clamp(0.0, 1.0);
		self.engine.send(Command::SetVolume { volume });
	}

	fn seek_relative(&mut self, delta_ms: i64) {
		let duration = self.snapshot.playback.duration_ms;
		if duration == 0 {
			return;
		}
		let mut position = self.snapshot.playback.position_ms;
		if self.snapshot.playback.status == PlaybackStatus::Playing {
			let elapsed = (
				Instant::now()
				. duration_since(self.snapshot_received_at)
				. as_millis() as u64
			);
			position = position.saturating_add(elapsed).min(duration);
		}
		let target = (
			(position as i128 + delta_ms as i128).clamp(0, duration as i128) as u64
		);
		self.engine.send(Command::Seek { position_ms: target });
	}

	fn toggle_focus_zone(&mut self) {
		match self.focus_zone {
			FocusZone::Main => {
				self.focus_zone = FocusZone::Sidebar;
				self.ensure_sidebar_selection();
			}
			FocusZone::Sidebar => {
				if self.ensure_main_selection() {
					self.focus_zone = FocusZone::Main;
				}
			}
		}
	}

	fn main_right_selection_state(&self) -> (bool, bool) {
		match self.view {
			MainView::Queue => {
				let selected = self
				. queue_selected
				. is_some_and(|selected| {
					self
					. snapshot
					. queue
					. items
					.iter()
					. any(|entry| entry.id == selected)
				});
				(selected, selected)
			}
			MainView::Explorer => {
				let selected = self
				. explorer_selected
				. filter(|index| *index < self.snapshot.explorer.entries.len());
				let track_selected = selected
				. and_then(|index| self.snapshot.explorer.entries.get(index))
				. is_some_and(|entry| entry.kind == ExplorerEntryKind::Track);
				(selected.is_some(), track_selected)
			}
			MainView::Sources => {
				let items = source_items(&self.snapshot);
				let selected = self
				. sources_selected
				. as_ref()
				. is_some_and(|selected| items.contains(selected));
				(selected, false)
			}
			MainView::Settings => (true, false),
		}
	}

	fn ensure_main_selection(&mut self) -> bool {
		match self.view {
			MainView::Queue => {
				let len = self.snapshot.queue.items.len();
				let selected = self
				. queue_selected
				. and_then(|queue_id| {
					self
					. snapshot
					. queue
					. items
					. iter()
					. position(|entry| entry.id == queue_id)
				});
				let preferred = (
					matches!(
						self.snapshot.playback.status,
						PlaybackStatus::Playing | PlaybackStatus::Paused
					)
					.then_some(self.snapshot.queue.current_index)
					.flatten()
				);
				let Some(index) = preferred_list_selection(selected, preferred, len) else {
					self.queue_selected = None;
					return false;
				};
				self.queue_selected = Some(self.snapshot.queue.items[index].id);
				self.ensure_queue_visible(index);
				true
			}
			MainView::Explorer => {
				let len = self.snapshot.explorer.entries.len();
				let Some(index) = preferred_list_selection(self.explorer_selected, None, len) else {
					self.explorer_selected = None;
					return false;
				};
				self.explorer_selected = Some(index);
				self.ensure_explorer_visible(index);
				true
			}
			MainView::Sources => {
				let items = source_items(&self.snapshot);
				let selected = self
				. sources_selected
				. as_ref()
				. and_then(|selected| items.iter().position(|item| item == selected));
				let Some(index) = preferred_list_selection(selected, None, items.len()) else {
					self.sources_selected = None;
					return false;
				};
				self.sources_selected = Some(items[index].clone());
				self.ensure_sources_selected_visible();
				true
			}
			MainView::Settings => true,
		}
	}

	fn ensure_sidebar_selection(&mut self) {
		let items = sidebar_items(&self.snapshot);
		if self.sidebar_selected.as_ref().is_none_or(|item| !items.contains(item)) {
			self.sidebar_selected = self.default_sidebar_selection(&items);
		}
		self.ensure_sidebar_selected_visible();
	}

	fn default_sidebar_selection(&self, items: &[SidebarItem]) -> Option<SidebarItem> {
		let preferred = match self.view {
			MainView::Queue => Some(SidebarItem::Queue),
			MainView::Settings => Some(SidebarItem::Settings),
			MainView::Sources => self.sources_selected.clone(),
			MainView::Explorer => {
				let location = self.snapshot.explorer.location.as_ref()?;
				if let Some(id) = location.local_root_id() {
					Some(SidebarItem::Local(id.to_string()))
				} else if let Some(id) = location.saf_root_id() {
					Some(SidebarItem::Saf(id.to_string()))
				} else {
					location.webdav_server_id().map(|id| SidebarItem::Remote(id.to_string()))
				}
			}
		};
		preferred
		. filter(|item| items.contains(item))
		. or_else(|| items.first().cloned())
	}

	fn ensure_sidebar_selected_visible(&mut self) {
		let Some(selected) = self.sidebar_selected.as_ref() else {
			return;
		};
		if !matches!(
			selected,
			SidebarItem::Local(_) | SidebarItem::Saf(_) | SidebarItem::Remote(_)
		) {
			return;
		}
		let Some(rect) = (
			self
			. sidebar_item_rects
			. iter()
			.find(|(item, _)| item == selected)
			.map(|(_, rect)| *rect)
		) else {
			return;
		};
		let viewport = self.sidebar_viewport;
		if viewport.h <= 0.0 {
			return;
		}
		let delta = if rect.y < viewport.y {
			rect.y - viewport.y
		} else if rect.bottom() > viewport.bottom() {
			rect.bottom() - viewport.bottom()
		} else {
			0.0
		};
		self.sidebar_scroll = (
			self.sidebar_scroll + delta
		).clamp(0.0, self.sidebar_max_scroll.max(0.0));
	}

	fn move_sidebar_selection(&mut self, key: KeyInput) {
		let items = sidebar_items(&self.snapshot);
		if items.is_empty() {
			self.sidebar_selected = None;
			return;
		}
		let current = self
		. sidebar_selected
		. as_ref()
		. and_then(|selected| items.iter().position(|item| item == selected));
		let page = ((self.sidebar_viewport.h / 36.0).floor() as usize).max(1);
		let Some(next) = list_navigation(current, items.len(), &key, page) else {
			return;
		};
		self.sidebar_selected = Some(items[next].clone());
		self.ensure_sidebar_selected_visible();
	}

	fn activate_sidebar_item(&mut self, item: SidebarItem) {
		let action = match item {
			SidebarItem::Queue => Action::ShowQueue,
			SidebarItem::Local(root_id) => Action::OpenLocalRoot { root_id },
			SidebarItem::Saf(root_id) => Action::OpenSafRoot { root_id },
			SidebarItem::Remote(server_id) => Action::OpenRemote { server_id },
			SidebarItem::Settings => Action::ShowSettings { tab: self.settings_tab },
		};
		self.perform_action(action);
	}

	fn move_sources_selection(&mut self, key: KeyInput) {
		let items = source_items(&self.snapshot);
		if items.is_empty() {
			self.sources_selected = None;
			return;
		}
		let current = self
		. sources_selected
		. as_ref()
		. and_then(|selected| items.iter().position(|item| item == selected));
		let page = ((self.sources_viewport.h / 62.0).floor() as usize).max(1);
		let Some(next) = list_navigation(current, items.len(), &key, page) else {
			return;
		};
		self.sources_selected = Some(items[next].clone());
		self.ensure_sources_selected_visible();
	}

	fn ensure_sources_selected_visible(&mut self) {
		let Some(selected) = self.sources_selected.as_ref() else {
			return;
		};
		let Some(rect) = (
			self
			. sources_item_rects
			.iter()
			.find(|(item, _)| item == selected)
			.map(|(_, rect)| *rect)
		) else {
			return;
		};
		let viewport = self.sources_viewport;
		if viewport.h <= 0.0 {
			return;
		}
		let delta = if rect.y < viewport.y {
			rect.y - viewport.y
		} else if rect.bottom() > viewport.bottom() {
			rect.bottom() - viewport.bottom()
		} else {
			0.0
		};
		self.sources_scroll = (
			self.sources_scroll + delta
		).clamp(0.0, self.sources_max_scroll.max(0.0));
	}

	fn activate_source_item(&mut self, item: SidebarItem) {
		match item {
			SidebarItem::Local(root_id) => {
				self.perform_action(Action::OpenLocalRoot { root_id });
			}
			SidebarItem::Saf(root_id) => {
				self.perform_action(Action::OpenSafRoot { root_id });
			}
			SidebarItem::Remote(server_id) => {
				self.perform_action(Action::OpenRemote { server_id });
			}
			SidebarItem::Queue | SidebarItem::Settings => {}
		}
	}

	fn move_explorer_selection(&mut self, key: KeyInput) {
		let len = self.snapshot.explorer.entries.len();
		if len == 0 {
			self.explorer_selected = None;
			return;
		}
		let page = (
			(self.explorer_list_rect.h / views::EXPLORER_ROW_HEIGHT).floor() as usize
		).max(1);
		let Some(next) = list_navigation(self.explorer_selected, len, &key, page) else {
			return;
		};
		self.explorer_selected = Some(next);
		self.ensure_explorer_visible(next);
	}

	fn move_queue_selection(&mut self, key: KeyInput) {
		let len = self.snapshot.queue.items.len();
		if len == 0 {
			self.queue_selected = None;
			return;
		}
		let current = self
		. queue_selected
		. and_then(|selected| {
			self.snapshot.queue.items.iter().position(|entry| entry.id == selected)
		});
		let viewport_height = (
			self
			.scroll_area_for_target(ScrollTarget::Queue)
			.map_or(0.0, |area| area.rect.h)
		);
		let page = ((viewport_height / views::QUEUE_ROW_HEIGHT).floor() as usize).max(1);
		let Some(next) = list_navigation(current, len, &key, page) else {
			return;
		};
		self.queue_selected = Some(self.snapshot.queue.items[next].id);
		self.ensure_queue_visible(next);
	}

	fn ensure_queue_visible(&mut self, index: usize) {
		let Some(area) = self.scroll_area_for_target(ScrollTarget::Queue) else {
			return;
		};
		let top = index as f32 * views::QUEUE_ROW_HEIGHT;
		let bottom = top + views::QUEUE_ROW_HEIGHT;
		if top < self.queue_scroll {
			self.queue_scroll = top;
		} else if bottom > self.queue_scroll + area.rect.h {
			self.queue_scroll = bottom - area.rect.h;
		}
		self.queue_scroll = self.queue_scroll.clamp(0.0, area.max_scroll.max(0.0));
	}

	fn reorder_selected_queue(&mut self, up: bool) {
		let Some(queue_id) = self.queue_selected else {
			return;
		};
		let Some(index) = (
			self
			.snapshot
			.queue
			.items
			.iter()
			.position(|entry| entry.id == queue_id)
		) else {
			return;
		};
		let target = if up {
			index.checked_sub(1)
		} else if index + 1 < self.snapshot.queue.items.len() {
			Some(index + 1)
		} else {
			None
		};
		let Some(to_index) = target else {
			return;
		};
		self.engine.send(Command::MoveQueueItem { queue_id, to_index });
	}

	fn explorer_track_menu_anchor(&self, index: usize) -> Option<(f32, f32)> {
		if self.explorer_list_rect.w <= 0.0 || self.explorer_list_rect.h <= 0.0 {
			return None;
		}
		let row = views::explorer_row_rect(self.explorer_list_rect, self.explorer_scroll, index);
		let more = views::explorer_more_button_rect(row, self.layout.mobile);
		Some(views::popup_anchor_from_rect(more))
	}

	fn queue_menu_anchor(&self, index: usize) -> Option<(f32, f32)> {
		let geometry = self.queue_geometry?;
		let row = views::queue_row_rect(
			self.layout.main,
			geometry.rows_top,
			geometry.row_height,
			self.queue_scroll,
			index,
		);
		let anchor = if self.layout.mobile {
			views::queue_more_button_rect(row)
		} else {
			views::queue_desktop_actions_rect(row)
		};
		Some(views::popup_anchor_from_rect(anchor))
	}

	fn open_keyboard_context_menu(&mut self) {
		if self.focus_zone != FocusZone::Main {
			return;
		}
		match self.view {
			MainView::Explorer => {
				let len = self.snapshot.explorer.entries.len();
				if len == 0 {
					return;
				}
				let index = self.explorer_selected.unwrap_or(0).min(len - 1);
				self.explorer_selected = Some(index);
				self.ensure_explorer_visible(index);
				let Some(track) = (
					self
					.snapshot
					.explorer
					.entries
					.get(index)
					.and_then(|entry| entry.track.clone())
				) else {
					return;
				};
				let Some((x, y)) = self.explorer_track_menu_anchor(index) else {
					return;
				};
				self.context_menu = Some(ContextMenu { x, y, track, selected: 0 });
				self.queue_menu = None;
			}
			MainView::Queue => {
				let len = self.snapshot.queue.items.len();
				let selected = self
				. queue_selected
				. and_then(|id| {
					self.snapshot.queue.items.iter().position(|entry| entry.id == id)
				});
				let Some(selected) = (
					queue_context_menu_index(selected, self.snapshot.queue.current_index, len)
				) else {
					return;
				};
				let (queue_id, menu_selected) = {
					let entry = &self.snapshot.queue.items[selected];
					let menu_selected = if (
						entry.track.explorer_location(&self.snapshot.settings).is_ok()
					) {
						0
					} else {
						1
					};
					(entry.id, menu_selected)
				};
				self.queue_selected = Some(queue_id);
				self.ensure_queue_visible(selected);
				let Some((x, y)) = self.queue_menu_anchor(selected) else {
					return;
				};
				self.queue_menu = Some(QueueMenu {
					x,
					y,
					queue_id,
					selected: menu_selected,
				});
				self.context_menu = None;
			}
			MainView::Sources | MainView::Settings => {}
		}
	}

	fn scroll_page(&mut self, down: bool) {
		if self.context_menu.is_some() || self.queue_menu.is_some() {
			return;
		}
		let Some(target) = page_scroll_target(self.view) else {
			return;
		};
		let Some(area) = self.scroll_area_for_target(target) else {
			return;
		};
		let delta = if down { area.rect.h } else { -area.rect.h };
		let current = self.scroll_position(target);
		let unscrolled = current + delta;
		let bounce = overscroll_supported(target) && area.max_scroll > 0.5;
		if !bounce {
			self.clear_overscroll_for(target);
			let next = page_scroll_position(current, area.rect.h, area.max_scroll, down);
			self.set_scroll_position(target, next, area.max_scroll);
			return;
		}
		let now = Instant::now();
		let nudge = area.rect.h.abs() * OVERSCROLL_PAGE_PULL_RATIO;
		if unscrolled < 0.0 {
			self.set_scroll_position(target, 0.0, area.max_scroll);
			self.add_overscroll_pull(target, area.rect.h, nudge, now);
		} else if unscrolled > area.max_scroll {
			self.set_scroll_position(target, area.max_scroll, area.max_scroll);
			self.add_overscroll_pull(target, area.rect.h, -nudge, now);
		} else {
			self.clear_overscroll_for(target);
			self.set_scroll_position(target, unscrolled, area.max_scroll);
		}
	}

	fn ensure_explorer_visible(&mut self, index: usize) {
		self.clear_overscroll_for(ScrollTarget::Explorer);
		let rect = self.explorer_list_rect;
		if rect.h <= 0.0 {
			return;
		}
		let row_height = 46.0;
		let top = index as f32 * row_height;
		let bottom = top + row_height;
		if top < self.explorer_scroll {
			self.explorer_scroll = top;
		} else if bottom > self.explorer_scroll + rect.h {
			self.explorer_scroll = bottom - rect.h;
		}
		self.explorer_scroll = self.explorer_scroll.max(0.0);
		self.remember_explorer_scroll();
	}

	fn apply_pending_explorer_reveal(&mut self, list_rect: Rect, max_scroll: f32) {
		let Some(pending) = self.pending_explorer_reveal.clone() else {
			return;
		};
		if (
			self.snapshot.explorer.location.as_ref() != Some(&pending.location)
			|| self.snapshot.explorer.loading
		) {
			return;
		}
		self.pending_explorer_reveal = None;
		if self.snapshot.explorer.error.is_some() {
			return;
		}
		let Some(index) = (
			reveal_track_index(&self.snapshot.explorer.entries, &pending.track_id)
		) else {
			return;
		};
		self.explorer_selected = Some(index);
		self.context_menu = None;
		self.explorer_scroll = reveal_scroll_for_index(index, list_rect.h, max_scroll);
		self.clear_overscroll_for(ScrollTarget::Explorer);
		self.remember_explorer_scroll();
	}

	fn submit_field(&mut self, field: Field) {
		match field {
			Field::AddFolder => {
				self.perform_action(Action::AddFolderSubmit);
			}
			Field::RemoteName
			| Field::RemoteUrl
			| Field::RemoteFolder
			| Field::RemoteUsername
			| Field::RemotePassword => {
				self.perform_action(Action::RemoteSaveForm);
			}
			Field::CacheDir => {
				self.perform_action(Action::CacheDirApply);
			}
		}
	}

	fn switch_main_view(&mut self, view: MainView) {
		if self.view == MainView::Explorer && view != MainView::Explorer {
			self.remember_explorer_scroll();
		}
		self.view = view;
		self.clear_overscroll();
		self.cancel_autoscroll();
		self.pending_explorer_reveal = None;
		self.held_explorer_preview = None;
		self.context_menu = None;
		self.queue_menu = None;
		self.text_menu = None;
		self.focused = None;
	}

	fn activate_explorer(&mut self, index: usize) {
		let Some(entry) = self.snapshot.explorer.entries.get(index).cloned() else {
			return;
		};
		if let Some(location) = entry.location {
			let direction = self.forward_direction_for_target(&location);
			self.begin_forward_navigation(
				Some(Command::OpenLocation(location)),
				MainView::Explorer,
				None,
				direction,
			);
		} else if let Some(track) = entry.track {
			self.engine.send(Command::PlayNow { track });
		}
	}

	fn open_settings(&mut self, tab: SettingsTab) {
		self.switch_main_view(MainView::Settings);
		self.settings_tab = tab;
		self.settings_scroll = 0.0;
		self.settings_tabs_revealed = None;
		self.settings_tabs_animation = None;
	}

	fn show_queue(&mut self) {
		self.switch_main_view(MainView::Queue);
	}

	fn show_sources(&mut self) {
		self.switch_main_view(MainView::Sources);
	}

	fn navigate_main_tab(&mut self, view: MainView, settings_tab: Option<SettingsTab>) {
		if self.begin_tab_slide(view, settings_tab) {
			return;
		}
		match view {
			MainView::Queue => self.show_queue(),
			MainView::Sources => self.show_sources(),
			MainView::Settings => {
				let tab = settings_tab.unwrap_or(self.settings_tab);
				self.open_settings(tab);
			}
			MainView::Explorer => {}
		}
	}

	fn record_track_confirmation(&mut self, track_id: &str, action: TrackMenuAction) {
		self
		. queue_feedback
		. record_track_feedback(track_id, action, Instant::now());
	}

	fn track_action(&mut self, index: usize, action: TrackMenuAction) {
		let Some(
			track,
		) = self.snapshot.explorer.entries.get(index).and_then(|entry| entry.track.clone()) else {
			return;
		};
		self.record_track_confirmation(&track.id, action);
		match action {
			TrackMenuAction::PlayNow => self.engine.send(Command::PlayNow { track }),
			TrackMenuAction::PlayNext => self.engine.send(Command::PlayNext { track }),
			TrackMenuAction::AddToQueue => self.engine.send(Command::AddToQueue { track }),
		}
	}

	fn validate_remote_form(&mut self) -> Option<RemoteForm> {
		let form = self.remote_form.clone()?;
		if form.url.trim().is_empty() {
			self.remote_form_error = Some("Enter the WebDAV address first.".to_string());
			self.activate_text_field(Field::RemoteUrl);
			return None;
		}
		let normalized_folder = form.folder.replace('\\', "/");
		if normalized_folder.split('/').any(|part| matches!(part.trim(), "." | "..")) {
			self.remote_form_error = Some(
				"Folder paths cannot contain “.” or “..” segments.".to_string(),
			);
			self.activate_text_field(Field::RemoteFolder);
			return None;
		}
		self.remote_form_error = None;
		Some(form)
	}

	fn submit_remote_form(&mut self) {
		let Some(form) = self.validate_remote_form() else {
			return;
		};
		self.engine.send(Command::SaveRemote {
			id: form.id,
			name: form.name,
			url: form.url,
			folder: form.folder,
			username: form.username,
			password: form.password,
		});
		self.remote_form = None;
		self.focused = None;
	}

	fn test_remote_form(&mut self) {
		let Some(form) = self.validate_remote_form() else {
			return;
		};
		self.engine.send(Command::TestRemote {
			id: form.id,
			name: form.name,
			url: form.url,
			folder: form.folder,
			username: form.username,
			password: form.password,
		});
	}

	fn edit_remote(&mut self, id: &str) {
		let Some(
			remote,
		) = self.snapshot.settings.remotes.iter().find(|remote| remote.id == id) else {
			return;
		};
		self.remote_form = Some(RemoteForm {
			id: Some(remote.id.clone()),
			name: remote.name.clone(),
			url: remote.url.clone(),
			folder: remote.folder.clone(),
			username: remote.username.clone(),
			password: String::new(),
		});
		self.remote_form_error = None;
		self.focused = None;
		self.settings_scroll = 0.0;
	}

	fn perform_action(&mut self, action: Action) {
		if action_focuses_main_content(&action) {
			self.focus_zone = FocusZone::Main;
		}
		match action {
			Action::ShowQueue => {
				self.sidebar_selected = Some(SidebarItem::Queue);
				self.navigate_main_tab(MainView::Queue, None);
			}
			Action::ShowSources => self.navigate_main_tab(MainView::Sources, None),
			Action::OpenSafRoot { root_id } => {
				self.sidebar_selected = Some(SidebarItem::Saf(root_id.clone()));
				self.sources_selected = Some(SidebarItem::Saf(root_id.clone()));
				self.begin_forward_navigation(
					Some(Command::OpenSource(ExplorerLocation::Saf {
						root_id,
						segments: Vec::new(),
					})),
					MainView::Explorer,
					None,
					forward::FORWARD_DIRECTION,
				);
			}
			Action::PickSafFolder => {
				self.platform_requests.push(PlatformRequest::PickSafFolder);
			}
			Action::BrowseLocalFolder => {
				self.platform_requests.push(PlatformRequest::PickLocalFolder);
			}
			Action::RemoveSafRoot(id) => {
				self.engine.send(Command::RemoveSafRoot { id });
			}
			Action::OpenLocalRoot { root_id } => {
				self.sidebar_selected = Some(SidebarItem::Local(root_id.clone()));
				self.sources_selected = Some(SidebarItem::Local(root_id.clone()));
				self.begin_forward_navigation(
					Some(Command::OpenSource(ExplorerLocation::Local {
						root_id,
						relative: String::new(),
					})),
					MainView::Explorer,
					None,
					forward::FORWARD_DIRECTION,
				);
			}
			Action::OpenRemote { server_id } => {
				self.sidebar_selected = Some(SidebarItem::Remote(server_id.clone()));
				self.sources_selected = Some(SidebarItem::Remote(server_id.clone()));
				let Some(remote) = (
					self
					. snapshot
					. settings
					. remotes
					. iter()
					. find(|remote| remote.id == server_id)
					. cloned()
				) else {
					return;
				};
				let root_url = remote.root_url().unwrap_or_else(|_| remote.url.clone());
				self.begin_forward_navigation(
					Some(Command::OpenSource(ExplorerLocation::WebDav {
						url: root_url.clone(),
						crumbs: vec![legato_engine::model::Crumb {
							name: remote.name.clone(),
							url: root_url,
						}],
						server_id,
					})),
					MainView::Explorer,
					None,
					forward::FORWARD_DIRECTION,
				);
			}
			Action::ShowSettings { tab } => {
				self.sidebar_selected = Some(SidebarItem::Settings);
				self.navigate_main_tab(MainView::Settings, Some(tab));
			}
			Action::SidebarAddLocal => {
				self.open_settings(SettingsTab::Folders);
				self.activate_text_field(Field::AddFolder);
			}
			Action::SidebarAddRemote => {
				self.open_settings(SettingsTab::Connections);
				self.remote_form = Some(RemoteForm::new());
				self.remote_form_error = None;
				self.activate_text_field(Field::RemoteName);
			}
			Action::SettingsTab(tab) => {
				if self.settings_tab != tab {
					self.settings_tab = tab;
					self.settings_tabs_revealed = None;
					self.settings_tabs_animation = None;
					self.focused = None;
					self.settings_scroll = 0.0;
					self.remote_form_error = None;
				}
			}
			Action::Back => {
				if matches!(self.back_target(), BackTarget::ExplorerBack { .. }) {
					self.begin_back_commit();
				} else {
					self.pending_explorer_reveal = None;
					self.engine.send(Command::GoBack);
				}
			}
			Action::Forward => {
				if self.view == MainView::Explorer && self.snapshot.explorer.can_go_forward {
					self.begin_forward_navigation(
						Some(Command::GoForward),
						MainView::Explorer,
						None,
						forward::FORWARD_DIRECTION,
					);
				}
			}
			Action::Refresh => {
				self.pending_explorer_reveal = None;
				self.engine.send(Command::RefreshExplorer);
			}
			Action::OpenFolder(location) => {
				let direction = self.forward_direction_for_target(&location);
				self.begin_forward_navigation(
					Some(Command::OpenLocation(location)),
					MainView::Explorer,
					None,
					direction,
				);
			}
			Action::SelectExplorer(index) => {
				self.explorer_selected = Some(index);
				self.context_menu = None;
			}
			Action::ActivateExplorer(index) => {
				self.activate_explorer(index);
			}
			Action::TrackPlayNow(index) => self.track_action(index, TrackMenuAction::PlayNow),
			Action::TrackPlayNext(index) => self.track_action(index, TrackMenuAction::PlayNext),
			Action::TrackAddToQueue(index) => self.track_action(index, TrackMenuAction::AddToQueue),
			Action::TrackMenu(index) => {
				if let Some(track) = (
					self
					. snapshot
					. explorer
					. entries
					.get(index)
					. and_then(|entry| entry.track.clone())
				) {
					self.explorer_selected = Some(index);
					let (x, y) = (
						self
						. explorer_track_menu_anchor(index)
						.unwrap_or((self.pointer.0, self.pointer.1))
					);
					self.context_menu = Some(ContextMenu {
						x,
						y,
						track,
						selected: 0,
					});
				}
			}
			Action::ContextPlayNow => {
				if let Some(menu) = self.context_menu.take() {
					self.record_track_confirmation(&menu.track.id, TrackMenuAction::PlayNow);
					self.engine.send(Command::PlayNow { track: menu.track });
				}
			}
			Action::ContextPlayNext => {
				if let Some(menu) = self.context_menu.take() {
					self.record_track_confirmation(&menu.track.id, TrackMenuAction::PlayNext);
					self.engine.send(Command::PlayNext { track: menu.track });
				}
			}
			Action::ContextAddToQueue => {
				if let Some(menu) = self.context_menu.take() {
					self.record_track_confirmation(
						&menu.track.id,
						TrackMenuAction::AddToQueue,
					);
					self.engine.send(Command::AddToQueue { track: menu.track });
				}
			}
			Action::DismissMenu => {
				self.context_menu = None;
			}
			Action::TextMenuPaste => {
				self.text_menu = None;
				self.platform_requests.push(PlatformRequest::ReadClipboard);
			}
			Action::TextMenuSelectAll => {
				self.select_all_focused();
			}
			Action::TextMenuCopy => {
				self.text_menu = None;
				if let Some(text) = self.selected_text() {
					if !text.is_empty() {
						self.platform_requests.push(PlatformRequest::WriteClipboard(text));
					}
				}
			}
			Action::TextMenuCut => {
				self.text_menu = None;
				if let Some(text) = self.selected_text() {
					if !text.is_empty() {
						self.platform_requests.push(PlatformRequest::WriteClipboard(text));
					}
				}
				self.delete_focused_selection();
			}
			Action::DismissTextMenu => {
				self.text_menu = None;
			}
			Action::SelectQueue(queue_id) => {
				self.queue_selected = Some(queue_id);
			}
			Action::QueueActivate(queue_id) => {
				self.queue_selected = Some(queue_id);
				self.engine.send(Command::PlayQueueItem { queue_id });
			}
			Action::QueueRemove(queue_id) => {
				self.queue_menu = None;
				self.engine.send(Command::RemoveQueueItem { queue_id });
			}
			Action::QueueReveal(queue_id) => {
				self.queue_menu = None;
				let Some(track) = (
					self
					. snapshot
					. queue
					. items
					. iter()
					. find(|entry| entry.id == queue_id)
					. map(|entry| entry.track.clone())
				) else {
					return;
				};
				let Ok(location) = track.explorer_location(&self.snapshot.settings) else {
					return;
				};
				let already_loaded = (
					self.snapshot.explorer.location.as_ref() == Some(&location)
					&& !self.snapshot.explorer.loading
					&& self.snapshot.explorer.error.is_none()
				);
				let command = if already_loaded {
					None
				} else {
					Some(Command::OpenLocation(location.clone()))
				};
				self.begin_forward_navigation(
					command,
					MainView::Explorer,
					Some(PendingExplorerReveal {
						location,
						track_id: track.id,
					}),
					forward::FORWARD_DIRECTION,
				);
			}
			Action::ShowQueueMenu(queue_id) => {
				if let Some(index) = (
					self
					. snapshot
					. queue
					. items
					. iter()
					.position(|entry| entry.id == queue_id)
				) {
					self.queue_selected = Some(queue_id);
					self.context_menu = None;
					self.text_menu = None;
					let (x, y) = (
						self
						. queue_menu_anchor(index)
						.unwrap_or((self.pointer.0, self.pointer.1))
					);
					self.queue_menu = Some(QueueMenu {
						x,
						y,
						queue_id,
						selected: 0,
					});
					self.last_click = None;
				}
			}
			Action::DismissQueueMenu => {
				self.queue_menu = None;
			}
			Action::QueueDragStart(_) => {}
			Action::Scrollbar(_) => {}
			Action::ToggleKeepAwake => {
				self.keep_awake = toggled_keep_awake(
					self.keep_awake_supported,
					self.keep_awake,
				);
			}
			Action::ClearQueue => {
				if clear_queue_prompt(&self.snapshot).is_some() {
					self.clear_queue_confirm = true;
					self.clear_queue_confirm_confirm = false;
					self.context_menu = None;
					self.queue_menu = None;
					self.focused = None;
				}
			}
			Action::ConfirmClearQueue => {
				if self.clear_queue_confirm {
					self.clear_queue_confirm = false;
					self.clear_queue_confirm_confirm = false;
					self.engine.send(Command::ClearQueue);
				}
			}
			Action::DismissClearQueue => {
				self.clear_queue_confirm = false;
				self.clear_queue_confirm_confirm = false;
			}
			Action::TransportPlayPause => {
				self.engine.send(Command::PlayPause);
			}
			Action::TransportNext => {
				self.engine.send(Command::Next);
			}
			Action::TransportPrevious => {
				self.engine.send(Command::Previous);
			}
			Action::ToggleShuffle => {
				self.engine.send(Command::ToggleShuffle);
			}
			Action::CycleRepeat => {
				self.engine.send(Command::CycleRepeat);
			}
			Action::SeekBar | Action::VolumeBar => {}
			Action::ToggleMute => {
				self.engine.send(Command::ToggleMute);
			}
			Action::ToggleLoudnessNormalization => {
				self.engine.send(Command::SetLoudnessNormalization {
					enabled: !self.snapshot.settings.loudness_normalization,
				});
			}
			Action::Focus(field) => {
				self.activate_text_field(field);
			}
			Action::AddFolderSubmit => {
				let path = self.folder_input.trim().to_string();
				if path.is_empty() {
					self.activate_text_field(Field::AddFolder);
				} else {
					self.engine.send(Command::AddLocalRoot { path });
					self.folder_input.clear();
					self.activate_text_field(Field::AddFolder);
				}
			}
			Action::RemoveLocalRoot(id) => {
				self.engine.send(Command::RemoveLocalRoot { id });
			}
			Action::NewRemote => {
				self.remote_form = Some(RemoteForm::new());
				self.remote_form_error = None;
				self.activate_text_field(Field::RemoteName);
			}
			Action::KoofrPreset => {
				let form = self.remote_form.get_or_insert_with(RemoteForm::new);
				if form.name.trim().is_empty() {
					form.name = "Koofr".to_string();
				}
				form.url = legato_engine::model::KOOFR_WEBDAV_URL.to_string();
				self.remote_form_error = None;
				self.activate_text_field(Field::RemoteUsername);
			}
			Action::EditRemote(id) => self.edit_remote(&id),
			Action::RemoveRemote(id) => {
				if (
					self
					. remote_form
					. as_ref()
					. and_then(|form| form.id.as_deref())
					== Some(id.as_str())
				) {
					self.remote_form = None;
					self.focused = None;
				}
				self.engine.send(Command::RemoveRemote { id });
			}
			Action::TestSavedRemote(id) => {
				if let Some(remote) = (
					self
					. snapshot
					. settings
					. remotes
					. iter()
					. find(|remote| remote.id == id)
				) {
					self.engine.send(Command::TestRemote {
						id: Some(remote.id.clone()),
						name: remote.name.clone(),
						url: remote.url.clone(),
						folder: remote.folder.clone(),
						username: remote.username.clone(),
						password: String::new(),
					});
				}
			}
			Action::RemoteTestForm => self.test_remote_form(),
			Action::RemoteSaveForm => self.submit_remote_form(),
			Action::RemoteCancelForm => {
				self.remote_form = None;
				self.remote_form_error = None;
				self.focused = None;
			}
			Action::SelectDevice(index) => {
				if let Some(name) = self.snapshot.audio_devices.get(index).cloned() {
					self.engine.send(Command::SetOutputDevice { name });
				}
			}
			Action::CacheLimit(limit_mb) => {
				self.engine.send(Command::SetCacheLimit { limit_mb });
			}
			Action::CacheDirApply => {
				let value = self.cache_dir_input.trim().to_string();
				self.engine.send(Command::SetCacheDir {
					path: if value.is_empty() { None } else { Some(value) },
				});
				self.focused = None;
			}
			Action::CacheDirReset => {
				self.cache_dir_input.clear();
				self.focused = None;
				self.engine.send(Command::SetCacheDir { path: None });
			}
			Action::DismissNotice(id) => {
				self.engine.send(Command::DismissNotice { id });
			}
			Action::DismissShortcuts => {
				self.shortcuts_open = false;
			}
			Action::WelcomeAddFolder => {
				self.open_settings(SettingsTab::Folders);
				if self.layout_mode == UiLayout::Desktop {
					self.activate_text_field(Field::AddFolder);
				}
			}
			Action::WelcomeConnections => {
				self.open_settings(SettingsTab::Connections);
				self.remote_form = Some(RemoteForm::new());
				self.remote_form_error = None;
				self.activate_text_field(Field::RemoteName);
			}
		}
	}

}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrackMenuAction {
	PlayNow,
	PlayNext,
	AddToQueue,
}

pub(crate) fn clear_queue_prompt(snapshot: &AppSnapshot) -> Option<String> {
	let count = snapshot.queue.items.len();
	if count == 0 {
		return None;
	}
	match snapshot.playback.status {
		PlaybackStatus::Playing | PlaybackStatus::Paused => {
			if count <= 1 {
				return None;
			}
			Some("Remove all other tracks from the queue? The current track will remain.".to_string())
		}
		PlaybackStatus::Stopped => {
			if count == 1 {
				Some("Remove the track from the queue?".to_string())
			} else {
				Some(format!("Remove all {count} tracks from the queue?"))
			}
		}
	}
}

fn reveal_track_index(entries: &[ExplorerEntry], track_id: &str) -> Option<usize> {
	entries
	. iter()
	. position(|entry| {
		entry
		. track
		. as_ref()
		. is_some_and(|track| track.id == track_id)
	})
}

fn reveal_scroll_for_index(index: usize, viewport_height: f32, max_scroll: f32) -> f32 {
	let row_center = (index as f32 + 0.5) * views::EXPLORER_ROW_HEIGHT;
	let desired = row_center - viewport_height * 0.5;
	desired.clamp(0.0, max_scroll.max(0.0))
}

fn toggled_keep_awake(supported: bool, enabled: bool) -> bool {
	supported && !enabled
}

fn settings_tabs_max_scroll(total_width: f32, available_width: f32) -> f32 {
	(total_width - available_width).max(0.0)
}

fn settings_tabs_start_x(
	area: Rect,
	total_width: f32,
	scroll: f32,
	scrollable: bool,
	mobile: bool,
	side_margin: f32,
) -> f32 {
	if !mobile {
		area.x + side_margin
	} else if scrollable {
		area.x + side_margin - scroll
	} else {
		area.x + (area.w - total_width).max(0.0) * 0.5
	}
}

fn settings_tabs_reveal_scroll(
	scroll: f32,
	max_scroll: f32,
	viewport_width: f32,
	tab_left: f32,
	tab_right: f32,
) -> f32 {
	if max_scroll <= 0.0 || viewport_width <= 0.0 {
		return 0.0;
	}
	let margin = 8.0_f32.min(viewport_width * 0.1);
	let mut next = scroll.clamp(0.0, max_scroll);
	if tab_left < next + margin {
		next = (tab_left - margin).max(0.0);
	} else if tab_right > next + viewport_width - margin {
		next = (tab_right - viewport_width + margin).min(max_scroll);
	}
	next.clamp(0.0, max_scroll)
}

fn settings_tabs_animation_scroll(from: f32, to: f32, progress: f32) -> f32 {
	from + (to - from) * views::ease_out_cubic(progress)
}

fn page_scroll_target(view: MainView) -> Option<ScrollTarget> {
	match view {
		MainView::Explorer => Some(ScrollTarget::Explorer),
		MainView::Queue => Some(ScrollTarget::Queue),
		MainView::Sources | MainView::Settings => None,
	}
}

fn page_scroll_position(current: f32, page: f32, max_scroll: f32, down: bool) -> f32 {
	let delta = if down { page.max(0.0) } else { -page.max(0.0) };
	(current + delta).clamp(0.0, max_scroll.max(0.0))
}

fn overscroll_supported(target: ScrollTarget) -> bool {
	matches!(target, ScrollTarget::Explorer | ScrollTarget::Queue)
}

fn overscroll_limit(viewport_height: f32) -> f32 {
	if viewport_height <= 0.0 {
		return 0.0;
	}
	let limit = (viewport_height * OVERSCROLL_VIEWPORT_RATIO).clamp(
		OVERSCROLL_MIN_LIMIT,
		OVERSCROLL_MAX_LIMIT,
	);
	limit.min(viewport_height * 0.45)
}

fn overscroll_from_raw(raw: f32, limit: f32) -> f32 {
	if limit <= 0.0 || raw == 0.0 {
		return 0.0;
	}
	let magnitude = limit * ((raw.abs() * OVERSCROLL_GAIN / limit).tanh());
	magnitude.copysign(raw)
}

fn overscroll_raw(offset: f32, limit: f32) -> f32 {
	if limit <= 0.0 || offset == 0.0 {
		return 0.0;
	}
	let ratio = (offset.abs() / limit).min(0.999);
	let raw = (limit / OVERSCROLL_GAIN) * ratio.atanh();
	raw.copysign(offset)
}

fn overscroll_spring_step(offset: f32, velocity: f32, dt: f32) -> (f32, f32) {
	let acceleration = (
		-OVERSCROLL_SPRING_STIFFNESS * offset - OVERSCROLL_SPRING_DAMPING * velocity
	);
	let velocity = velocity + acceleration * dt;
	let offset = offset + velocity * dt;
	(offset, velocity)
}

fn overscroll_row(
	elastic_offset: f32,
	limit: f32,
	viewport: Rect,
	row_center_y: f32,
	max_stretch: f32,
) -> OverscrollRow {
	if (
		elastic_offset == 0.0
		|| limit <= 0.0
		|| viewport.h <= 1.0
	) {
		return OverscrollRow::default();
	}
	let position = ((row_center_y - viewport.y) / viewport.h).clamp(0.0, 1.0);
	let weight = if elastic_offset > 0.0 {
		(1.0 - position).powi(2)
	} else {
		position.powi(2)
	};
	let progress = (elastic_offset.abs() / limit).clamp(0.0, 1.0);
	OverscrollRow {
		offset_y: elastic_offset * weight,
		extra_height: max_stretch * progress * weight,
	}
}

fn apply_overscroll_row(row: Rect, deform: OverscrollRow) -> Rect {
	Rect::new(
		row.x,
		row.y + deform.offset_y - deform.extra_height * 0.5,
		row.w,
		row.h + deform.extra_height,
	)
}

fn scrollbar_hit_rect(track: Rect) -> Rect {
	let center_x = track.x + track.w * 0.5;
	Rect::new(
		center_x - SCROLLBAR_HOT_ZONE_HALF_WIDTH,
		track.y - SCROLLBAR_HOT_ZONE_PADDING_Y,
		SCROLLBAR_HOT_ZONE_HALF_WIDTH * 2.0,
		track.h + SCROLLBAR_HOT_ZONE_PADDING_Y * 2.0,
	)
}

fn scrollbar_touch_hit_rect(track: Rect) -> Rect {
	let center_x = track.x + track.w * 0.5;
	Rect::new(
		center_x - SCROLLBAR_TOUCH_HOT_ZONE_HALF_WIDTH,
		track.y - SCROLLBAR_TOUCH_HOT_ZONE_PADDING_Y,
		SCROLLBAR_TOUCH_HOT_ZONE_HALF_WIDTH * 2.0,
		track.h + SCROLLBAR_TOUCH_HOT_ZONE_PADDING_Y * 2.0,
	)
}

fn scrollbar_thumb_metrics(
	track_height: f32,
	viewport_height: f32,
	scroll: f32,
	max_scroll: f32,
) -> (f32, f32, f32) {
	let content_height = (viewport_height + max_scroll.max(0.0)).max(1.0);
	let thumb_height = (
		track_height * (viewport_height / content_height)
	).clamp(28.0_f32.min(track_height), track_height);
	let travel = (track_height - thumb_height).max(0.0);
	let ratio = if max_scroll > 0.0 {
		(scroll / max_scroll).clamp(0.0, 1.0)
	} else {
		0.0
	};
	(thumb_height, travel * ratio, travel)
}

fn scrollbar_scroll_from_drag(
	pointer_y: f32,
	track_y: f32,
	travel: f32,
	grab_offset: f32,
	max_scroll: f32,
) -> f32 {
	if travel <= 0.0 || max_scroll <= 0.0 {
		return 0.0;
	}
	let ratio = ((pointer_y - track_y - grab_offset) / travel).clamp(0.0, 1.0);
	ratio * max_scroll
}

fn autoscroll_velocity(pointer_y: f32, origin_y: f32) -> f32 {
	let delta = pointer_y - origin_y;
	let excess = delta.abs() - AUTOSCROLL_DEAD_ZONE;
	if excess <= 0.0 {
		return 0.0;
	}
	let speed = (excess * AUTOSCROLL_GAIN).min(AUTOSCROLL_MAX_SPEED);
	speed.copysign(delta)
}

fn autoscroll_scroll_position(
	current: f32,
	velocity: f32,
	dt: f32,
	max_scroll: f32,
) -> f32 {
	let max_scroll = max_scroll.max(0.0);
	(current + velocity * dt.max(0.0)).clamp(0.0, max_scroll)
}

fn ease_out_back(progress: f32, overshoot: f32) -> f32 {
	let progress = progress.clamp(0.0, 1.0);
	let shifted = progress - 1.0;
	let factor = overshoot + 1.0;
	1.0 + factor * shifted.powi(3) + overshoot * shifted.powi(2)
}

fn explorer_index_reveal(progress: f32, active: bool) -> f32 {
	let progress = progress.clamp(0.0, 1.0);
	if active {
		ease_out_back(progress, EXPLORER_INDEX_OVERSHOOT)
	} else {
		progress * progress * (3.0 - 2.0 * progress)
	}
}

fn explorer_bubble_rect(
	center_x: f32,
	center_y: f32,
	progress: f32,
	active: bool,
) -> Rect {
	let diameter = EXPLORER_BUBBLE_RADIUS * 2.0;
	let progress = progress.clamp(0.0, 1.0);
	let (width_scale, height_scale) = if active {
		let width_scale = ease_out_back(progress, EXPLORER_INDEX_OVERSHOOT);
		let eased_height = 1.0 - (1.0 - progress).powi(3);
		let height_scale = (
			EXPLORER_BUBBLE_FLAT_SCALE
			+ (1.0 - EXPLORER_BUBBLE_FLAT_SCALE) * eased_height
		);
		(width_scale, height_scale)
	} else {
		let eased = progress * progress * (3.0 - 2.0 * progress);
		let height_scale = (
			EXPLORER_BUBBLE_FLAT_SCALE
			+ (1.0 - EXPLORER_BUBBLE_FLAT_SCALE) * eased
		);
		(eased, height_scale)
	};
	let width = (diameter * width_scale).max(0.0);
	let height = diameter * height_scale.max(0.0);
	let rail_left = center_x - EXPLORER_RAIL_WIDTH * 0.5;
	let right_edge = rail_left - EXPLORER_BUBBLE_GAP;
	Rect::new(
		right_edge - width,
		center_y - height * 0.5,
		width,
		height,
	)
}

fn explorer_rail_width(thumb_width: f32, progress: f32, active: bool) -> f32 {
	let start = thumb_width.clamp(4.0, EXPLORER_RAIL_WIDTH);
	let reveal = explorer_index_reveal(progress, active).max(0.0);
	start + (EXPLORER_RAIL_WIDTH - start) * reveal
}

fn explorer_section_label(name: &str) -> char {
	let first = name.trim_start().chars().next();
	match first {
		Some(character) if character.is_ascii_alphabetic() => character.to_ascii_uppercase(),
		_ => '#',
	}
}

fn explorer_letter_sections(entries: &[ExplorerEntry]) -> Vec<ExplorerLetterSection> {
	let mut sections: Vec<ExplorerLetterSection> = Vec::new();
	for (index, entry) in entries.iter().enumerate() {
		let label = explorer_section_label(&entry.name);
		if sections.last().is_none_or(|section| section.label != label) {
			sections.push(ExplorerLetterSection {
				label,
				start_index: index,
			});
		}
	}
	sections
}

fn explorer_active_section(
	sections: &[ExplorerLetterSection],
	scroll: f32,
	entry_count: usize,
) -> Option<usize> {
	if sections.is_empty() || entry_count == 0 {
		return None;
	}
	let row = ((scroll.max(0.0) / views::EXPLORER_ROW_HEIGHT).floor() as usize)
		. min(entry_count - 1);
	sections.iter().rposition(|section| section.start_index <= row)
}

fn explorer_letter_markers(
	sections: &[ExplorerLetterSection],
	track: Rect,
	travel: f32,
	grab_offset: f32,
	max_scroll: f32,
) -> Vec<(usize, char, f32)> {
	if sections.is_empty() || max_scroll <= 0.0 || track.h <= 1.0 {
		return Vec::new();
	}
	let min_y = track.y + 8.0;
	let max_y = (track.bottom() - 8.0).max(min_y);
	let mut markers: Vec<(usize, char, f32)> = (
		sections
		. iter()
		. enumerate()
		. map(|(index, section)| {
			let section_scroll = (
				section.start_index as f32 * views::EXPLORER_ROW_HEIGHT
			).clamp(0.0, max_scroll);
			let y = (
				track.y + (section_scroll / max_scroll) * travel + grab_offset
			).clamp(min_y, max_y);
			(index, section.label, y)
		})
		. collect()
	);
	let min_gap = 11.0;
	for index in 1..markers.len() {
		let next_min = markers[index - 1].2 + min_gap;
		if markers[index].2 < next_min {
			markers[index].2 = next_min;
		}
	}
	if markers.last().is_some_and(|marker| marker.2 > max_y) {
		let last = markers.len() - 1;
		markers[last].2 = max_y;
		for index in (0..last).rev() {
			let max_previous = markers[index + 1].2 - min_gap;
			if markers[index].2 > max_previous {
				markers[index].2 = max_previous;
			}
		}
		if markers.first().is_some_and(|marker| marker.2 < min_y) {
			let step = if markers.len() > 1 {
				(max_y - min_y) / (markers.len() - 1) as f32
			} else {
				0.0
			};
			for (index, marker) in markers.iter_mut().enumerate() {
				marker.2 = min_y + step * index as f32;
			}
		}
	}
	markers
}

fn mouse_navigation(button: UiMouseButton, view: MainView) -> Option<Command> {
	if view != MainView::Explorer {
		return None;
	}
	match button {
		UiMouseButton::Back => Some(Command::GoBack),
		UiMouseButton::Forward => Some(Command::GoForward),
		_ => None,
	}
}

/// Text fields are single-line. Clipboard text from terminals and editors often
/// carries line breaks, so those (and other control characters) are removed on
/// paste, matching what typing would allow. Spaces and Unicode are preserved.
fn sanitize_single_line_text(text: &str) -> String {
	text.chars().filter(|character| !character.is_control()).collect()
}

fn clamp_index(index: usize, len: usize) -> usize {
	index.min(len)
}

fn prev_char_boundary(text: &str, index: usize) -> usize {
	let mut at = clamp_index(index, text.len());
	while at > 0 && !text.is_char_boundary(at) {
		at -= 1;
	}
	if at == 0 {
		0
	} else {
		text[..at].char_indices().next_back().map(|(position, _)| position).unwrap_or(0)
	}
}

fn next_char_boundary(text: &str, index: usize) -> usize {
	let at = clamp_index(index, text.len());
	if at >= text.len() {
		return text.len();
	}
	let mut boundary = at + 1;
	while boundary < text.len() && !text.is_char_boundary(boundary) {
		boundary += 1;
	}
	boundary.min(text.len())
}

pub(crate) fn byte_to_utf16(text: &str, byte_index: usize) -> usize {
	let at = clamp_index(byte_index, text.len());
	let mut byte = 0;
	let mut units = 0;
	for character in text.chars() {
		if byte >= at {
			break;
		}
		byte += character.len_utf8();
		units += character.len_utf16();
	}
	units
}

fn utf16_to_byte(text: &str, utf16_index: usize) -> usize {
	let mut units = 0;
	for (position, character) in text.char_indices() {
		if units >= utf16_index {
			return position;
		}
		units += character.len_utf16();
	}
	text.len()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn utf16_offsets_round_trip_for_unicode_text() {
		let text = "a\u{1f3b5}b\u{e9}";
		for (byte, units) in [(0, 0), (1, 1), (5, 3), (6, 4), (8, 5)] {
			assert_eq!(byte_to_utf16(text, byte), units);
			assert_eq!(utf16_to_byte(text, units), byte);
		}
		assert_eq!(byte_to_utf16(text, 7), 5);
		assert_eq!(byte_to_utf16(text, text.len()), 5);
		assert_eq!(utf16_to_byte(text, 99), text.len());
	}

	#[test]
	fn modifier_hints_follow_the_held_key_and_current_context() {
		let ctrl = HeldModifiers { ctrl: true, shift: false, alt: false };
		let shift = HeldModifiers { ctrl: false, shift: true, alt: false };
		let alt = HeldModifiers { ctrl: false, shift: false, alt: true };
		let ctrl_shift = HeldModifiers { ctrl: true, shift: true, alt: false };
		assert_eq!(
			active_modifier_hints(
				ctrl, false, false, FocusZone::Main, MainView::Queue, false, false,
			),
			vec![ModifierHintKind::CtrlTransport, ModifierHintKind::CtrlVolume],
		);
		assert_eq!(
			active_modifier_hints(
				shift, false, false, FocusZone::Main, MainView::Queue, true, false,
			),
			vec![ModifierHintKind::ShiftSeek, ModifierHintKind::ShiftReorder],
		);
		assert_eq!(
			active_modifier_hints(
				shift, false, false, FocusZone::Sidebar, MainView::Queue, true, false,
			),
			vec![ModifierHintKind::ShiftSeek],
		);
		assert_eq!(
			active_modifier_hints(
				shift, false, false, FocusZone::Main, MainView::Queue, false, false,
			),
			vec![ModifierHintKind::ShiftSeek],
		);
		assert_eq!(
			active_modifier_hints(
				shift, false, false, FocusZone::Main, MainView::Explorer, false, true,
			),
			vec![ModifierHintKind::ShiftSeek],
		);
		assert_eq!(
			active_modifier_hints(
				alt, false, false, FocusZone::Main, MainView::Explorer, false, true,
			),
			vec![ModifierHintKind::AltHistory],
		);
		assert_eq!(
			active_modifier_hints(
				alt, false, false, FocusZone::Main, MainView::Explorer, false, false,
			),
			Vec::new(),
		);
		assert_eq!(
			active_modifier_hints(
				alt, false, false, FocusZone::Main, MainView::Queue, false, true,
			),
			Vec::new(),
		);
		assert_eq!(
			active_modifier_hints(
				ctrl_shift, false, false, FocusZone::Main, MainView::Queue, true, true,
			),
			Vec::new(),
		);
		assert_eq!(
			active_modifier_hints(
				ctrl, false, true, FocusZone::Main, MainView::Queue, false, false,
			),
			Vec::new(),
		);
		assert_eq!(
			active_modifier_hints(
				ctrl, true, false, FocusZone::Main, MainView::Queue, false, false,
			),
			Vec::new(),
		);
	}

	#[test]
	fn primary_sidebar_actions_focus_main_content() {
		assert!(action_focuses_main_content(&Action::ShowQueue));
		assert!(action_focuses_main_content(&Action::ShowSources));
		assert!(action_focuses_main_content(&Action::OpenLocalRoot {
			root_id: "local".to_string(),
		}));
		assert!(action_focuses_main_content(&Action::OpenSafRoot {
			root_id: "saf".to_string(),
		}));
		assert!(action_focuses_main_content(&Action::OpenRemote {
			server_id: "remote".to_string(),
		}));
		assert!(action_focuses_main_content(&Action::ShowSettings {
			tab: SettingsTab::Folders,
		}));
		assert!(!action_focuses_main_content(&Action::SidebarAddLocal));
		assert!(!action_focuses_main_content(&Action::SidebarAddRemote));
		assert!(!action_focuses_main_content(&Action::SettingsTab(
			SettingsTab::Audio,
		)));
	}

	#[test]
	fn plain_left_and_right_switch_between_main_and_sidebar() {
		assert_eq!(
			focus_zone_shortcut(FocusZone::Main, &KeyInput::Left, false, false, false),
			Some(FocusZone::Sidebar),
		);
		assert_eq!(
			focus_zone_shortcut(FocusZone::Sidebar, &KeyInput::Right, false, false, false),
			Some(FocusZone::Main),
		);
		assert_eq!(
			focus_zone_shortcut(FocusZone::Main, &KeyInput::Right, false, false, false),
			None,
		);
		assert_eq!(
			focus_zone_shortcut(FocusZone::Sidebar, &KeyInput::Left, false, false, false),
			None,
		);
		assert_eq!(
			focus_zone_shortcut(FocusZone::Main, &KeyInput::Left, true, false, false),
			None,
		);
		assert_eq!(
			focus_zone_shortcut(FocusZone::Main, &KeyInput::Left, false, true, false),
			None,
		);
		assert_eq!(
			focus_zone_shortcut(FocusZone::Main, &KeyInput::Left, false, false, true),
			None,
		);
	}

	#[test]
	fn row_highlight_states_are_shared_across_sidebar_queue_and_explorer() {
		let normal = views::row_highlight_style(false, false, false, false, false);
		assert_eq!(normal.fill, None);
		assert!(!normal.accent_bar);
		assert!(!normal.outline);

		let hover = views::row_highlight_style(true, false, false, false, false);
		assert_eq!(hover.fill, Some(crate::theme::HOVER));
		let selected = views::row_highlight_style(false, true, false, false, false);
		assert_eq!(selected.fill, Some(crate::theme::HOVER_STRONG));
		assert!(!selected.outline);

		let keyboard = views::row_highlight_style(false, true, false, true, false);
		assert_eq!(keyboard.fill, Some(crate::theme::HOVER_STRONG));
		assert!(keyboard.outline);
		assert!(!keyboard.accent_bar);

		let active = views::row_highlight_style(false, false, true, false, true);
		assert_eq!(active.fill, Some(crate::theme::ACCENT_SOFT));
		assert!(active.accent_bar);
		assert!(!active.outline);

		let active_focused = views::row_highlight_style(false, true, true, true, true);
		assert_eq!(active_focused.fill, Some(crate::theme::ACCENT_SOFT));
		assert!(active_focused.accent_bar);
		assert!(active_focused.outline);
	}

	#[test]
	fn forward_explorer_navigation_requests_first_row_selection() {
		let location = ExplorerLocation::Local {
			root_id: "root".to_string(),
			relative: String::new(),
		};
		assert_eq!(
			explorer_auto_select_location(
				Some(&Command::OpenSource(location.clone())),
				MainView::Explorer,
				false,
			),
			Some(location.clone()),
		);
		assert_eq!(
			explorer_auto_select_location(
				Some(&Command::OpenLocation(location.clone())),
				MainView::Explorer,
				false,
			),
			Some(location.clone()),
		);
		assert_eq!(
			explorer_auto_select_location(
				Some(&Command::OpenSource(ExplorerLocation::Local {
					root_id: "root".to_string(),
					relative: String::new(),
				})),
				MainView::Explorer,
				true,
			),
			None,
		);
		assert_eq!(
			explorer_auto_select_location(
				Some(&Command::RefreshExplorer),
				MainView::Explorer,
				false,
			),
			None,
		);
		assert_eq!(
			explorer_auto_select_location(
				Some(&Command::OpenSource(location)),
				MainView::Queue,
				false,
			),
			None,
		);
	}

	#[test]
	fn menu_dismiss_keys_close_action_menus() {
		assert!(menu_dismiss_key(&KeyInput::Escape));
		assert!(menu_dismiss_key(&KeyInput::Backspace));
		assert!(menu_dismiss_key(&KeyInput::Left));
		assert!(!menu_dismiss_key(&KeyInput::Right));
		assert!(!menu_dismiss_key(&KeyInput::Enter));
		assert!(!menu_dismiss_key(&KeyInput::Up));
		assert!(!menu_dismiss_key(&KeyInput::Down));
		assert!(!menu_dismiss_key(&KeyInput::Tab));
	}

	#[test]
	fn item_menu_anchors_follow_the_right_side_row_actions() {
		let list = Rect::new(224.0, 126.0, 480.0, 320.0);
		let row = views::explorer_row_rect(list, 10.0, 2);
		let rects = views::explorer_track_action_rects(row, false);
		let more = views::explorer_more_button_rect(row, false);
		assert_eq!(rects.len(), 4);
		assert_eq!(rects[3], more);
		assert!((more.right() - (row.right() - 6.0)).abs() < 0.01);
		let anchor = views::popup_anchor_from_rect(more);
		assert_eq!(anchor.0, more.x + more.w * 0.5);
		assert_eq!(anchor.1, more.y + more.h * 0.5);
		assert!(anchor.0 > row.x + row.w * 0.5);
		assert!(views::explorer_more_button_rect(row, true).w > more.w);

		let main = Rect::new(224.0, 0.0, 488.0, 480.0);
		let queue_row = views::queue_row_rect(main, 100.0, 58.0, 10.0, 2);
		let mobile_more = views::queue_more_button_rect(queue_row);
		let desktop_actions = views::queue_desktop_actions_rect(queue_row);
		assert!(views::popup_anchor_from_rect(mobile_more).0 > queue_row.x + queue_row.w * 0.5);
		assert!(views::popup_anchor_from_rect(desktop_actions).0 > queue_row.x + queue_row.w * 0.5);
	}

	#[test]
	fn plain_right_selects_a_row_then_opens_item_menus() {
		assert!(is_plain_right(&KeyInput::Right, false, false, false));
		assert!(!is_plain_right(&KeyInput::Right, true, false, false));
		assert!(!is_plain_right(&KeyInput::Right, false, true, false));
		assert!(!is_plain_right(&KeyInput::Right, false, false, true));
		assert!(!is_plain_right(&KeyInput::Left, false, false, false));

		assert_eq!(
			main_right_action(MainView::Queue, false, false),
			MainRightAction::SelectFallback,
		);
		assert_eq!(
			main_right_action(MainView::Queue, true, true),
			MainRightAction::OpenItemMenu,
		);
		assert_eq!(
			main_right_action(MainView::Queue, true, false),
			MainRightAction::None,
		);
		assert_eq!(
			main_right_action(MainView::Explorer, false, false),
			MainRightAction::SelectFallback,
		);
		assert_eq!(
			main_right_action(MainView::Explorer, true, true),
			MainRightAction::OpenItemMenu,
		);
		assert_eq!(
			main_right_action(MainView::Explorer, true, false),
			MainRightAction::None,
		);
		assert_eq!(
			main_right_action(MainView::Sources, false, false),
			MainRightAction::SelectFallback,
		);
		assert_eq!(
			main_right_action(MainView::Sources, true, false),
			MainRightAction::None,
		);
		assert_eq!(
			main_right_action(MainView::Settings, true, false),
			MainRightAction::None,
		);
	}

	#[test]
	fn queue_context_menu_prefers_selected_then_current_then_first() {
		assert_eq!(queue_context_menu_index(None, None, 0), None);
		assert_eq!(queue_context_menu_index(Some(2), Some(0), 3), Some(2));
		assert_eq!(queue_context_menu_index(Some(9), Some(1), 3), Some(1));
		assert_eq!(queue_context_menu_index(None, Some(8), 3), Some(2));
		assert_eq!(queue_context_menu_index(None, None, 3), Some(0));
	}

	#[test]
	fn entering_main_keeps_selection_then_prefers_current_track_then_first() {
		assert_eq!(preferred_list_selection(None, None, 0), None);
		assert_eq!(preferred_list_selection(Some(2), Some(1), 3), Some(2));
		assert_eq!(preferred_list_selection(Some(9), Some(1), 3), Some(1));
		assert_eq!(preferred_list_selection(Some(9), Some(8), 3), Some(0));
		assert_eq!(preferred_list_selection(None, None, 3), Some(0));
	}

	#[test]
	fn list_navigation_is_shared_by_sidebar_sources_explorer_and_queue() {
		assert_eq!(list_navigation(None, 6, &KeyInput::Down, 3), Some(0));
		assert_eq!(list_navigation(None, 6, &KeyInput::Up, 3), Some(5));
		assert_eq!(list_navigation(None, 6, &KeyInput::PageDown, 3), Some(0));
		assert_eq!(list_navigation(None, 6, &KeyInput::PageUp, 3), Some(5));
		assert_eq!(list_navigation(Some(1), 6, &KeyInput::Down, 3), Some(2));
		assert_eq!(list_navigation(Some(1), 6, &KeyInput::Up, 3), Some(0));
		assert_eq!(list_navigation(Some(1), 6, &KeyInput::PageDown, 3), Some(4));
		assert_eq!(list_navigation(Some(4), 6, &KeyInput::PageUp, 3), Some(1));
		assert_eq!(list_navigation(Some(4), 6, &KeyInput::PageDown, 3), Some(5));
		assert_eq!(list_navigation(Some(1), 6, &KeyInput::PageUp, 3), Some(0));
		assert_eq!(list_navigation(Some(3), 6, &KeyInput::Home, 3), Some(0));
		assert_eq!(list_navigation(Some(1), 6, &KeyInput::End, 3), Some(5));
		assert_eq!(list_navigation(Some(0), 0, &KeyInput::Down, 3), None);
	}

	#[test]
	fn reversed_text_selections_keep_both_endpoints() {
		assert_eq!(
			TextSelection::normalized(8, 3, 10),
			TextSelection { start: 3, end: 8 },
		);
		assert_eq!(
			TextSelection::normalized(12, 7, 10),
			TextSelection { start: 7, end: 10 },
		);
		assert_eq!(
			TextSelection::normalized(4, 4, 10),
			TextSelection { start: 4, end: 4 },
		);
	}

	#[test]
	fn text_menu_lists_copy_and_cut_only_with_a_selection() {
		let labels = |items: Vec<(&'static str, Action, bool)>| {
			items
			. into_iter()
			. map(|(label, _, _)| label)
			. collect::<Vec<_>>()
		};
		assert_eq!(
			labels(views::text_menu_items(false)),
			vec!["Paste", "Select all"],
		);
		assert_eq!(
			labels(views::text_menu_items(true)),
			vec!["Paste", "Select all", "Copy", "Cut"],
		);
	}

	#[test]
	fn char_boundary_helpers_skip_multibyte_characters() {
		let text = "a\u{1f3b5}b\u{e9}";
		assert_eq!(prev_char_boundary(text, 5), 1);
		assert_eq!(prev_char_boundary(text, 1), 0);
		assert_eq!(next_char_boundary(text, 1), 5);
		assert_eq!(next_char_boundary(text, 5), 6);
		assert_eq!(next_char_boundary(text, text.len()), text.len());
	}

	#[test]
	fn clear_queue_prompt_reflects_playback_state_and_track_count() {
		let mut snapshot = AppSnapshot::default();
		assert_eq!(clear_queue_prompt(&snapshot), None);
		snapshot
		. queue
		. items
		. push(legato_engine::model::QueueEntry {
			id: 1,
			track: Track::local(std::path::Path::new("C:/music/a.wav")),
		});
		assert_eq!(
			clear_queue_prompt(&snapshot),
			Some("Remove the track from the queue?".to_string()),
		);
		snapshot
		. queue
		. items
		. push(legato_engine::model::QueueEntry {
			id: 2,
			track: Track::local(std::path::Path::new("C:/music/b.wav")),
		});
		assert_eq!(
			clear_queue_prompt(&snapshot),
			Some("Remove all 2 tracks from the queue?".to_string()),
		);
		snapshot.playback.status = PlaybackStatus::Playing;
		let playing = "Remove all other tracks from the queue? The current track will remain.";
		assert_eq!(clear_queue_prompt(&snapshot), Some(playing.to_string()));
		snapshot.playback.status = PlaybackStatus::Paused;
		assert_eq!(clear_queue_prompt(&snapshot), Some(playing.to_string()));
		snapshot.queue.items.truncate(1);
		assert_eq!(clear_queue_prompt(&snapshot), None);
	}

	#[test]
	fn queue_pulses_stack_and_expire() {
		let start = Instant::now();
		let mut feedback = QueueFeedback::default();
		assert!(!feedback.is_active(start));
		feedback.record_pulse(start);
		assert_eq!(feedback.pulse_progress(start), vec![0.0]);
		assert!(feedback.is_active(start));
		let mid = start + Duration::from_millis(260);
		let progress = feedback.pulse_progress(mid);
		assert_eq!(progress.len(), 1);
		assert!((progress[0] - 0.5).abs() < 0.001);
		feedback.record_pulse(start + Duration::from_millis(100));
		feedback.record_pulse(start + Duration::from_millis(200));
		feedback.record_pulse(start + Duration::from_millis(300));
		let progress = feedback.pulse_progress(start + Duration::from_millis(300));
		assert_eq!(progress.len(), 3);
		assert!((progress[0] - 200.0 / 520.0).abs() < 0.01);
		assert!((progress[1] - 100.0 / 520.0).abs() < 0.01);
		assert_eq!(progress[2], 0.0);
		let settled = (
			start + Duration::from_millis(300) + QUEUE_PULSE_DURATION
				+ QUEUE_FEEDBACK_SETTLE_GRACE
				+ Duration::from_millis(1)
		);
		assert!(!feedback.is_active(settled));
		assert!(feedback.pulse_progress(settled).is_empty());
	}

	#[test]
	fn queue_track_confirmation_fades_and_expires() {
		let start = Instant::now();
		let mut feedback = QueueFeedback::default();
		feedback.record_track_feedback("track-a", TrackMenuAction::PlayNext, start);
		let initial = feedback.track_feedback("track-a", start).unwrap();
		assert_eq!(initial.action, TrackMenuAction::PlayNext);
		assert_eq!(initial.glow, 1.0);
		assert_eq!(initial.check_alpha, 1.0);
		assert!(feedback.track_feedback("track-b", start).is_none());
		assert!(feedback.is_active(start));
		let after_glow = start + QUEUE_TRACK_GLOW_DURATION;
		assert_eq!(
			feedback.track_feedback("track-a", after_glow).unwrap().glow,
			0.0,
		);
		let fading = start + QUEUE_TRACK_CHECK_HOLD + Duration::from_millis(150);
		let mid = feedback.track_feedback("track-a", fading).unwrap();
		assert!((mid.check_alpha - 0.5).abs() < 0.01);
		assert!(feedback.is_active(fading));
		let expired = (
			start + QUEUE_TRACK_FEEDBACK_DURATION + QUEUE_FEEDBACK_SETTLE_GRACE
				+ Duration::from_millis(1)
		);
		assert!(!feedback.is_active(expired));
		assert!(feedback.track_feedback("track-a", expired).is_none());
	}

	#[test]
	fn queue_track_confirmation_tracks_the_latest_action() {
		let start = Instant::now();
		let mut feedback = QueueFeedback::default();
		for action in [
			TrackMenuAction::PlayNow,
			TrackMenuAction::PlayNext,
			TrackMenuAction::AddToQueue,
		] {
			feedback.record_track_feedback("track-a", action, start);
			assert_eq!(feedback.track_feedback("track-a", start).unwrap().action, action);
		}
		feedback.record_track_feedback("track-a", TrackMenuAction::PlayNow, start);
		assert_eq!(
			feedback.track_feedback("track-a", start).unwrap().action,
			TrackMenuAction::PlayNow,
		);
	}

	#[test]
	fn queue_growth_requires_a_higher_item_count() {
		assert!(!queue_grew(0, 0));
		assert!(queue_grew(0, 1));
		assert!(queue_grew(2, 4));
		assert!(!queue_grew(2, 2));
		assert!(!queue_grew(3, 2));
	}

	#[test]
	fn tooltip_waits_for_hover_delay_before_showing() {
		let start = Instant::now();
		assert!(!tooltip_ready(start, start));
		assert!(tooltip_pending(start, start));
		let before = start + TOOLTIP_DELAY - Duration::from_millis(1);
		assert!(!tooltip_ready(start, before));
		assert!(tooltip_pending(start, before));
		let ready = start + TOOLTIP_DELAY;
		assert!(tooltip_ready(start, ready));
		assert!(tooltip_pending(start, ready));
		let settled = start + TOOLTIP_DELAY + TOOLTIP_SETTLE_GRACE;
		assert!(tooltip_ready(start, settled));
		assert!(!tooltip_pending(start, settled));
	}

	#[test]
	fn tooltip_rect_places_above_and_clamps_within_the_window() {
		let layout = Layout {
			width: 800.0,
			height: 600.0,
			..Layout::default()
		};
		let centered = views::tooltip_rect(Rect::new(100.0, 200.0, 30.0, 30.0), 70.0, &layout);
		assert_eq!(centered, Rect::new(70.0, 167.0, 90.0, 26.0));
		let below = views::tooltip_rect(Rect::new(100.0, 20.0, 30.0, 30.0), 70.0, &layout);
		assert_eq!(below.y, 57.0);
		let left = views::tooltip_rect(Rect::new(0.0, 200.0, 30.0, 30.0), 70.0, &layout);
		assert_eq!(left.x, 8.0);
		let right = views::tooltip_rect(Rect::new(780.0, 200.0, 30.0, 30.0), 70.0, &layout);
		assert_eq!(right.x, 702.0);
	}

	#[test]
	fn reveal_track_index_finds_only_the_matching_track_row() {
		let track = Track::local(std::path::Path::new("C:/Music/Album/Track.wav"));
		let entries = vec![
			ExplorerEntry::folder(
				"Album".to_string(),
				ExplorerLocation::Local {
					root_id: "music".to_string(),
					relative: "Album".to_string(),
				},
			),
			ExplorerEntry::track(track.clone()),
		];
		assert_eq!(reveal_track_index(&entries, &track.id), Some(1));
		assert_eq!(reveal_track_index(&entries, "local:C:/Music/Other.wav"), None);
	}

	#[test]
	fn reveal_scroll_centers_the_row_and_clamps_to_bounds() {
		let viewport = 300.0;
		let max_scroll = 500.0;
		let centered = reveal_scroll_for_index(10, viewport, max_scroll);
		assert!((centered - (10.5 * views::EXPLORER_ROW_HEIGHT - 150.0)).abs() < 0.01);
		assert_eq!(reveal_scroll_for_index(0, viewport, max_scroll), 0.0);
		assert_eq!(reveal_scroll_for_index(20, viewport, max_scroll), 500.0);
	}

	#[test]
	fn mouse_side_buttons_navigate_only_in_explorer() {
		assert!(matches!(
			mouse_navigation(UiMouseButton::Back, MainView::Explorer),
			Some(Command::GoBack)
		));
		assert!(matches!(
			mouse_navigation(UiMouseButton::Forward, MainView::Explorer),
			Some(Command::GoForward)
		));
		assert!(mouse_navigation(UiMouseButton::Back, MainView::Queue).is_none());
		assert!(mouse_navigation(UiMouseButton::Forward, MainView::Settings).is_none());
		assert!(mouse_navigation(UiMouseButton::Left, MainView::Explorer).is_none());
	}

	#[test]
	fn explorer_scroll_memory_restores_first_visible_item_per_source() {
		let local_album = ExplorerLocation::Local {
			root_id: "local".to_string(),
			relative: "Album".to_string(),
		};
		let local_root = ExplorerLocation::Local {
			root_id: "local".to_string(),
			relative: String::new(),
		};
		let local_other = ExplorerLocation::Local {
			root_id: "other".to_string(),
			relative: String::new(),
		};
		let remote = ExplorerLocation::WebDav {
			server_id: "remote".to_string(),
			url: "https://example.test/dav/".to_string(),
			crumbs: Vec::new(),
		};
		let mut memory = ExplorerScrollMemory::default();
		assert_eq!(memory.restore_scroll(&local_album), 0.0);
		assert_eq!(first_visible_explorer_index(0.0), 0);
		assert_eq!(
			first_visible_explorer_index(views::EXPLORER_ROW_HEIGHT * 4.0 + 1.0),
			4,
		);
		memory.remember(&local_album, 5);
		assert_eq!(
			memory.restore_scroll(&local_album),
			5.0 * views::EXPLORER_ROW_HEIGHT,
		);
		memory.remember(&local_other, 2);
		memory.remember(&remote, 7);
		assert_eq!(
			memory.restore_scroll(&local_other),
			2.0 * views::EXPLORER_ROW_HEIGHT,
		);
		assert_eq!(
			memory.restore_scroll(&remote),
			7.0 * views::EXPLORER_ROW_HEIGHT,
		);
		// A different folder in the same source must not inherit the old anchor.
		assert_eq!(memory.restore_scroll(&local_root), 0.0);
		memory.remember(&local_root, 3);
		assert_eq!(memory.restore_scroll(&local_album), 0.0);
		assert_eq!(
			memory.restore_scroll(&local_root),
			3.0 * views::EXPLORER_ROW_HEIGHT,
		);
	}

	#[test]
	fn explorer_scroll_memory_prunes_removed_sources() {
		use legato_engine::model::{LocalRoot, RemoteConfig};
		use std::path::PathBuf;

		let keep_local = ExplorerLocation::Local {
			root_id: "keep".to_string(),
			relative: String::new(),
		};
		let removed_local = ExplorerLocation::Local {
			root_id: "removed".to_string(),
			relative: String::new(),
		};
		let keep_remote = ExplorerLocation::WebDav {
			server_id: "keep".to_string(),
			url: "https://example.test/keep/".to_string(),
			crumbs: Vec::new(),
		};
		let removed_remote = ExplorerLocation::WebDav {
			server_id: "removed".to_string(),
			url: "https://example.test/removed/".to_string(),
			crumbs: Vec::new(),
		};
		let mut memory = ExplorerScrollMemory::default();
		memory.remember(&keep_local, 1);
		memory.remember(&removed_local, 2);
		memory.remember(&keep_remote, 3);
		memory.remember(&removed_remote, 4);
		let mut snapshot = AppSnapshot::default();
		snapshot.settings.local_roots.push(LocalRoot {
			id: "keep".to_string(),
			name: "Keep".to_string(),
			path: PathBuf::from("C:/Music"),
		});
		snapshot.settings.remotes.push(RemoteConfig {
			id: "keep".to_string(),
			name: "Keep".to_string(),
			url: "https://example.test/keep/".to_string(),
			folder: String::new(),
			username: String::new(),
		});
		memory.prune(&snapshot);
		assert!(memory.restore_scroll(&keep_local) > 0.0);
		assert!(memory.restore_scroll(&keep_remote) > 0.0);
		assert_eq!(memory.restore_scroll(&removed_local), 0.0);
		assert_eq!(memory.restore_scroll(&removed_remote), 0.0);
	}

	#[test]
	fn overscroll_curve_resists_and_round_trips_raw() {
		let limit = 80.0;
		let first = overscroll_from_raw(54.0, limit);
		let second = overscroll_from_raw(108.0, limit);
		assert!(first > 0.0 && first < 54.0 && first < limit);
		assert!(second > first && second < limit);
		assert!(overscroll_from_raw(10000.0, limit) <= limit);
		assert_eq!(overscroll_from_raw(-54.0, limit), -first);
		let raw = overscroll_raw(first, limit);
		assert!((raw - 54.0).abs() < 0.01);
		assert_eq!(overscroll_from_raw(0.0, limit), 0.0);
		assert_eq!(overscroll_limit(0.0), 0.0);
		assert!(overscroll_limit(500.0) > OVERSCROLL_MIN_LIMIT);
		assert!(overscroll_limit(500.0) < OVERSCROLL_MAX_LIMIT);
	}

	#[test]
	fn overscroll_rows_separate_and_stretch_from_pulled_edge() {
		let viewport = Rect::new(0.0, 0.0, 400.0, 400.0);
		let top_center = 25.0;
		let mid_center = 200.0;
		let bottom_center = 375.0;
		let top_row = overscroll_row(60.0, 80.0, viewport, top_center, 6.0);
		let mid_row = overscroll_row(60.0, 80.0, viewport, mid_center, 6.0);
		let bottom_row = overscroll_row(60.0, 80.0, viewport, bottom_center, 6.0);
		assert!(top_row.offset_y > mid_row.offset_y);
		assert!(mid_row.offset_y > bottom_row.offset_y);
		assert!(top_row.offset_y > 40.0);
		assert!(bottom_row.offset_y.abs() < 1.0);
		assert!(top_row.extra_height > mid_row.extra_height);
		assert!(mid_row.extra_height > bottom_row.extra_height);
		let bottom_edge = overscroll_row(-60.0, 80.0, viewport, bottom_center, 6.0);
		let top_edge = overscroll_row(-60.0, 80.0, viewport, top_center, 6.0);
		assert!(bottom_edge.offset_y < -40.0);
		assert!(top_edge.offset_y.abs() < 1.0);
		assert!(bottom_edge.extra_height > top_edge.extra_height);
		let base = Rect::new(0.0, 18.0, 100.0, 50.0);
		let deformed = apply_overscroll_row(base, top_row);
		let expected_y = base.y + top_row.offset_y - top_row.extra_height * 0.5;
		assert!((deformed.y - expected_y).abs() < 0.01);
		assert!((deformed.h - (base.h + top_row.extra_height)).abs() < 0.01);
	}

	#[test]
	fn overscroll_spring_returns_to_rest() {
		let mut offset = 60.0;
		let mut velocity = 0.0;
		for _ in 0..480 {
			let (next_offset, next_velocity) =
				overscroll_spring_step(offset, velocity, 1.0 / 120.0);
			offset = next_offset;
			velocity = next_velocity;
		}
		assert!(offset.abs() < 0.01);
		assert!(velocity.abs() < 0.05);
		offset = 0.0;
		velocity = -1200.0;
		let mut peak = 0.0_f32;
		for _ in 0..480 {
			let (next_offset, next_velocity) =
				overscroll_spring_step(offset, velocity, 1.0 / 120.0);
			offset = next_offset;
			velocity = next_velocity;
			peak = peak.min(offset);
		}
		assert!(peak < -10.0);
		assert!(peak > -40.0);
		assert!(offset.abs() < 0.01);
	}

	#[test]
	fn scrollbar_thumb_metrics_respect_viewport_and_bounds() {
		let (thumb, offset, travel) = scrollbar_thumb_metrics(400.0, 200.0, 0.0, 200.0);
		assert_eq!((thumb, offset, travel), (200.0, 0.0, 200.0));
		let (_, offset, _) = scrollbar_thumb_metrics(400.0, 200.0, 200.0, 200.0);
		assert_eq!(offset, 200.0);
		let (thumb, _, travel) = scrollbar_thumb_metrics(400.0, 10.0, 0.0, 1000.0);
		assert_eq!(thumb, 28.0);
		assert_eq!(travel, 372.0);
		let (thumb, _, travel) = scrollbar_thumb_metrics(20.0, 10.0, 0.0, 100.0);
		assert_eq!(thumb, 20.0);
		assert_eq!(travel, 0.0);
	}

	#[test]
	fn scrollbar_drag_maps_pointer_to_scroll_and_clamps() {
		assert_eq!(scrollbar_scroll_from_drag(100.0, 100.0, 200.0, 50.0, 1000.0), 0.0);
		assert_eq!(scrollbar_scroll_from_drag(250.0, 100.0, 200.0, 50.0, 1000.0), 500.0);
		assert_eq!(scrollbar_scroll_from_drag(350.0, 100.0, 200.0, 50.0, 1000.0), 1000.0);
		assert_eq!(scrollbar_scroll_from_drag(500.0, 100.0, 200.0, 50.0, 1000.0), 1000.0);
		assert_eq!(scrollbar_scroll_from_drag(250.0, 100.0, 0.0, 50.0, 1000.0), 0.0);
	}

	#[test]
	fn scrollbar_touch_hit_strip_surrounds_track() {
		let track = Rect::new(100.0, 20.0, 4.0, 200.0);
		let hit = scrollbar_touch_hit_rect(track);
		assert_eq!(hit.x, 91.0);
		assert_eq!(hit.w, 22.0);
		assert_eq!(hit.y, 12.0);
		assert_eq!(hit.h, 216.0);
		assert!(hit.contains(102.0, 120.0));
		assert!(hit.contains(102.0, 12.0));
		assert!(hit.contains(102.0, 228.0));
		assert!(!hit.contains(80.0, 120.0));
		assert!(!hit.contains(102.0, 11.0));
	}

	#[test]
	fn autoscroll_velocity_has_dead_zone_and_speed_cap() {
		assert_eq!(autoscroll_velocity(100.0, 100.0), 0.0);
		assert_eq!(autoscroll_velocity(108.0, 100.0), 0.0);
		assert_eq!(autoscroll_velocity(92.0, 100.0), 0.0);
		assert_eq!(autoscroll_velocity(120.0, 100.0), 12.0 * AUTOSCROLL_GAIN);
		assert_eq!(
			autoscroll_velocity(80.0, 100.0),
			-autoscroll_velocity(120.0, 100.0),
		);
		assert_eq!(autoscroll_velocity(1000.0, 100.0), AUTOSCROLL_MAX_SPEED);
		assert_eq!(autoscroll_velocity(-1000.0, 100.0), -AUTOSCROLL_MAX_SPEED);
	}

	#[test]
	fn explorer_index_reveal_eases_out_with_slight_overshoot() {
		assert!(explorer_index_reveal(0.0, true).abs() < 0.0001);
		assert!((explorer_index_reveal(1.0, true) - 1.0).abs() < 0.001);
		let mut peak = 0.0_f32;
		for index in 0..=1000 {
			let progress = index as f32 / 1000.0;
			peak = peak.max(explorer_index_reveal(progress, true));
		}
		assert!(peak > 1.03);
		assert!(peak < 1.15);
		assert_eq!(explorer_index_reveal(0.0, false), 0.0);
		assert_eq!(explorer_index_reveal(1.0, false), 1.0);
		assert!((explorer_index_reveal(0.5, false) - 0.5).abs() < 0.001);
		let mut previous = 0.0_f32;
		for index in 1..=100 {
			let progress = index as f32 / 100.0;
			let reveal = explorer_index_reveal(progress, false);
			assert!(reveal >= previous && reveal <= 1.0);
			previous = reveal;
		}
	}

	#[test]
	fn explorer_bubble_starts_flat_and_stretches_into_circle() {
		let center_x = 100.0;
		let center_y = 100.0;
		let diameter = EXPLORER_BUBBLE_RADIUS * 2.0;
		let fixed_right = center_x - EXPLORER_RAIL_WIDTH * 0.5 - EXPLORER_BUBBLE_GAP;
		let start = explorer_bubble_rect(center_x, center_y, 0.0, true);
		assert!(start.w.abs() < 0.001);
		assert!((start.h - diameter * EXPLORER_BUBBLE_FLAT_SCALE).abs() < 0.001);
		assert!((start.x + start.w - fixed_right).abs() < 0.001);
		let resting = explorer_bubble_rect(center_x, center_y, 1.0, true);
		assert!((resting.w - diameter).abs() < 0.001);
		assert!((resting.h - diameter).abs() < 0.001);
		assert!((resting.y + resting.h * 0.5 - center_y).abs() < 0.001);
		assert!((resting.x + resting.w - fixed_right).abs() < 0.001);
		let mut peak_width = 0.0_f32;
		for step in 0..=1000 {
			let progress = step as f32 / 1000.0;
			let rect = explorer_bubble_rect(center_x, center_y, progress, true);
			peak_width = peak_width.max(rect.w);
			assert!((rect.x + rect.w - fixed_right).abs() < 0.001);
			assert!((rect.y + rect.h * 0.5 - center_y).abs() < 0.001);
		}
		assert!(peak_width > diameter * 1.03);
		assert!(peak_width < diameter * 1.15);
		let mid = explorer_bubble_rect(center_x, center_y, 0.5, true);
		assert!(mid.w > mid.h);
		let closing = explorer_bubble_rect(center_x, center_y, 0.0, false);
		assert!(closing.w.abs() < 0.001);
		assert!((closing.x + closing.w - fixed_right).abs() < 0.001);
	}

	#[test]
	fn explorer_rail_width_stretches_with_overshoot() {
		let start = explorer_rail_width(10.0, 0.0, true);
		assert!((start - 10.0).abs() < 0.001);
		let resting = explorer_rail_width(10.0, 1.0, true);
		assert!((resting - EXPLORER_RAIL_WIDTH).abs() < 0.001);
		let mut peak = 0.0_f32;
		for step in 0..=1000 {
			let progress = step as f32 / 1000.0;
			peak = peak.max(explorer_rail_width(10.0, progress, true));
		}
		assert!(peak > EXPLORER_RAIL_WIDTH * 1.01);
		assert!(peak < EXPLORER_RAIL_WIDTH * 1.10);
		let closing = explorer_rail_width(10.0, 0.0, false);
		assert!((closing - 10.0).abs() < 0.001);
		let clamped = explorer_rail_width(4.0, 1.0, true);
		assert!((clamped - EXPLORER_RAIL_WIDTH).abs() < 0.001);
	}

	#[test]
	fn autoscroll_scroll_position_clamps_and_accumulates() {
		let advanced = autoscroll_scroll_position(100.0, 500.0, 0.1, 1000.0);
		assert!((advanced - 150.0).abs() < 0.001);
		assert_eq!(autoscroll_scroll_position(980.0, 500.0, 0.1, 1000.0), 1000.0);
		assert_eq!(autoscroll_scroll_position(20.0, -500.0, 0.1, 1000.0), 0.0);
		assert_eq!(autoscroll_scroll_position(100.0, 500.0, 0.1, 0.0), 0.0);
		assert_eq!(autoscroll_scroll_position(100.0, 500.0, 0.0, 1000.0), 100.0);
	}

	#[test]
	fn explorer_alphabet_sections_follow_row_order() {
		let entry = |name: &str| ExplorerEntry {
			name: name.to_string(),
			kind: ExplorerEntryKind::Track,
			location: None,
			track: None,
		};
		let entries = vec![
			entry("Apple"),
			entry("album"),
			entry("12 Monkeys"),
			entry("Banana"),
			entry("  "),
			entry("cherry"),
		];
		let sections = explorer_letter_sections(&entries);
		assert_eq!(
			sections,
			vec![
				ExplorerLetterSection { label: 'A', start_index: 0 },
				ExplorerLetterSection { label: '#', start_index: 2 },
				ExplorerLetterSection { label: 'B', start_index: 3 },
				ExplorerLetterSection { label: '#', start_index: 4 },
				ExplorerLetterSection { label: 'C', start_index: 5 },
			],
		);
		assert_eq!(explorer_active_section(&sections, 0.0, entries.len()), Some(0));
		assert_eq!(
			explorer_active_section(
				&sections,
				views::EXPLORER_ROW_HEIGHT * 2.0,
				entries.len(),
			),
			Some(1),
		);
		assert_eq!(
			explorer_active_section(
				&sections,
				views::EXPLORER_ROW_HEIGHT * 3.0,
				entries.len(),
			),
			Some(2),
		);
		assert_eq!(
			explorer_active_section(&sections, 10_000.0, entries.len()),
			Some(4),
		);
		assert_eq!(explorer_active_section(&sections, 0.0, 0), None);
	}

	#[test]
	fn explorer_letter_markers_stay_inside_track_and_ordered() {
		let sections: Vec<ExplorerLetterSection> = ('A'..='Z')
			. enumerate()
			. map(|(index, label)| ExplorerLetterSection {
				label,
				start_index: index * 4,
			})
			. collect();
		let track = Rect::new(100.0, 20.0, 4.0, 260.0);
		let markers = explorer_letter_markers(&sections, track, 200.0, 12.0, 5000.0);
		assert_eq!(markers.len(), sections.len());
		for pair in markers.windows(2) {
			assert!(pair[1].2 >= pair[0].2);
		}
		for (_, _, y) in &markers {
			assert!(*y >= track.y + 8.0);
			assert!(*y <= track.bottom() - 8.0);
		}
	}

	#[test]
	fn page_scrolling_targets_only_explorer_and_queue() {
		assert_eq!(page_scroll_target(MainView::Explorer), Some(ScrollTarget::Explorer));
		assert_eq!(page_scroll_target(MainView::Queue), Some(ScrollTarget::Queue));
		assert_eq!(page_scroll_target(MainView::Sources), None);
		assert_eq!(page_scroll_target(MainView::Settings), None);
	}

	#[test]
	fn page_scrolling_moves_one_viewport_and_clamps() {
		assert_eq!(page_scroll_position(0.0, 520.0, 900.0, true), 520.0);
		assert_eq!(page_scroll_position(520.0, 520.0, 900.0, true), 900.0);
		assert_eq!(page_scroll_position(900.0, 520.0, 900.0, false), 380.0);
		assert_eq!(page_scroll_position(380.0, 520.0, 900.0, false), 0.0);
		assert_eq!(page_scroll_position(0.0, 520.0, 0.0, true), 0.0);
	}

	#[test]
	fn pasted_text_drops_line_breaks_and_control_characters() {
		assert_eq!(sanitize_single_line_text("C:\\Music\r\n"), "C:\\Music");
		assert_eq!(sanitize_single_line_text("  /home/me/music\n"), "  /home/me/music");
		assert_eq!(
			sanitize_single_line_text("https://example.test/dav/\r\n"),
			"https://example.test/dav/",
		);
		assert_eq!(sanitize_single_line_text("line one\nline two\t"), "line oneline two");
		assert_eq!(sanitize_single_line_text("\r\n\t"), "");
	}

	#[test]
	fn pasted_text_preserves_spaces_unicode_and_symbols() {
		assert_eq!(sanitize_single_line_text("C:\\My Music\\café 🎵"), "C:\\My Music\\café 🎵");
		assert_eq!(sanitize_single_line_text("\"C:\\Music\" "), "\"C:\\Music\" ");
		assert_eq!(sanitize_single_line_text("p@ss word!"), "p@ss word!");
	}

	#[test]
	fn keep_awake_toggle_requires_support() {
		assert!(!toggled_keep_awake(false, false));
		assert!(!toggled_keep_awake(false, true));
		assert!(toggled_keep_awake(true, false));
		assert!(!toggled_keep_awake(true, true));
	}

	#[test]
	fn settings_tabs_center_and_clamp_when_scrollable() {
		let area = Rect::new(10.0, 0.0, 360.0, 800.0);
		assert_eq!(
			settings_tabs_start_x(area, 312.0, 0.0, false, true, 24.0),
			34.0,
		);
		assert_eq!(
			settings_tabs_start_x(area, 300.0, 0.0, false, true, 24.0),
			40.0,
		);
		assert_eq!(
			settings_tabs_start_x(area, 400.0, 30.0, true, true, 24.0),
			4.0,
		);
		assert_eq!(
			settings_tabs_start_x(area, 400.0, 0.0, false, false, 24.0),
			34.0,
		);
		assert_eq!(settings_tabs_max_scroll(300.0, 312.0), 0.0);
		assert_eq!(settings_tabs_max_scroll(400.0, 312.0), 88.0);
	}

	#[test]
	fn settings_tabs_scroll_selected_tab_into_view() {
		let kept = settings_tabs_reveal_scroll(0.0, 100.0, 320.0, 0.0, 90.0);
		assert_eq!(kept, 0.0);
		let revealed = settings_tabs_reveal_scroll(0.0, 100.0, 320.0, 280.0, 370.0);
		assert!((revealed - 58.0).abs() < 0.001);
		let clamped = settings_tabs_reveal_scroll(0.0, 100.0, 320.0, 360.0, 440.0);
		assert!((clamped - 100.0).abs() < 0.001);
		let reversed = settings_tabs_reveal_scroll(80.0, 100.0, 320.0, 20.0, 90.0);
		assert!((reversed - 12.0).abs() < 0.001);
		assert_eq!(settings_tabs_reveal_scroll(40.0, 0.0, 320.0, 0.0, 100.0), 0.0);
	}

	#[test]
	fn settings_tabs_scroll_reveal_eases_out() {
		assert_eq!(settings_tabs_animation_scroll(10.0, 60.0, 0.0), 10.0);
		assert_eq!(settings_tabs_animation_scroll(10.0, 60.0, 1.0), 60.0);
		let midpoint = settings_tabs_animation_scroll(10.0, 60.0, 0.5);
		assert!((midpoint - 53.75).abs() < 0.001);
		let early = settings_tabs_animation_scroll(10.0, 60.0, 0.25);
		let late = settings_tabs_animation_scroll(10.0, 60.0, 0.75);
		assert!(early > 10.0 + (60.0 - 10.0) * 0.25);
		assert!(late - midpoint < midpoint - early);
	}
}
