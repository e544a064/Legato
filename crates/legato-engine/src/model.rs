use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const APP_NAME: &str = "Legato";
pub const APP_VERSION: &str = match option_env!("LEGATO_VERSION") {
	Some(version) => version,
	None => env!("CARGO_PKG_VERSION"),
};
pub const KOOFR_WEBDAV_URL: &str = "https://app.koofr.net/dav/Koofr/";
pub const CACHE_LIMIT_CHOICES_MB: [u64; 5] = [256, 512, 1024, 2048, 4096];

const AUDIO_EXTENSIONS: [&str; 5] = ["flac", "mp3", "oga", "ogg", "wav"];

pub fn is_audio_file(name: &str) -> bool {
	let extension = (
		Path::new(name)
		. extension()
		. and_then(|value| value.to_str())
		. map(|value| value.to_ascii_lowercase())
	);
	extension.is_some_and(|value| AUDIO_EXTENSIONS.contains(&value.as_str()))
}

pub fn format_duration(ms: u64) -> String {
	let total_seconds = ms / 1000;
	let minutes = total_seconds / 60;
	let seconds = total_seconds % 60;
	format!("{minutes}:{seconds:02}")
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocalRoot {
	pub id: String,
	pub name: String,
	pub path: PathBuf,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteConfig {
	pub id: String,
	pub name: String,
	pub url: String,
	/// Optional folder inside the WebDAV server; empty means the URL as-is.
	#[serde(default)]
	pub folder: String,
	pub username: String,
}

impl RemoteConfig {
	/// Full URL of the configured source root, including `folder` when set.
	pub fn root_url(&self) -> Result<String, String> {
		crate::webdav::resolve_remote_root(&self.url, &self.folder)
	}
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Settings {
	pub local_roots: Vec<LocalRoot>,
	pub remotes: Vec<RemoteConfig>,
	pub output_device: Option<String>,
	pub cache_limit_mb: u64,
	pub cache_dir: Option<PathBuf>,
	#[serde(default = "default_loudness_normalization")]
	pub loudness_normalization: bool,
}

fn default_loudness_normalization() -> bool {
	true
}

impl Default for Settings {
	fn default() -> Self {
		Self {
			local_roots: Vec::new(),
			remotes: Vec::new(),
			output_device: None,
			cache_limit_mb: 1024,
			cache_dir: None,
			loudness_normalization: true,
		}
	}
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum TrackLocator {
	Local { path: PathBuf },
	WebDav { server_id: String, url: String },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Track {
	pub id: String,
	pub name: String,
	pub title: Option<String>,
	pub artist: Option<String>,
	pub album: Option<String>,
	pub duration_ms: Option<u64>,
	pub locator: TrackLocator,
}

impl Track {
	pub fn local(path: &Path) -> Self {
		let name = (
			path.file_name()
			. map(|value| value.to_string_lossy().into_owned())
			. unwrap_or_else(|| path.to_string_lossy().into_owned())
		);
		let id = format!("local:{}", path.to_string_lossy());
		Self {
			id,
			name,
			title: None,
			artist: None,
			album: None,
			duration_ms: None,
			locator: TrackLocator::Local { path: path.to_path_buf() },
		}
	}

	pub fn webdav(server_id: &str, url: &str, name: &str) -> Self {
		Self {
			id: format!("webdav:{server_id}:{url}"),
			name: name.to_string(),
			title: None,
			artist: None,
			album: None,
			duration_ms: None,
			locator: TrackLocator::WebDav {
				server_id: server_id.to_string(),
				url: url.to_string(),
			},
		}
	}

	pub fn is_remote(&self) -> bool {
		matches!(self.locator, TrackLocator::WebDav { .. })
	}

	/// Title shown for the track, preferring an embedded title tag.
	pub fn display_title(&self) -> &str {
		self.title
		. as_deref()
		. filter(|value| !value.trim().is_empty())
		. unwrap_or(&self.name)
	}

	/// Secondary line: artist when tagged, otherwise a short source description.
	pub fn display_subtitle(&self) -> &str {
		match self.artist.as_deref() {
			Some(value) if !value.trim().is_empty() => value,
			_ => match self.locator {
				TrackLocator::Local { .. } => "Local file",
				TrackLocator::WebDav { .. } => "WebDAV",
			},
		}
	}
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct QueueEntry {
	pub id: u64,
	pub track: Track,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum RepeatMode {
	#[default]
	Off,
	All,
	One,
}

impl RepeatMode {
	pub fn next(self) -> Self {
		match self {
			Self::Off => Self::All,
			Self::All => Self::One,
			Self::One => Self::Off,
		}
	}
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct QueueSnapshot {
	pub items: Vec<QueueEntry>,
	pub current_index: Option<usize>,
	pub shuffle: bool,
	pub repeat: RepeatMode,
}

impl QueueSnapshot {
	pub fn current(&self) -> Option<&QueueEntry> {
		self.current_index
		. and_then(|index| self.items.get(index))
	}

	pub fn next(&self) -> Option<&QueueEntry> {
		let current = self.current_index?;
		self.items.get(current + 1)
	}
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum PlaybackStatus {
	#[default]
	Stopped,
	Playing,
	Paused,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PlaybackState {
	pub status: PlaybackStatus,
	pub position_ms: u64,
	pub duration_ms: u64,
	pub volume: f32,
	pub muted: bool,
}

impl Default for PlaybackState {
	fn default() -> Self {
		Self {
			status: PlaybackStatus::Stopped,
			position_ms: 0,
			duration_ms: 0,
			volume: 0.8,
			muted: false,
		}
	}
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Crumb {
	pub name: String,
	pub url: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ExplorerLocation {
	Local {
		root_id: String,
		relative: String,
	},
	WebDav {
		server_id: String,
		url: String,
		crumbs: Vec<Crumb>,
	},
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SourceKey {
	Local(String),
	WebDav(String),
}

impl ExplorerLocation {
	pub fn source_key(&self) -> SourceKey {
		match self {
			Self::Local { root_id, .. } => SourceKey::Local(root_id.clone()),
			Self::WebDav { server_id, .. } => SourceKey::WebDav(server_id.clone()),
		}
	}

	pub fn local_root_id(&self) -> Option<&str> {
		match self {
			Self::Local { root_id, .. } => Some(root_id),
			Self::WebDav { .. } => None,
		}
	}

	pub fn webdav_server_id(&self) -> Option<&str> {
		match self {
			Self::Local { .. } => None,
			Self::WebDav { server_id, .. } => Some(server_id),
		}
	}
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ExplorerEntryKind {
	Folder,
	Track,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExplorerEntry {
	pub name: String,
	pub kind: ExplorerEntryKind,
	/// Set for folders; opening it navigates to this location.
	pub location: Option<ExplorerLocation>,
	/// Set for tracks.
	pub track: Option<Track>,
}

impl ExplorerEntry {
	pub fn folder(name: String, location: ExplorerLocation) -> Self {
		Self {
			name,
			kind: ExplorerEntryKind::Folder,
			location: Some(location),
			track: None,
		}
	}

	pub fn track(track: Track) -> Self {
		Self {
			name: track.name.clone(),
			kind: ExplorerEntryKind::Track,
			location: None,
			track: Some(track),
		}
	}
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Breadcrumb {
	pub name: String,
	pub location: Option<ExplorerLocation>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExplorerSnapshot {
	pub location: Option<ExplorerLocation>,
	pub title: String,
	pub breadcrumbs: Vec<Breadcrumb>,
	pub entries: Vec<ExplorerEntry>,
	pub loading: bool,
	pub error: Option<String>,
	pub can_go_back: bool,
	pub can_go_forward: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CacheInfo {
	pub dir: PathBuf,
	pub used_bytes: u64,
	pub limit_mb: u64,
	pub entries: usize,
}

impl Default for CacheInfo {
	fn default() -> Self {
		Self {
			dir: PathBuf::new(),
			used_bytes: 0,
			limit_mb: 1024,
			entries: 0,
		}
	}
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum NoticeKind {
	Info,
	Success,
	Error,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Notice {
	pub id: u64,
	pub kind: NoticeKind,
	pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AppSnapshot {
	pub revision: u64,
	pub queue: QueueSnapshot,
	pub playback: PlaybackState,
	pub explorer: ExplorerSnapshot,
	pub settings: Settings,
	pub audio_devices: Vec<String>,
	pub active_output_device: Option<String>,
	pub cache: CacheInfo,
	pub notice: Option<Notice>,
	pub version: String,
}

impl Default for AppSnapshot {
	fn default() -> Self {
		Self {
			revision: 0,
			queue: QueueSnapshot::default(),
			playback: PlaybackState::default(),
			explorer: ExplorerSnapshot::default(),
			settings: Settings::default(),
			audio_devices: Vec::new(),
			active_output_device: None,
			cache: CacheInfo::default(),
			notice: None,
			version: APP_VERSION.to_string(),
		}
	}
}

#[derive(Clone, Debug)]
pub enum Command {
	OpenLocation(ExplorerLocation),
	OpenSource(ExplorerLocation),
	GoBack,
	GoForward,
	RefreshExplorer,
	PlayNow { track: Track },
	PlayNext { track: Track },
	AddToQueue { track: Track },
	PlayQueueItem { queue_id: u64 },
	RemoveQueueItem { queue_id: u64 },
	MoveQueueItem { queue_id: u64, to_index: usize },
	ClearQueue,
	PlayPause,
	Next,
	Previous,
	Seek { position_ms: u64 },
	SetVolume { volume: f32 },
	ToggleMute,
	SetLoudnessNormalization { enabled: bool },
	ToggleShuffle,
	CycleRepeat,
	AddLocalRoot { path: String },
	RemoveLocalRoot { id: String },
	SaveRemote {
		id: Option<String>,
		name: String,
		url: String,
		folder: String,
		username: String,
		password: String,
	},
	RemoveRemote { id: String },
	TestRemote {
		id: Option<String>,
		name: String,
		url: String,
		folder: String,
		username: String,
		password: String,
	},
	SetOutputDevice { name: String },
	SetCacheLimit { limit_mb: u64 },
	SetCacheDir { path: Option<String> },
	DismissNotice { id: u64 },
	Shutdown,
}

/// Convenience map of remote credentials held in memory for the current session.
pub type PasswordMap = HashMap<String, String>;
