use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use url::Url;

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
pub struct SafRoot {
	pub id: String,
	pub name: String,
	pub tree_uri: String,
	pub document_id: String,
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
	#[serde(default)]
	pub saf_roots: Vec<SafRoot>,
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
			saf_roots: Vec::new(),
		}
	}
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum TrackLocator {
	Local { path: PathBuf },
	WebDav { server_id: String, url: String },
	Saf {
		root_id: String,
		document_id: String,
		uri: String,
		folder: Vec<SafSegment>,
	},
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

	pub fn saf(
		root_id: &str,
		document_id: &str,
		uri: &str,
		name: &str,
		folder: Vec<SafSegment>,
	) -> Self {
		Self {
			id: format!("saf:{uri}"),
			name: name.to_string(),
			title: None,
			artist: None,
			album: None,
			duration_ms: None,
			locator: TrackLocator::Saf {
				root_id: root_id.to_string(),
				document_id: document_id.to_string(),
				uri: uri.to_string(),
				folder,
			},
		}
	}

	pub fn is_remote(&self) -> bool {
		matches!(self.locator, TrackLocator::WebDav { .. })
	}

	/// The explorer folder containing this track, if its source is still configured.
	pub fn explorer_location(&self, settings: &Settings) -> Result<ExplorerLocation, String> {
		match &self.locator {
			TrackLocator::Local { path } => local_track_explorer_location(path, settings),
			TrackLocator::WebDav { server_id, url } => {
				webdav_track_explorer_location(server_id, url, settings)
			}
			TrackLocator::Saf { root_id, folder, .. } => {
				if settings.saf_roots.iter().any(|root| &root.id == root_id) {
					Ok(ExplorerLocation::Saf {
						root_id: root_id.clone(),
						segments: folder.clone(),
					})
				} else {
					Err("This track's folder is no longer in Local.".to_string())
				}
			}
		}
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
				TrackLocator::Local { .. } | TrackLocator::Saf { .. } => "Local file",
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
	PauseAfterCurrent,
}

impl RepeatMode {
	pub fn next(self) -> Self {
		match self {
			Self::Off => Self::All,
			Self::All => Self::One,
			Self::One => Self::PauseAfterCurrent,
			Self::PauseAfterCurrent => Self::Off,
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

fn local_track_explorer_location(
	path: &Path,
	settings: &Settings,
) -> Result<ExplorerLocation, String> {
	let mut best: Option<(&LocalRoot, PathBuf)> = None;
	for root in &settings.local_roots {
		let Ok(relative) = path.strip_prefix(&root.path) else {
			continue;
		};
		if relative.as_os_str().is_empty() {
			continue;
		}
		let root_depth = root.path.components().count();
		let replace = best.as_ref().is_none_or(|(current, _)| {
			root_depth > current.path.components().count()
		});
		if replace {
			best = Some((root, relative.to_path_buf()));
		}
	}
	let Some((root, relative)) = best else {
		return Err("This track's folder is no longer in Local.".to_string());
	};
	let parent = relative.parent().unwrap_or(Path::new(""));
	let parts: Vec<String> = (
		parent
		. components()
		. filter_map(|component| match component {
			Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
			_ => None,
		})
		. collect()
	);
	Ok(ExplorerLocation::Local {
		root_id: root.id.clone(),
		relative: parts.join("/"),
	})
}

fn webdav_track_explorer_location(
	server_id: &str,
	track_url: &str,
	settings: &Settings,
) -> Result<ExplorerLocation, String> {
	let Some(remote) = (
		settings
		. remotes
		. iter()
		. find(|remote| remote.id == server_id)
	) else {
		return Err("This track's WebDAV connection is no longer configured.".to_string());
	};
	let root_url = remote.root_url()?;
	let root = (
		Url::parse(&root_url)
		. map_err(|_| "That WebDAV address is not valid.".to_string())?
	);
	let mut track = (
		Url::parse(track_url)
		. map_err(|_| "That track address is not valid.".to_string())?
	);
	if (
		track.scheme() != root.scheme()
		|| track.host_str() != root.host_str()
		|| track.port_or_known_default() != root.port_or_known_default()
		|| !track.path().starts_with(root.path())
		|| track.path() == root.path()
	) {
		return Err("This track is outside the configured WebDAV source.".to_string());
	}
	track.set_query(None);
	track.set_fragment(None);
	{
		let mut segments = (
			track
			. path_segments_mut()
			. map_err(|_| "That WebDAV track address cannot be used as a folder.".to_string())?
		);
		segments.pop_if_empty();
		segments.pop();
		segments.push("");
	}
	let parent_url = track.to_string();
	let relative = track.path().strip_prefix(root.path()).unwrap_or("");
	let mut crumbs = vec![Crumb {
		name: remote.name.clone(),
		url: root_url.clone(),
	}];
	let mut crumb_url = root;
	for segment in relative.split('/').filter(|part| !part.is_empty()) {
		let name = crate::webdav::percent_decode(segment);
		let mut next = crumb_url.clone();
		{
			let mut segments = (
				next
				. path_segments_mut()
				. map_err(|_| "That WebDAV track address cannot be used as a folder.".to_string())?
			);
			segments.pop_if_empty();
			segments.push(&name);
			segments.push("");
		}
		crumb_url = next;
		crumbs.push(Crumb {
			name,
			url: crumb_url.to_string(),
		});
	}
	Ok(ExplorerLocation::WebDav {
		server_id: server_id.to_string(),
		url: parent_url,
		crumbs,
	})
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Crumb {
	pub name: String,
	pub url: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SafSegment {
	pub name: String,
	pub document_id: String,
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
	Saf {
		root_id: String,
		segments: Vec<SafSegment>,
	},
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SourceKey {
	Local(String),
	WebDav(String),
	Saf(String),
}

impl ExplorerLocation {
	pub fn source_key(&self) -> SourceKey {
		match self {
			Self::Local { root_id, .. } => SourceKey::Local(root_id.clone()),
			Self::WebDav { server_id, .. } => SourceKey::WebDav(server_id.clone()),
			Self::Saf { root_id, .. } => SourceKey::Saf(root_id.clone()),
		}
	}

	pub fn local_root_id(&self) -> Option<&str> {
		match self {
			Self::Local { root_id, .. } => Some(root_id),
			Self::WebDav { .. } | Self::Saf { .. } => None,
		}
	}

	pub fn webdav_server_id(&self) -> Option<&str> {
		match self {
			Self::Local { .. } | Self::Saf { .. } => None,
			Self::WebDav { server_id, .. } => Some(server_id),
		}
	}

	pub fn saf_root_id(&self) -> Option<&str> {
		match self {
			Self::Saf { root_id, .. } => Some(root_id),
			Self::Local { .. } | Self::WebDav { .. } => None,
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
	pub back_location: Option<ExplorerLocation>,
	/// Increments whenever a new explorer load starts or the explorer resets.
	pub sequence: u64,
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
	GoParent,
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
	AddSafRoot { uri: String },
	RemoveSafRoot { id: String },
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

#[cfg(test)]
mod tests {
	use super::*;

	fn settings_with_root(path: &str) -> Settings {
		Settings {
			local_roots: vec![LocalRoot {
				id: "music".to_string(),
				name: "Music".to_string(),
				path: PathBuf::from(path),
			}],
			..Settings::default()
		}
	}

	#[test]
	fn local_track_resolves_to_containing_folder_in_deepest_root() {
		let mut settings = settings_with_root("C:/Music");
		settings.local_roots.push(LocalRoot {
			id: "album".to_string(),
			name: "Album".to_string(),
			path: PathBuf::from("C:/Music/Album"),
		});
		let track = Track::local(Path::new("C:/Music/Album/Disc 1/Track.wav"));
		assert_eq!(
			track.explorer_location(&settings).unwrap(),
			ExplorerLocation::Local {
				root_id: "album".to_string(),
				relative: "Disc 1".to_string(),
			},
		);
		let root_track = Track::local(Path::new("C:/Music/Track.wav"));
		assert_eq!(
			root_track.explorer_location(&settings).unwrap(),
			ExplorerLocation::Local {
				root_id: "music".to_string(),
				relative: String::new(),
			},
		);
	}

	#[test]
	fn local_track_outside_configured_roots_is_unavailable() {
		let settings = settings_with_root("C:/Music");
		let outside = Track::local(Path::new("C:/Other/Track.wav"));
		assert!(outside.explorer_location(&settings).is_err());
		let removed = Track::local(Path::new("C:/Music/Track.wav"));
		assert!(removed.explorer_location(&Settings::default()).is_err());
	}

	#[test]
	fn webdav_track_resolves_parent_and_builds_decoded_crumbs_inside_scoped_root() {
		let settings = Settings {
			remotes: vec![RemoteConfig {
				id: "dav".to_string(),
				name: "Music".to_string(),
				url: "https://example.test/dav/".to_string(),
				folder: "Music".to_string(),
				username: "user".to_string(),
			}],
			..Settings::default()
		};
		let track = Track::webdav(
			"dav",
			"https://example.test/dav/Music/Album%20One/Track%20One.wav",
			"Track One.wav",
		);
		let location = track.explorer_location(&settings).unwrap();
		assert_eq!(
			location,
			ExplorerLocation::WebDav {
				server_id: "dav".to_string(),
				url: "https://example.test/dav/Music/Album%20One/".to_string(),
				crumbs: vec![
					Crumb {
						name: "Music".to_string(),
						url: "https://example.test/dav/Music/".to_string(),
					},
					Crumb {
						name: "Album One".to_string(),
						url: "https://example.test/dav/Music/Album%20One/".to_string(),
					},
				],
			},
		);
	}

	#[test]
	fn webdav_track_outside_configured_source_or_missing_remote_is_unavailable() {
		let settings = Settings {
			remotes: vec![RemoteConfig {
				id: "dav".to_string(),
				name: "Music".to_string(),
				url: "https://example.test/dav/".to_string(),
				folder: "Music".to_string(),
				username: "user".to_string(),
			}],
			..Settings::default()
		};
		let outside = Track::webdav(
			"dav",
			"https://example.test/dav/Other/Track.wav",
			"Track.wav",
		);
		assert!(outside.explorer_location(&settings).is_err());
		let missing_remote = Track::webdav(
			"gone",
			"https://example.test/dav/Music/Track.wav",
			"Track.wav",
		);
		assert!(missing_remote.explorer_location(&settings).is_err());
	}
}
