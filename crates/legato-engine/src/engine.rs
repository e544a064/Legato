use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;

use crate::audio::{
	AudioBackend,
	AudioCommand,
	AudioPlan,
	AudioSignal,
	AudioSignalSink,
	PlanItem,
	StreamSource,
	spawn_audio_thread,
};
use crate::audio::decoder::MediaInput;
use crate::cache::{
	CacheDownloadOutcome,
	CacheManager,
	MAX_CACHE_LIMIT_MB,
	MIN_CACHE_LIMIT_MB,
	download_to_cache,
};
use crate::documents::{DocumentProvider, UnsupportedDocumentProvider};
use crate::loudness::{
	LoudnessAnalysis,
	LoudnessCache,
	analyze_media,
};
use crate::model::{
	APP_VERSION,
	AppSnapshot,
	Breadcrumb,
	CacheInfo,
	Command,
	Crumb,
	ExplorerEntry,
	ExplorerEntryKind,
	ExplorerLocation,
	ExplorerSnapshot,
	LocalRoot,
	Notice,
	NoticeKind,
	PlaybackState,
	PlaybackStatus,
	QueueEntry,
	RemoteConfig,
	RepeatMode,
	SafRoot,
	SafSegment,
	Settings,
	SourceKey,
	Track,
	TrackLocator,
	is_audio_file,
};
use crate::queue::Queue;
use crate::secrets::{KeyringStore, SecretStore, remote_secret_key};
use crate::webdav;

const NOTICE_LIFETIME: Duration = Duration::from_secs(6);
const TICK_INTERVAL: Duration = Duration::from_millis(100);
const POSITION_EMIT_STEP_MS: u64 = 200;
const CACHE_PREFETCH_AHEAD: usize = 3;
const LOUDNESS_WORKERS: usize = 2;

#[derive(Clone)]
pub struct EngineConfig {
	pub data_dir: PathBuf,
	pub cache_dir: PathBuf,
	pub secret_store: Arc<dyn SecretStore>,
	pub documents: Arc<dyn DocumentProvider>,
}

impl EngineConfig {
	pub fn native() -> Self {
		let base = directories::BaseDirs::new();
		let executable_dir = (
			std::env::current_exe()
			. ok()
			. and_then(|path| path.parent().map(Path::to_path_buf))
		);
		#[cfg(target_os = "linux")]
		let appimage_path = (
			std::env::var_os("APPIMAGE")
			. filter(|value| !value.is_empty())
			. map(PathBuf::from)
			. filter(|path| path.is_absolute())
		);
		#[cfg(not(target_os = "linux"))]
		let appimage_path: Option<PathBuf> = None;
		let portable_base = portable_base_dir(
			executable_dir.as_deref(),
			appimage_path.as_deref(),
		);
		// Optional overrides make isolated test profiles and development
		// launches possible without touching the user's real Legato data.
		let data_override = (
			std::env::var_os("LEGATO_DATA_DIR")
			. filter(|value| !value.is_empty())
			. map(PathBuf::from)
		);
		let cache_override = (
			std::env::var_os("LEGATO_CACHE_DIR")
			. filter(|value| !value.is_empty())
			. map(PathBuf::from)
		);
		let (data_dir, cache_dir) = resolve_native_paths(
			portable_base.as_deref(),
			data_override,
			cache_override,
			base.as_ref().map(|dirs| dirs.data_dir().to_path_buf()),
			base.as_ref().map(|dirs| dirs.cache_dir().to_path_buf()),
		);
		Self {
			data_dir,
			cache_dir,
			secret_store: Arc::new(KeyringStore::new("Legato")),
			documents: Arc::new(UnsupportedDocumentProvider),
		}
	}

	pub fn for_tests(
		data_dir: PathBuf,
		cache_dir: PathBuf,
		secret_store: Arc<dyn SecretStore>,
	) -> Self {
		Self {
			data_dir,
			cache_dir,
			secret_store,
			documents: Arc::new(UnsupportedDocumentProvider),
		}
	}

	pub fn with_documents(mut self, documents: Arc<dyn DocumentProvider>) -> Self {
		self.documents = documents;
		self
	}
}

// AppImages mount the executable under a fresh temporary directory on every
// launch. Portable markers must be looked up beside the outer .AppImage file
// so the resolved data folder stays stable between runs.
pub(crate) fn portable_base_dir(
	executable_dir: Option<&Path>,
	appimage_path: Option<&Path>,
) -> Option<PathBuf> {
	appimage_path
	. filter(|path| path.is_absolute())
	. and_then(Path::parent)
	. map(Path::to_path_buf)
	. or_else(|| executable_dir.map(Path::to_path_buf))
}

fn portable_data_dir(executable_dir: Option<&Path>) -> Option<PathBuf> {
	executable_dir
	. filter(|dir| dir.join("portable.txt").is_file())
	. map(|dir| dir.join("data"))
}

pub(crate) fn resolve_native_paths(
	executable_dir: Option<&Path>,
	data_override: Option<PathBuf>,
	cache_override: Option<PathBuf>,
	platform_data_dir: Option<PathBuf>,
	platform_cache_dir: Option<PathBuf>,
) -> (PathBuf, PathBuf) {
	let portable_data = portable_data_dir(executable_dir);
	let use_local_cache = data_override.is_some() || portable_data.is_some();
	let data_dir = data_override
	. or(portable_data)
	. or_else(|| platform_data_dir.map(|dir| dir.join("Legato")))
	. unwrap_or_else(|| PathBuf::from(".legato"));
	let default_cache_dir = if use_local_cache {
		data_dir.join("cache")
	} else {
		platform_cache_dir
		. map(|dir| dir.join("Legato").join("cache"))
		. unwrap_or_else(|| data_dir.join("cache"))
	};
	let cache_dir = cache_override.unwrap_or(default_cache_dir);
	(data_dir, cache_dir)
}

#[derive(Clone)]
pub struct EngineHandle {
	commands: UnboundedSender<Command>,
	latest: Arc<Mutex<Arc<AppSnapshot>>>,
}

impl EngineHandle {
	pub fn send(&self, command: Command) {
		let _ = self.commands.send(command);
	}

	pub fn latest(&self) -> Arc<AppSnapshot> {
		self
		. latest
		. lock()
		. unwrap_or_else(|poisoned| poisoned.into_inner())
		. clone()
	}

	pub fn shutdown(&self) {
		self.send(Command::Shutdown);
	}
}

pub fn spawn(
	config: EngineConfig,
	on_snapshot: impl Fn(Arc<AppSnapshot>) + Send + Sync + 'static,
) -> EngineHandle {
	spawn_internal(config, None, on_snapshot)
}

fn spawn_internal(
	config: EngineConfig,
	audio_override: Option<Arc<dyn AudioBackend>>,
	on_snapshot: impl Fn(Arc<AppSnapshot>) + Send + Sync + 'static,
) -> EngineHandle {
	let (signal_tx, signal_rx) = unbounded_channel();
	spawn_with_channel(config, audio_override, on_snapshot, signal_tx, signal_rx)
}

fn spawn_with_channel(
	config: EngineConfig,
	audio_override: Option<Arc<dyn AudioBackend>>,
	on_snapshot: impl Fn(Arc<AppSnapshot>) + Send + Sync + 'static,
	signal_tx: UnboundedSender<Signal>,
	signal_rx: UnboundedReceiver<Signal>,
) -> EngineHandle {
	let (command_tx, command_rx) = unbounded_channel();
	let latest = Arc::new(Mutex::new(Arc::new(AppSnapshot::default())));
	let handle = EngineHandle {
		commands: command_tx,
		latest: latest.clone(),
	};
	let callback: Arc<dyn Fn(Arc<AppSnapshot>) + Send + Sync> = Arc::new(on_snapshot);
	let spawn_result = (
		std::thread::Builder::new()
		. name("legato-engine".to_string())
		. spawn(move || {
			let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
				Ok(runtime) => runtime,
				Err(error) => {
					log::error!("could not create the engine runtime: {error}");
					return;
				}
			};
			runtime.block_on(async move {
				let mut engine = (
					Engine::new(
						config,
						signal_tx,
						callback,
						latest,
						audio_override,
					)
					. await
				);
				engine.emit();
				engine.run(command_rx, signal_rx).await;
				engine.shutdown();
			});
		})
	);
	if let Err(error) = spawn_result {
		log::error!("could not start the engine thread: {error}");
	}
	handle
}

#[cfg(test)]
pub(crate) fn spawn_with_signals_for_tests(
	config: EngineConfig,
	audio: Arc<dyn AudioBackend>,
	on_snapshot: impl Fn(Arc<AppSnapshot>) + Send + Sync + 'static,
) -> (EngineHandle, UnboundedSender<Signal>) {
	let (signal_tx, signal_rx) = unbounded_channel();
	let handle = spawn_with_channel(config, Some(audio), on_snapshot, signal_tx.clone(), signal_rx);
	(handle, signal_tx)
}

pub(crate) enum Signal {
	ExplorerLoaded {
		seq: u64,
		result: Result<Vec<ExplorerEntry>, String>,
	},
	Audio(AudioSignal),
	RemoteTested {
		label: String,
		result: Result<(), String>,
	},
	CacheFinished {
		job_id: u64,
		queue_id: u64,
		key: String,
		path: PathBuf,
		result: Result<CacheDownloadOutcome, String>,
	},
	LoudnessAnalyzed {
		key: String,
		fingerprint: String,
		result: Result<LoudnessAnalysis, String>,
	},
}

struct LoudnessJob {
	key: String,
	fingerprint: String,
	input: MediaInput,
	name_hint: String,
}

enum ListRequest {
	Local {
		root_id: String,
		root_path: PathBuf,
		relative: String,
	},
	Saf {
		root_id: String,
		tree_uri: String,
		parent_document_id: String,
		parent_segments: Vec<SafSegment>,
		documents: Arc<dyn DocumentProvider>,
	},
	WebDav {
		server_id: String,
		url: String,
		username: String,
		password: String,
		crumbs: Vec<Crumb>,
	},
}

struct NoticeState {
	notice: Notice,
	created: Instant,
}

struct ActiveCacheJob {
	id: u64,
	key: String,
	path: PathBuf,
	cancel: oneshot::Sender<()>,
}

struct PrefetchSlot {
	queue_id: u64,
	key: String,
	path: PathBuf,
	track: Track,
	is_current: bool,
}

struct Engine {
	signal_tx: UnboundedSender<Signal>,
	on_snapshot: Arc<dyn Fn(Arc<AppSnapshot>) + Send + Sync>,
	latest: Arc<Mutex<Arc<AppSnapshot>>>,
	secret_store: Arc<dyn SecretStore>,
	documents: Arc<dyn DocumentProvider>,
	audio: Arc<dyn AudioBackend>,

	settings_path: PathBuf,
	queue_path: PathBuf,
	loudness_path: PathBuf,
	default_cache_dir: PathBuf,
	settings: Settings,
	queue: Queue,
	passwords: HashMap<String, String>,
	password_errors: HashMap<String, String>,
	cache: CacheManager,
	cache_info: CacheInfo,
	cache_job: Option<ActiveCacheJob>,
	cache_skipped: HashSet<String>,
	cache_job_id: u64,
	loudness: LoudnessCache,
	loudness_pending: std::collections::VecDeque<LoudnessJob>,
	loudness_scheduled: HashSet<String>,
	loudness_running: usize,

	playback: PlaybackState,
	session_counter: u64,
	active_audio_session: Option<u64>,
	current_start_frame: u64,
	position_base_ms: u64,
	awaiting_start: bool,
	audio_devices: Vec<String>,
	active_output_device: Option<String>,

	explorer_location: Option<ExplorerLocation>,
	source_locations: HashMap<SourceKey, ExplorerLocation>,
	explorer_title: String,
	explorer_breadcrumbs: Vec<Breadcrumb>,
	explorer_entries: Vec<ExplorerEntry>,
	explorer_loading: bool,
	explorer_error: Option<String>,
	explorer_seq: u64,
	back_stack: Vec<ExplorerLocation>,
	forward_stack: Vec<ExplorerLocation>,

	notice: Option<NoticeState>,
	notice_id: u64,
	startup_warning: Option<String>,
	revision: u64,
	last_emitted_position_ms: u64,
}

impl Engine {
	async fn new(
		config: EngineConfig,
		signal_tx: UnboundedSender<Signal>,
		on_snapshot: Arc<dyn Fn(Arc<AppSnapshot>) + Send + Sync>,
		latest: Arc<Mutex<Arc<AppSnapshot>>>,
		audio_override: Option<Arc<dyn AudioBackend>>,
	) -> Self {
		let data_dir = config.data_dir.clone();
		let settings_path = data_dir.join("settings.json");
		let queue_path = data_dir.join("queue.json");
		let loudness_path = data_dir.join("loudness.json");
		let mut startup_warning: Option<String> = None;
		if let Err(error) = std::fs::create_dir_all(&data_dir) {
			let message = format!("Could not create data folder {}: {error}", data_dir.display());
			log::warn!("{message}");
			startup_warning = Some(message);
		}
		let settings = match load_json::<Settings>(&settings_path) {
			Ok(Some(settings)) => settings,
			Ok(None) => Settings::default(),
			Err(error) => {
				startup_warning.get_or_insert_with(
					|| format!("Could not read settings.json: {error}"),
				);
				Settings::default()
			}
		};
		let queue = match load_json::<crate::queue::PersistedQueue>(&queue_path) {
			Ok(Some(persisted)) => Queue::from_persisted(persisted),
			Ok(None) => Queue::default(),
			Err(error) => {
				startup_warning.get_or_insert_with(
					|| format!("Could not read queue.json: {error}"),
				);
				Queue::default()
			}
		};
		let loudness = match load_json::<LoudnessCache>(&loudness_path) {
			Ok(Some(cache)) => cache,
			Ok(None) => LoudnessCache::default(),
			Err(error) => {
				log::warn!("could not read loudness.json: {error}");
				LoudnessCache::default()
			}
		};
		let cache_dir = settings.cache_dir.clone().unwrap_or_else(|| config.cache_dir.clone());
		let cache = CacheManager::new(cache_dir, settings.cache_limit_mb);
		if let Err(error) = cache.ensure_dir() {
			startup_warning.get_or_insert(error);
		}
		cache.cleanup_partials();
		let mut passwords = HashMap::new();
		let mut password_errors = HashMap::new();
		for remote in &settings.remotes {
			match config.secret_store.get(&remote_secret_key(&remote.id)) {
				Ok(Some(password)) => {
					passwords.insert(remote.id.clone(), password);
				}
				Ok(None) => {}
				Err(error) => {
					startup_warning.get_or_insert(
						format!("Could not read the stored password for {}: {error}", remote.name),
					);
					password_errors.insert(remote.id.clone(), error);
				}
			}
		}

		let audio: Arc<dyn AudioBackend> = match audio_override {
			Some(audio) => audio,
			None => {
				let sink_tx = signal_tx.clone();
				let sink: AudioSignalSink = Arc::new(move |signal| {
					let _ = sink_tx.send(Signal::Audio(signal));
				});
				Arc::new(spawn_audio_thread(
					sink,
					settings.output_device.clone(),
					config.documents.clone(),
					Some(data_dir.clone().join("audio-diagnostics.log")),
				))
			}
		};

		let mut playback = PlaybackState::default();
		if let Some(current) = queue.current() {
			playback.duration_ms = current.track.duration_ms.unwrap_or(0);
		}
		audio.set_muted(playback.muted);
		audio.set_volume(playback.volume);
		audio.set_paused(true);

		let mut engine = Self {
			signal_tx,
			on_snapshot,
			latest,
			secret_store: config.secret_store.clone(),
			documents: config.documents.clone(),
			audio,
			settings_path,
			queue_path,
			loudness_path,
			default_cache_dir: config.cache_dir,
			settings,
			queue,
			passwords,
			password_errors,
			cache,
			cache_info: CacheInfo::default(),
			cache_job: None,
			cache_skipped: HashSet::new(),
			cache_job_id: 0,
			loudness,
			loudness_pending: std::collections::VecDeque::new(),
			loudness_scheduled: HashSet::new(),
			loudness_running: 0,
			playback,
			session_counter: 0,
			active_audio_session: None,
			current_start_frame: 0,
			position_base_ms: 0,
			awaiting_start: true,
			audio_devices: Vec::new(),
			active_output_device: None,
			explorer_location: None,
			source_locations: HashMap::new(),
			explorer_title: String::new(),
			explorer_breadcrumbs: Vec::new(),
			explorer_entries: Vec::new(),
			explorer_loading: false,
			explorer_error: None,
			explorer_seq: 0,
			back_stack: Vec::new(),
			forward_stack: Vec::new(),
			notice: None,
			notice_id: 0,
			startup_warning,
			revision: 0,
			last_emitted_position_ms: 0,
		};
		engine.refresh_cache_info();
		engine.refresh_cache_prefetch();
		engine.schedule_queue_loudness();
		if let Some(warning) = engine.startup_warning.take() {
			engine.notify(NoticeKind::Error, warning);
		}
		engine
	}

	fn shutdown(&mut self) {
		self.audio.shutdown();
	}

	async fn run(
		&mut self,
		mut commands: UnboundedReceiver<Command>,
		mut signals: UnboundedReceiver<Signal>,
	) {
		let mut ticker = tokio::time::interval(TICK_INTERVAL);
		ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
		loop {
			tokio::select! {
				command = commands.recv() => {
					match command {
						Some(Command::Shutdown) | None => break,
						Some(command) => self.handle_command(command).await,
					}
				}
				signal = signals.recv() => {
					match signal {
						Some(signal) => self.handle_signal(signal),
						None => break,
					}
				}
				_ = ticker.tick() => self.handle_tick(),
			}
		}
	}

	fn notify(&mut self, kind: NoticeKind, message: impl Into<String>) {
		let message = message.into();
		log::info!("notice {kind:?}: {message}");
		self.notice_id += 1;
		self.notice = Some(NoticeState {
			notice: Notice {
				id: self.notice_id,
				kind,
				message,
			},
			created: Instant::now(),
		});
	}

	fn refresh_cache_info(&mut self) {
		let (used_bytes, entries) = self.cache.stats();
		self.cache_info = CacheInfo {
			dir: self.cache.dir().to_path_buf(),
			used_bytes,
			limit_mb: self.settings.cache_limit_mb,
			entries,
		};
	}

	fn emit(&mut self) {
		self.tick_position();
		self.refresh_cache_info();
		self.revision += 1;
		let snapshot = Arc::new(AppSnapshot {
			revision: self.revision,
			queue: self.queue.snapshot(),
			playback: self.playback.clone(),
			explorer: ExplorerSnapshot {
				location: self.explorer_location.clone(),
				title: self.explorer_title.clone(),
				breadcrumbs: self.explorer_breadcrumbs.clone(),
				entries: self.explorer_entries.clone(),
				loading: self.explorer_loading,
				error: self.explorer_error.clone(),
				can_go_back: !self.back_stack.is_empty(),
				can_go_forward: !self.forward_stack.is_empty(),
				back_location: self.back_stack.last().cloned(),
				sequence: self.explorer_seq,
			},
			settings: self.settings.clone(),
			audio_devices: self.audio_devices.clone(),
			active_output_device: self.active_output_device.clone(),
			cache: self.cache_info.clone(),
			notice: self.notice.as_ref().map(|state| state.notice.clone()),
			version: APP_VERSION.to_string(),
		});
		self.last_emitted_position_ms = snapshot.playback.position_ms;
		{
			let mut latest = self.latest.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
			*latest = snapshot.clone();
		}
		(self.on_snapshot)(snapshot);
	}

	fn tick_position(&mut self) {
		if (
			self.playback.status != PlaybackStatus::Playing
			|| self.awaiting_start
			|| self.active_audio_session.is_none()
		) {
			return;
		}
		let rate = self.audio.sample_rate().max(1) as u64;
		let played = self.audio.played_frames();
		let delta_frames = played.saturating_sub(self.current_start_frame);
		let delta_ms = delta_frames.saturating_mul(1000) / rate;
		let mut position = self.position_base_ms.saturating_add(delta_ms);
		if self.playback.duration_ms > 0 {
			position = position.min(self.playback.duration_ms);
		}
		self.playback.position_ms = position;
	}

	fn handle_tick(&mut self) {
		let previous_position = self.playback.position_ms;
		self.tick_position();
		let mut changed = false;
		if let Some(state) = &self.notice {
			if state.created.elapsed() >= NOTICE_LIFETIME {
				self.notice = None;
				changed = true;
			}
		}
		if (
			self.playback.status == PlaybackStatus::Playing
			&& self.playback.position_ms.abs_diff(
				self.last_emitted_position_ms,
			) >= POSITION_EMIT_STEP_MS
			&& self.playback.position_ms != previous_position
		) {
			changed = true;
		}
		if changed {
			self.emit();
		}
	}

	fn save_settings(&mut self) {
		if let Err(error) = write_json(&self.settings_path, &self.settings) {
			self.notify(NoticeKind::Error, format!("Could not save settings: {error}"));
		}
	}

	fn save_queue(&mut self) {
		if let Err(error) = write_json(&self.queue_path, &self.queue.to_persisted()) {
			self.notify(NoticeKind::Error, format!("Could not save the queue: {error}"));
		}
	}

	fn enrich_track(&self, track: &mut Track) {
		use lofty::prelude::{Accessor, AudioFile, TaggedFileExt};
		let tagged = match &track.locator {
			TrackLocator::Local { path } => lofty::read_from_path(path),
			TrackLocator::Saf { uri, .. } => {
				let Ok(reader) = self.documents.open_document(uri) else {
					return;
				};
				let Ok(probe) = (
					lofty::probe::Probe::new(std::io::BufReader::new(reader))
					. guess_file_type()
				) else {
					return;
				};
				probe.read()
			}
			TrackLocator::WebDav { .. } => return,
		};
		let Ok(tagged) = tagged else {
			return;
		};
		if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
			track.title = (
				tag
				. title()
				. map(|value| value.trim().to_string())
				. filter(|value| !value.is_empty())
			);
			track.artist = (
				tag
				. artist()
				. map(|value| value.trim().to_string())
				. filter(|value| !value.is_empty())
			);
			track.album = (
				tag
				. album()
				. map(|value| value.trim().to_string())
				. filter(|value| !value.is_empty())
			);
		}
		let millis = tagged.properties().duration().as_millis();
		if millis > 0 {
			track.duration_ms = Some(millis.min(u64::MAX as u128) as u64);
		}
	}

	fn track_normalization_gain(&self, track: &Track) -> f32 {
		if !self.settings.loudness_normalization {
			return 1.0;
		}
		let Some((key, fingerprint, _, _)) = self.loudness_source_for_track(track) else {
			return 1.0;
		};
		self
		. loudness
		. analysis_for(&key, &fingerprint)
		. map_or(1.0, |analysis| analysis.gain)
	}

	fn loudness_source_for_track(
		&self,
		track: &Track,
	) -> Option<(String, String, MediaInput, String)> {
		let name_hint = track.name.clone();
		match &track.locator {
			TrackLocator::Local { path } => {
				let fingerprint = local_loudness_fingerprint(path)?;
				let input = MediaInput::File { path: path.clone() };
				Some((format!("local|{}", path_key(path)), fingerprint, input, name_hint))
			}
			TrackLocator::Saf { uri, .. } => {
				let fingerprint = self.documents.fingerprint(uri).ok()?;
				let input = MediaInput::Document {
					uri: uri.clone(),
					provider: self.documents.clone(),
				};
				Some((format!("saf|{uri}"), fingerprint, input, name_hint))
			}
			TrackLocator::WebDav { server_id, url } => {
				let cached = self.cache.cached_path(track)?;
				let fingerprint = cached_loudness_fingerprint(&cached)?;
				let input = MediaInput::File { path: cached };
				Some((
					format!("webdav|{server_id}|{url}"),
					fingerprint,
					input,
					name_hint,
				))
			}
		}
	}

	fn schedule_queue_loudness(&mut self) {
		if !self.settings.loudness_normalization {
			return;
		}
		let tracks: Vec<Track> = (
			self
			. queue
			. snapshot()
			. items
			. into_iter()
			. map(|entry| entry.track)
			. collect()
		);
		for track in tracks {
			self.schedule_track_loudness(&track);
		}
		self.pump_loudness_jobs();
	}

	fn schedule_track_loudness(&mut self, track: &Track) {
		let Some((key, fingerprint, input, name_hint)) = (
			self.loudness_source_for_track(track)
		) else {
			return;
		};
		if self.loudness.analysis_for(&key, &fingerprint).is_some() {
			return;
		}
		let token = format!("{key}|{fingerprint}");
		if !self.loudness_scheduled.insert(token) {
			return;
		}
		self.loudness_pending.push_back(LoudnessJob {
			key,
			fingerprint,
			input,
			name_hint,
		});
	}

	fn pump_loudness_jobs(&mut self) {
		while self.loudness_running < LOUDNESS_WORKERS {
			let Some(job) = self.loudness_pending.pop_front() else {
				break;
			};
			self.loudness_running += 1;
			let signal_tx = self.signal_tx.clone();
			let task = tokio::task::spawn_blocking(move || {
				let result = analyze_media(&job.input, &job.name_hint);
				let _ = signal_tx.send(Signal::LoudnessAnalyzed {
					key: job.key,
					fingerprint: job.fingerprint,
					result,
				});
			});
			let _ = task;
		}
	}

	fn apply_loudness_update(&mut self, key: &str, fingerprint: &str) {
		if !self.settings.loudness_normalization {
			return;
		}
		let current_matches = self.queue.current().is_some_and(|current| {
			let Some((track_key, track_fingerprint, _, _)) = (
				self.loudness_source_for_track(&current.track)
			) else {
				return false;
			};
			track_key == key && track_fingerprint == fingerprint
		});
		if current_matches && !self.awaiting_start {
			let queue = self.queue.snapshot();
			if queue.items.len() > 1 || queue.repeat != RepeatMode::Off {
				self.send_plan_update();
			}
			if let Some(current) = self.queue.current() {
				let gain = self.track_normalization_gain(&current.track);
				self.audio.send(AudioCommand::ApplyTrackGain {
					queue_id: current.id,
					gain,
				});
			}
		} else {
			self.send_plan_update();
		}
		self.emit();
	}

	fn resolve_plan_item(&self, entry: &QueueEntry) -> PlanItem {
		let (source, duration_ms) = match &entry.track.locator {
			TrackLocator::Local { path } => (
				StreamSource::Local { path: path.clone() },
				entry.track.duration_ms,
			),
			TrackLocator::Saf { uri, .. } => (
				StreamSource::Saf { uri: uri.clone() },
				entry.track.duration_ms,
			),
			TrackLocator::WebDav { server_id, url } => {
				if let Some(cached) = self.cache.cached_path(&entry.track) {
					(StreamSource::Local { path: cached }, entry.track.duration_ms)
				} else {
					let username = (
						self
						. settings
						. remotes
						. iter()
						. find(|remote| &remote.id == server_id)
						. map(|remote| remote.username.clone())
						. unwrap_or_default()
					);
					let password = self.passwords.get(server_id).cloned().unwrap_or_default();
					(
						StreamSource::WebDav {
							url: url.clone(),
							username,
							password,
						},
						entry.track.duration_ms,
					)
				}
			}
		};
		PlanItem {
			queue_id: entry.id,
			track: entry.track.clone(),
			source,
			duration_ms,
			gain: self.track_normalization_gain(&entry.track),
		}
	}

	fn build_plan(&self, session: u64, start_ms: u64) -> Option<AudioPlan> {
		let current = self.queue.current()?;
		let (upcoming, cycle) = self.queue.audio_upcoming_plan();
		Some(AudioPlan {
			session,
			current: self.resolve_plan_item(&current),
			upcoming: upcoming.iter().map(|entry| self.resolve_plan_item(entry)).collect(),
			cycle,
			start_ms,
		})
	}

	fn load_current(&mut self, start_ms: u64, status: PlaybackStatus) {
		self.retry_failed_remote_passwords();
		let Some(current) = self.queue.current() else {
			return;
		};
		self.session_counter += 1;
		let session = self.session_counter;
		self.active_audio_session = Some(session);
		self.playback.status = status;
		self.playback.position_ms = start_ms;
		self.playback.duration_ms = current.track.duration_ms.unwrap_or(0);
		self.position_base_ms = start_ms;
		self.current_start_frame = self.audio.played_frames();
		self.awaiting_start = true;
		self.audio.set_paused(status != PlaybackStatus::Playing);
		if let Some(plan) = self.build_plan(session, start_ms) {
			self.audio.send(AudioCommand::Load(plan));
		}
		self.reset_cache_prefetch();
	}

	fn send_plan_update(&mut self) {
		self.retry_failed_remote_passwords();
		if self.playback.status == PlaybackStatus::Stopped {
			return;
		}
		let Some(session) = self.active_audio_session else {
			return;
		};
		if let Some(plan) = self.build_plan(session, 0) {
			self.audio.send(AudioCommand::Load(plan));
		}
	}

	fn stop_transport(&mut self) {
		self.audio.send(AudioCommand::Stop);
		self.audio.set_paused(true);
		self.active_audio_session = None;
		self.awaiting_start = true;
		self.position_base_ms = 0;
		self.playback.status = PlaybackStatus::Stopped;
		self.playback.position_ms = 0;
	}

	fn reset_cache_prefetch(&mut self) {
		self.cache_skipped.clear();
		self.refresh_cache_prefetch();
	}

	fn cancel_cache_job(&mut self) {
		if let Some(job) = self.cache_job.take() {
			let _ = job.cancel.send(());
		}
	}

	fn prefetch_slots(&self) -> Vec<PrefetchSlot> {
		let mut entries: Vec<(QueueEntry, bool)> = Vec::new();
		let current = self.queue.current();
		let current_id = current.as_ref().map(|entry| entry.id);
		if let Some(entry) = current {
			entries.push((entry, true));
		}
		let (upcoming, _) = self.queue.upcoming_plan();
		entries.extend(
			upcoming
			. into_iter()
			. take(CACHE_PREFETCH_AHEAD)
			. map(|entry| {
				let is_current = Some(entry.id) == current_id;
				(entry, is_current)
			}),
		);
		let mut seen = HashSet::new();
		let mut slots = Vec::new();
		for (entry, is_current) in entries {
			let queue_id = entry.id;
			let TrackLocator::WebDav { server_id, url } = &entry.track.locator else {
				continue;
			};
			let path = self.cache.path_for(server_id, url, &entry.track.name);
			let key = path.to_string_lossy().into_owned();
			if !seen.insert(key.clone()) {
				continue;
			}
			slots.push(PrefetchSlot {
				queue_id,
				key,
				path,
				track: entry.track,
				is_current,
			});
		}
		slots
	}

	fn protected_cache_bytes(&self, slots: &[PrefetchSlot]) -> u64 {
		let mut bytes = 0_u64;
		for slot in slots {
			if let Ok(metadata) = std::fs::metadata(&slot.path) {
				bytes = bytes.saturating_add(metadata.len());
			}
		}
		bytes
	}

	fn protected_cache_paths(&self) -> HashSet<PathBuf> {
		self
		. prefetch_slots()
		. into_iter()
		. filter(|slot| slot.path.is_file())
		. map(|slot| slot.path)
		. collect()
	}

	fn prune_cache(&mut self) -> Result<(), String> {
		let protected = self.protected_cache_paths();
		self.cache.prune(&protected)
	}

	fn is_current_cache_path(&self, path: &Path) -> bool {
		let Some(current) = self.queue.current() else {
			return false;
		};
		let TrackLocator::WebDav { server_id, url } = &current.track.locator else {
			return false;
		};
		self.cache.path_for(server_id, url, &current.track.name) == path
	}

	fn current_repeats_in_plan(&self) -> bool {
		let Some(current) = self.queue.current() else {
			return false;
		};
		let (upcoming, _) = self.queue.audio_upcoming_plan();
		upcoming.iter().any(|entry| entry.id == current.id)
	}

	fn retry_failed_remote_passwords(&mut self) -> bool {
		if self.password_errors.is_empty() {
			return false;
		}
		let store = self.secret_store.clone();
		let ids: Vec<String> = self.password_errors.keys().cloned().collect();
		let mut recovered = false;
		for id in ids {
			match store.get(&remote_secret_key(&id)) {
				Ok(Some(password)) => {
					self.passwords.insert(id.clone(), password);
					self.password_errors.remove(&id);
					recovered = true;
				}
				Ok(None) => {
					self.password_errors.remove(&id);
					recovered = true;
				}
				Err(error) => {
					self.password_errors.insert(id, error);
				}
			}
		}
		if recovered {
			self.cache_skipped.clear();
		}
		recovered
	}

	fn remote_password_error(&self, server_id: &str) -> Option<String> {
		let error = self.password_errors.get(server_id)?;
		let name = (
			self
			. settings
			. remotes
			. iter()
			. find(|remote| remote.id == server_id)
			. map(|remote| remote.name.clone())
			. unwrap_or_else(|| server_id.to_string())
		);
		Some(format!(
			"Could not read the stored password for {name}: {error}",
		))
	}

	fn refresh_cache_prefetch(&mut self) {
		self.retry_failed_remote_passwords();
		let slots = self.prefetch_slots();
		if let Some(active) = &self.cache_job {
			if active.path.is_file() {
				return;
			}
			let is_first = (
				slots
				. iter()
				. find(|slot| !slot.path.is_file() && !self.cache_skipped.contains(&slot.key))
				. is_some_and(|slot| slot.key == active.key)
			);
			if is_first {
				return;
			}
		}
		self.cancel_cache_job();
		let protected_bytes = self.protected_cache_bytes(&slots);
		let remaining_budget = self.cache.limit_bytes().saturating_sub(protected_bytes);
		for slot in &slots {
			if slot.path.is_file() || self.cache_skipped.contains(&slot.key) {
				continue;
			}
			let TrackLocator::WebDav { server_id, .. } = &slot.track.locator else {
				continue;
			};
			let Some(remote) = (
				self
				. settings
				. remotes
				. iter()
				. find(|remote| &remote.id == server_id)
				. cloned()
			) else {
				self.cache_skipped.insert(slot.key.clone());
				continue;
			};
			let max_bytes = if slot.is_current {
				None
			} else if remaining_budget == 0 {
				self.cache_skipped.insert(slot.key.clone());
				continue;
			} else {
				Some(remaining_budget)
			};
			if self.password_errors.contains_key(server_id) {
				continue;
			}
			let password = self.passwords.get(server_id).cloned().unwrap_or_default();
			self.cache_job_id += 1;
			let job_id = self.cache_job_id;
			let (cancel_tx, cancel_rx) = oneshot::channel();
			let signal_tx = self.signal_tx.clone();
			let queue_id = slot.queue_id;
			let path = slot.path.clone();
			let key = slot.key.clone();
			let track = slot.track.clone();
			tokio::spawn(async move {
				let result = download_to_cache(
					&remote,
					&password,
					&track,
					&path,
					max_bytes,
					Some(cancel_rx),
				)
				. await;
				let _ = signal_tx.send(Signal::CacheFinished {
					job_id,
					queue_id,
					key,
					path,
					result,
				});
			});
			self.cache_job = Some(ActiveCacheJob {
				id: job_id,
				key: slot.key.clone(),
				path: slot.path.clone(),
				cancel: cancel_tx,
			});
			break;
		}
	}

	async fn handle_command(&mut self, command: Command) {
		self.retry_failed_remote_passwords();
		match command {
			Command::OpenLocation(location) => {
				self.navigate(location, true, true);
			}
			Command::OpenSource(root) => {
				let location = self.resolve_source_location(root);
				self.navigate(location, true, true);
			}
			Command::GoBack => {
				if let Some(previous) = self.back_stack.pop() {
					if let Some(current) = self.explorer_location.take() {
						self.forward_stack.push(current);
					}
					self.load_explorer(previous);
				}
			}
			Command::GoForward => {
				if let Some(next) = self.forward_stack.pop() {
					if let Some(current) = self.explorer_location.take() {
						self.back_stack.push(current);
					}
					self.load_explorer(next);
				}
			}
			Command::GoParent => {
				if let Some(parent) = (
					self
					.explorer_breadcrumbs
					. iter()
					.rev()
					.nth(1)
					.and_then(|crumb| crumb.location.clone())
				) {
					self.navigate(parent, true, true);
				}
			}
			Command::RefreshExplorer => {
				if let Some(location) = self.explorer_location.clone() {
					self.load_explorer(location);
				}
			}
			Command::PlayNow { mut track } => {
				self.tick_position();
				self.enrich_track(&mut track);
				if let Some(id) = self.queue.play_now(&[track]) {
					self.queue.jump_to(id);
					self.save_queue();
					self.schedule_queue_loudness();
					self.load_current(0, PlaybackStatus::Playing);
					self.emit();
				}
			}
			Command::PlayNext { mut track } => {
				self.tick_position();
				self.enrich_track(&mut track);
				let ids = self.queue.play_next(&[track]);
				if !ids.is_empty() {
					self.save_queue();
					self.schedule_queue_loudness();
					self.send_plan_update();
					self.reset_cache_prefetch();
					self.emit();
				}
			}
			Command::AddToQueue { mut track } => {
				self.tick_position();
				self.enrich_track(&mut track);
				let ids = self.queue.add_to_queue(&[track]);
				if !ids.is_empty() {
					self.save_queue();
					self.schedule_queue_loudness();
					self.send_plan_update();
					self.reset_cache_prefetch();
					self.emit();
				}
			}
			Command::PlayQueueItem { queue_id } => {
				if self.queue.jump_to(queue_id).is_some() {
					self.tick_position();
					self.save_queue();
					self.load_current(0, PlaybackStatus::Playing);
					self.emit();
				}
			}
			Command::RemoveQueueItem { queue_id } => {
				self.remove_queue_item(queue_id);
			}
			Command::MoveQueueItem { queue_id, to_index } => {
				self.tick_position();
				if self.queue.move_item(queue_id, to_index) {
					self.save_queue();
					self.send_plan_update();
					self.reset_cache_prefetch();
					self.emit();
				}
			}
			Command::ClearQueue => {
				self.clear_queue();
			}
			Command::PlayPause => {
				self.toggle_play_pause();
			}
			Command::Next => {
				self.next_track();
			}
			Command::Previous => {
				self.previous_track();
			}
			Command::Seek { position_ms } => {
				self.seek(position_ms);
			}
			Command::SetVolume { volume } => {
				self.playback.volume = volume.clamp(0.0, 1.0);
				if self.playback.volume > 0.0 {
					self.playback.muted = false;
				}
				self.audio.set_volume(self.playback.volume);
				self.audio.set_muted(self.playback.muted);
				self.emit();
			}
			Command::ToggleMute => {
				self.playback.muted = !self.playback.muted;
				self.audio.set_muted(self.playback.muted);
				self.emit();
			}
			Command::SetLoudnessNormalization { enabled } => {
				if self.settings.loudness_normalization != enabled {
					self.settings.loudness_normalization = enabled;
					self.save_settings();
					if enabled {
						self.schedule_queue_loudness();
					}
					self.send_plan_update();
					self.emit();
				}
			}
			Command::ToggleShuffle => {
				self.toggle_shuffle();
			}
			Command::CycleRepeat => {
				self.queue.cycle_repeat();
				self.save_queue();
				self.send_plan_update();
				self.reset_cache_prefetch();
				self.emit();
			}
			Command::AddLocalRoot { path } => {
				self.add_local_root(&path);
			}
			Command::RemoveLocalRoot { id } => {
				self.remove_local_root(&id);
			}
			Command::AddSafRoot { uri } => {
				self.add_saf_root(&uri);
			}
			Command::RemoveSafRoot { id } => {
				self.remove_saf_root(&id);
			}
			Command::SaveRemote { id, name, url, folder, username, password } => {
				self.save_remote(id, name, url, folder, username, password);
			}
			Command::RemoveRemote { id } => {
				self.remove_remote(&id);
			}
			Command::TestRemote { id, name, url, folder, username, password } => {
				self.test_remote(id, name, url, folder, username, password);
			}
			Command::SetOutputDevice { name } => {
				self.settings.output_device = Some(name.clone());
				self.save_settings();
				self.audio.send(AudioCommand::SetDevice(Some(name)));
				self.emit();
			}
			Command::SetCacheLimit { limit_mb } => {
				self.set_cache_limit(limit_mb);
			}
			Command::SetCacheDir { path } => {
				self.set_cache_dir(path);
			}
			Command::DismissNotice { id } => {
				if self.notice.as_ref().is_some_and(|state| state.notice.id == id) {
					self.notice = None;
					self.emit();
				}
			}
			Command::Shutdown => {}
		}
	}

	fn remove_queue_item(&mut self, queue_id: u64) {
		self.tick_position();
		let previous_status = self.playback.status;
		let outcome = self.queue.remove(queue_id);
		if !outcome.removed {
			return;
		}
		self.save_queue();
		if outcome.current_removed {
			match (outcome.new_current, self.queue.current()) {
				(Some(_), Some(current)) => match previous_status {
					PlaybackStatus::Playing => self.load_current(0, PlaybackStatus::Playing),
					PlaybackStatus::Paused => self.load_current(0, PlaybackStatus::Paused),
					PlaybackStatus::Stopped => {
						self.stop_transport();
						self.playback.duration_ms = current.track.duration_ms.unwrap_or(0);
					}
				},
				_ => {
					self.stop_transport();
					self.playback.duration_ms = 0;
				}
			}
		} else {
			self.send_plan_update();
		}
		self.reset_cache_prefetch();
		self.emit();
	}

	fn clear_queue(&mut self) {
		if self.queue.is_empty() {
			return;
		}
		if self.active_audio_session.is_some() {
			if !self.queue.retain_current() {
				return;
			}
			self.save_queue();
			self.send_plan_update();
			self.reset_cache_prefetch();
			self.emit();
			return;
		}
		self.queue.clear();
		self.save_queue();
		self.stop_transport();
		self.playback.duration_ms = 0;
		self.reset_cache_prefetch();
		self.emit();
	}

	fn toggle_play_pause(&mut self) {
		self.tick_position();
		match self.playback.status {
			PlaybackStatus::Playing => {
				self.playback.status = PlaybackStatus::Paused;
				self.audio.set_paused(true);
				self.emit();
			}
			PlaybackStatus::Paused => {
				self.playback.status = PlaybackStatus::Playing;
				self.audio.set_paused(false);
				if self.active_audio_session.is_none() {
					let start = self.playback.position_ms;
					self.load_current(start, PlaybackStatus::Playing);
				}
				self.emit();
			}
			PlaybackStatus::Stopped => {
				if self.queue.current().is_none() {
					if let Some(first) = self.queue.first_id() {
						self.queue.jump_to(first);
					}
				}
				if self.queue.current().is_none() {
					self.notify(
						NoticeKind::Info,
						"The queue is empty. Add a track from a folder first.",
					);
					self.emit();
					return;
				}
				let start = self.playback.position_ms;
				self.load_current(start, PlaybackStatus::Playing);
				self.emit();
			}
		}
	}

	fn next_track(&mut self) {
		self.tick_position();
		if let Some(next_id) = self.queue.next_id() {
			self.queue.jump_to(next_id);
			self.save_queue();
			self.load_current(0, PlaybackStatus::Playing);
			self.emit();
		}
	}

	fn previous_track(&mut self) {
		self.tick_position();
		let Some(current) = self.queue.current() else {
			return;
		};
		let status = self.playback.status;
		if self.playback.position_ms >= 3000 {
			match status {
				PlaybackStatus::Stopped => {
					self.playback.position_ms = 0;
				}
				_ => {
					self.load_current(0, status);
				}
			}
			self.emit();
			return;
		}
		if let Some(previous_id) = self.queue.previous_id() {
			self.queue.jump_to(previous_id);
			self.save_queue();
			match status {
				PlaybackStatus::Stopped => {
					self.playback.position_ms = 0;
					self.playback.duration_ms = (
						self
						. queue
						. current()
						. and_then(|entry| entry.track.duration_ms)
						. unwrap_or(0)
					);
				}
				_ => {
					self.load_current(0, status);
				}
			}
		} else if status != PlaybackStatus::Stopped {
			let _ = current;
			self.load_current(0, status);
		} else {
			self.playback.position_ms = 0;
		}
		self.emit();
	}

	fn seek(&mut self, position_ms: u64) {
		self.tick_position();
		if self.queue.current().is_none() {
			return;
		}
		let target = if self.playback.duration_ms > 0 {
			position_ms.min(self.playback.duration_ms)
		} else {
			position_ms
		};
		self.playback.position_ms = target;
		match self.playback.status {
			PlaybackStatus::Stopped => {
				self.position_base_ms = target;
			}
			PlaybackStatus::Playing => {
				self.load_current(target, PlaybackStatus::Playing);
			}
			PlaybackStatus::Paused => {
				self.load_current(target, PlaybackStatus::Paused);
			}
		}
		self.emit();
	}

	fn toggle_shuffle(&mut self) {
		self.tick_position();
		let enabled = !self.queue.shuffle_enabled();
		self.queue.set_shuffle(enabled, crate::queue::shuffle_seed());
		self.save_queue();
		self.send_plan_update();
		self.reset_cache_prefetch();
		self.emit();
	}

	fn add_local_root(&mut self, input: &str) {
		let trimmed = input.trim().trim_matches('"').trim();
		if trimmed.is_empty() {
			self.notify(NoticeKind::Error, "Enter the path of a music folder.");
			self.emit();
			return;
		}
		let raw_path = PathBuf::from(trimmed);
		if !raw_path.is_dir() {
			self.notify(NoticeKind::Error, format!("Folder not found: {trimmed}"));
			self.emit();
			return;
		}
		let path = std::path::absolute(&raw_path).unwrap_or(raw_path);
		let duplicate = (
			self
			. settings
			. local_roots
			. iter()
			. any(|root| path_key(&root.path) == path_key(&path))
		);
		if duplicate {
			self.notify(NoticeKind::Info, "That folder is already in Local.");
			self.emit();
			return;
		}
		let name = (
			path
			. file_name()
			. map(|value| value.to_string_lossy().into_owned())
			. filter(|value| !value.is_empty())
			. unwrap_or_else(|| path.to_string_lossy().into_owned())
		);
		self.settings.local_roots.push(LocalRoot {
			id: uuid::Uuid::new_v4().to_string(),
			name: name.clone(),
			path,
		});
		self.save_settings();
		self.notify(NoticeKind::Success, format!("Added folder “{name}”."));
		self.emit();
	}

	fn remove_local_root(&mut self, id: &str) {
		let before = self.settings.local_roots.len();
		self.settings.local_roots.retain(|root| root.id != id);
		if self.settings.local_roots.len() == before {
			return;
		}
		self.save_settings();
		self.forget_source(SourceKey::Local(id.to_string()), |location| {
			location.local_root_id() == Some(id)
		});
		self.notify(NoticeKind::Success, "Removed the folder from Local.");
		self.emit();
	}

	fn add_saf_root(&mut self, input: &str) {
		let uri = input.trim();
		if uri.is_empty() {
			self.notify(NoticeKind::Error, "Choose a folder to add.".to_string());
			self.emit();
			return;
		}
		if self.settings.saf_roots.iter().any(|root| root.tree_uri == uri) {
			self.notify(NoticeKind::Info, "That folder is already in Local.".to_string());
			self.emit();
			return;
		}
		match self.documents.root_info(uri) {
			Ok(info) => {
				let trimmed = info.name.trim().to_string();
				let name = if trimmed.is_empty() { "Folder".to_string() } else { trimmed };
				self.settings.saf_roots.push(SafRoot {
					id: uuid::Uuid::new_v4().to_string(),
					name: name.clone(),
					tree_uri: uri.to_string(),
					document_id: info.document_id,
				});
				self.save_settings();
				self.notify(NoticeKind::Success, format!("Added folder '{name}'."));
				self.emit();
			}
			Err(error) => {
				self.notify(NoticeKind::Error, error);
				self.emit();
			}
		}
	}

	fn remove_saf_root(&mut self, id: &str) {
		let Some(index) = self.settings.saf_roots.iter().position(|root| root.id == id) else {
			return;
		};
		let root = self.settings.saf_roots.remove(index);
		self.documents.release_tree(&root.tree_uri);
		self.save_settings();
		self.forget_source(SourceKey::Saf(id.to_string()), |location| {
			location.saf_root_id() == Some(id)
		});
		self.notify(NoticeKind::Success, "Removed the folder from Local.".to_string());
		self.emit();
	}

	fn save_remote(
		&mut self,
		id: Option<String>,
		name: String,
		url: String,
		folder: String,
		username: String,
		password: String,
	) {
		let (normalized, normalized_folder, display_name) = (
			match normalize_remote_details(&name, &url, &folder) {
				Ok(values) => values,
				Err(error) => {
					self.notify(NoticeKind::Error, error);
					self.emit();
					return;
				}
			}
		);
		if let Err(error) = webdav::resolve_remote_root(&normalized, &normalized_folder) {
			self.notify(NoticeKind::Error, error);
			self.emit();
			return;
		}
		let existing = id.and_then(
			|id| self.settings.remotes.iter().find(|remote| remote.id == id).cloned(),
		);
		let remote_id = (
			existing
			. as_ref()
			. map(|remote| remote.id.clone())
			. unwrap_or_else(|| uuid::Uuid::new_v4().to_string())
		);
		let trimmed_username = username.trim().to_string();
		let secret_key = remote_secret_key(&remote_id);

		if !password.is_empty() {
			if let Err(error) = self.secret_store.set(&secret_key, &password) {
				self.notify(NoticeKind::Error, error);
				self.emit();
				return;
			}
			self.passwords.insert(remote_id.clone(), password);
			self.password_errors.remove(&remote_id);
		} else if existing.is_some() {
			match self.secret_store.get(&secret_key) {
				Ok(Some(saved)) => {
					self.passwords.insert(remote_id.clone(), saved);
					self.password_errors.remove(&remote_id);
				}
				Ok(None) => {}
				Err(error) => {
					self.notify(NoticeKind::Error, error);
					self.emit();
					return;
				}
			}
		}

		let remote_changed = existing.as_ref().is_some_and(|remote| {
			remote.url != normalized
			|| remote.folder != normalized_folder
			|| remote.name != display_name
			|| remote.username != trimmed_username
		});
		let config = RemoteConfig {
			id: remote_id.clone(),
			name: display_name.clone(),
			url: normalized,
			folder: normalized_folder,
			username: trimmed_username,
		};
		if existing.is_none() || remote_changed {
			self.source_locations.remove(&SourceKey::WebDav(remote_id.clone()));
		}
		match self.settings.remotes.iter_mut().find(|remote| remote.id == remote_id) {
			Some(slot) => *slot = config,
			None => self.settings.remotes.push(config),
		}
		self.save_settings();
		self.cancel_cache_job();
		self.reset_cache_prefetch();
		self.notify(NoticeKind::Success, format!("Saved connection “{display_name}”."));
		self.emit();
	}

	fn remove_remote(&mut self, id: &str) {
		let before = self.settings.remotes.len();
		self.settings.remotes.retain(|remote| remote.id != id);
		if self.settings.remotes.len() == before {
			return;
		}
		self.passwords.remove(id);
		self.password_errors.remove(id);
		self.forget_source(SourceKey::WebDav(id.to_string()), |location| {
			location.webdav_server_id() == Some(id)
		});
		if let Err(error) = self.secret_store.delete(&remote_secret_key(id)) {
			log::warn!("could not remove remote credential: {error}");
		}
		self.save_settings();
		self.cancel_cache_job();
		self.reset_cache_prefetch();
		self.notify(NoticeKind::Success, "Removed the WebDAV connection.");
		self.emit();
	}

	fn forget_source(
		&mut self,
		key: SourceKey,
		matches: impl Fn(&ExplorerLocation) -> bool,
	) {
		self.source_locations.remove(&key);
		self.back_stack.retain(|location| !matches(location));
		self.forward_stack.retain(|location| !matches(location));
		if self.explorer_location.as_ref().is_some_and(matches) {
			self.reset_explorer();
		}
	}

	fn test_remote(
		&mut self,
		id: Option<String>,
		name: String,
		url: String,
		folder: String,
		username: String,
		password: String,
	) {
		let (normalized, normalized_folder, label) = (
			match normalize_remote_details(&name, &url, &folder) {
				Ok(values) => values,
				Err(error) => {
					self.notify(NoticeKind::Error, error);
					self.emit();
					return;
				}
			}
		);
		let effective_password = if !password.is_empty() {
			password
		} else if let Some(id) = id.as_deref() {
			if let Some(error) = self.remote_password_error(id) {
				self.notify(NoticeKind::Error, error);
				self.emit();
				return;
			}
			self.passwords.get(id).cloned().unwrap_or_default()
		} else {
			String::new()
		};
		let signal_tx = self.signal_tx.clone();
		let username = username.trim().to_string();
		let test_label = label.clone();
		tokio::spawn(async move {
			let result = (
				webdav::test_connection(
					&normalized,
					&normalized_folder,
					&username,
					&effective_password,
				)
				. await
			);
			let _ = signal_tx.send(Signal::RemoteTested {
				label: test_label,
				result,
			});
		});
		self.notify(NoticeKind::Info, format!("Testing connection “{label}”…"));
		self.emit();
	}

	fn set_cache_limit(&mut self, limit_mb: u64) {
		let clamped = limit_mb.clamp(MIN_CACHE_LIMIT_MB, MAX_CACHE_LIMIT_MB);
		self.cancel_cache_job();
		self.settings.cache_limit_mb = clamped;
		self.cache.set_limit_mb(clamped);
		if let Err(error) = self.prune_cache() {
			self.notify(NoticeKind::Error, error);
		}
		self.save_settings();
		self.refresh_cache_info();
		self.reset_cache_prefetch();
		self.emit();
	}

	fn set_cache_dir(&mut self, input: Option<String>) {
		let new_dir = match input {
			Some(raw) if !raw.trim().trim_matches('"').trim().is_empty() => {
				let trimmed = raw.trim().trim_matches('"').trim();
				let path = (
					std::path::absolute(PathBuf::from(trimmed))
					. unwrap_or_else(|_| PathBuf::from(trimmed))
				);
				if let Err(error) = std::fs::create_dir_all(&path) {
					self.notify(
						NoticeKind::Error,
						format!("Could not use that cache folder: {error}"),
					);
					self.emit();
					return;
				}
				self.settings.cache_dir = Some(path.clone());
				path
			}
			_ => {
				self.settings.cache_dir = None;
				self.default_cache_dir.clone()
			}
		};
		self.cancel_cache_job();
		self.cache.set_dir(new_dir);
		if let Err(error) = self.cache.ensure_dir() {
			self.notify(NoticeKind::Error, error);
		}
		self.cache.cleanup_partials();
		self.save_settings();
		self.refresh_cache_info();
		self.reset_cache_prefetch();
		self.notify(
			NoticeKind::Info,
			"Cache folder updated. Existing cached files stay in the old folder.",
		);
		self.emit();
	}

	fn reset_explorer(&mut self) {
		self.explorer_location = None;
		self.explorer_title.clear();
		self.explorer_breadcrumbs.clear();
		self.explorer_entries.clear();
		self.explorer_loading = false;
		self.explorer_error = None;
		self.explorer_seq += 1;
	}

	fn resolve_source_location(&mut self, root: ExplorerLocation) -> ExplorerLocation {
		let key = root.source_key();
		if let Some(remembered) = self.source_locations.get(&key).cloned() {
			if self.describe_location(&remembered).prepared.is_ok() {
				return remembered;
			}
			self.source_locations.remove(&key);
		}
		root
	}

	fn navigate(&mut self, location: ExplorerLocation, push_history: bool, clear_forward: bool) {
		if push_history {
			let same = self.explorer_location.as_ref() == Some(&location);
			if !same {
				if let Some(current) = self.explorer_location.clone() {
					self.back_stack.push(current);
				}
			}
			if clear_forward {
				self.forward_stack.clear();
			}
		}
		self.load_explorer(location);
	}

	fn describe_location(&self, location: &ExplorerLocation) -> LocationDescription {
		match location {
			ExplorerLocation::Local { root_id, relative } => {
				let Some(
					root,
				) = self.settings.local_roots.iter().find(|root| &root.id == root_id) else {
					return LocationDescription {
						title: "Local".to_string(),
						breadcrumbs: Vec::new(),
						prepared: Err(
							"This folder is no longer in Local. Add it again in Settings.".to_string(),
						),
					};
				};
				let mut breadcrumbs = vec![Breadcrumb {
					name: root.name.clone(),
					location: Some(ExplorerLocation::Local {
						root_id: root_id.clone(),
						relative: String::new(),
					}),
				}];
				let mut title = root.name.clone();
				let mut accumulated = String::new();
				for part in relative.split('/').filter(|part| !part.is_empty()) {
					if !accumulated.is_empty() {
						accumulated.push('/');
					}
					accumulated.push_str(part);
					title = part.to_string();
					breadcrumbs.push(Breadcrumb {
						name: title.clone(),
						location: Some(ExplorerLocation::Local {
							root_id: root_id.clone(),
							relative: accumulated.clone(),
						}),
					});
				}
				let request = ListRequest::Local {
					root_id: root_id.clone(),
					root_path: root.path.clone(),
					relative: relative.clone(),
				};
				LocationDescription {
					title,
					breadcrumbs,
					prepared: Ok(request),
				}
			}
			ExplorerLocation::WebDav { server_id, url, crumbs } => {
				let Some(
					server,
				) = self.settings.remotes.iter().find(|remote| &remote.id == server_id) else {
					return LocationDescription {
						title: "Remote".to_string(),
						breadcrumbs: Vec::new(),
						prepared: Err(
							"This WebDAV connection is no longer configured.".to_string(),
						),
					};
				};
				let mut breadcrumbs = Vec::new();
				let mut initial_crumbs = crumbs.clone();
				let server_root = server.root_url().unwrap_or_else(|_| server.url.clone());
				if (
					initial_crumbs
					. first()
					. map(|crumb| crumb.url.as_str())
					!= Some(server_root.as_str())
				) {
					initial_crumbs.insert(0, Crumb {
						name: server.name.clone(),
						url: server_root.clone(),
					});
				}
				for index in 0..initial_crumbs.len() {
					let prefix = initial_crumbs[..=index].to_vec();
					let is_server_root = initial_crumbs[index].url == server_root;
					let name = if is_server_root {
						server.name.clone()
					} else {
						initial_crumbs[index].name.clone()
					};
					breadcrumbs.push(Breadcrumb {
						name,
						location: Some(ExplorerLocation::WebDav {
							server_id: server_id.clone(),
							url: initial_crumbs[index].url.clone(),
							crumbs: prefix,
						}),
					});
				}
				let title = (
					breadcrumbs
					. last()
					. map(|crumb| crumb.name.clone())
					. unwrap_or_else(|| server.name.clone())
				);
				if let Some(error) = self.remote_password_error(server_id) {
					return LocationDescription {
						title,
						breadcrumbs,
						prepared: Err(error),
					};
				}
				let request = ListRequest::WebDav {
					server_id: server_id.clone(),
					url: url.clone(),
					username: server.username.clone(),
					password: self.passwords.get(server_id).cloned().unwrap_or_default(),
					crumbs: initial_crumbs,
				};
				LocationDescription {
					title,
					breadcrumbs,
					prepared: Ok(request),
				}
			}
			ExplorerLocation::Saf { root_id, segments } => {
				let Some(root) = (
					self
					. settings
					. saf_roots
					. iter()
					. find(|root| &root.id == root_id)
				) else {
					return LocationDescription {
						title: "Local".to_string(),
						breadcrumbs: Vec::new(),
						prepared: Err(
							"This folder is no longer in Local. Add it again in Settings.".to_string(),
						),
					};
				};
				let mut breadcrumbs = vec![Breadcrumb {
					name: root.name.clone(),
					location: Some(ExplorerLocation::Saf {
						root_id: root_id.clone(),
						segments: Vec::new(),
					}),
				}];
				for index in 0..segments.len() {
					breadcrumbs.push(Breadcrumb {
						name: segments[index].name.clone(),
						location: Some(ExplorerLocation::Saf {
							root_id: root_id.clone(),
							segments: segments[..=index].to_vec(),
						}),
					});
				}
				let title = (
					segments
					. last()
					. map(|segment| segment.name.clone())
					. unwrap_or_else(|| root.name.clone())
				);
				let parent_document_id = (
					segments
					. last()
					. map(|segment| segment.document_id.clone())
					. unwrap_or_else(|| root.document_id.clone())
				);
				let request = ListRequest::Saf {
					root_id: root_id.clone(),
					tree_uri: root.tree_uri.clone(),
					parent_document_id,
					parent_segments: segments.clone(),
					documents: self.documents.clone(),
				};
				LocationDescription {
					title,
					breadcrumbs,
					prepared: Ok(request),
				}
			}
		}
	}

	fn load_explorer(&mut self, location: ExplorerLocation) {
		self.explorer_location = Some(location.clone());
		self.explorer_loading = true;
		self.explorer_error = None;
		self.explorer_entries.clear();
		let description = self.describe_location(&location);
		let key = location.source_key();
		if description.prepared.is_ok() {
			self.source_locations.insert(key, location);
		} else {
			self.source_locations.remove(&key);
		}
		self.explorer_title = description.title;
		self.explorer_breadcrumbs = description.breadcrumbs;
		self.explorer_seq += 1;
		let seq = self.explorer_seq;
		match description.prepared {
			Ok(request) => {
				let signal_tx = self.signal_tx.clone();
				tokio::spawn(async move {
					let result = run_listing(request).await;
					let _ = signal_tx.send(Signal::ExplorerLoaded { seq, result });
				});
			}
			Err(error) => {
				log::warn!("explorer error: {error}");
				self.explorer_loading = false;
				self.explorer_error = Some(error);
			}
		}
		self.emit();
	}

	fn handle_signal(&mut self, signal: Signal) {
		match signal {
			Signal::ExplorerLoaded { seq, result } => {
				if seq != self.explorer_seq {
					return;
				}
				self.explorer_loading = false;
				match result {
					Ok(entries) => {
						self.explorer_entries = entries;
						self.explorer_error = None;
					}
					Err(error) => {
						log::warn!("explorer error: {error}");
						self.explorer_entries.clear();
						if let Some(location) = &self.explorer_location {
							let key = location.source_key();
							self.source_locations.remove(&key);
						}
						self.explorer_error = Some(error);
					}
				}
				self.emit();
			}
			Signal::Audio(signal) => {
				self.handle_audio_signal(signal);
			}
			Signal::RemoteTested { label, result } => {
				match result {
					Ok(()) => self.notify(NoticeKind::Success, format!("Connected to “{label}”.")),
					Err(error) => self.notify(NoticeKind::Error, error),
				}
				self.emit();
			}
			Signal::CacheFinished { job_id, queue_id, key, path, result } => {
				if !self.cache_job.as_ref().is_some_and(|job| job.id == job_id) {
					return;
				}
				self.cache_job = None;
				match result {
					Ok(CacheDownloadOutcome::Cached) => {
						self.cache.touch_cached(&path);
						if let Err(error) = self.prune_cache() {
							log::warn!("could not prune cache: {error}");
						}
						if self.active_audio_session.is_some() {
							self.audio.send(AudioCommand::CacheReady {
								queue_id,
								path: path.clone(),
							});
						}
						if (
							!self.is_current_cache_path(&path)
							|| self.current_repeats_in_plan()
						) {
							self.send_plan_update();
						}
						self.schedule_queue_loudness();
						self.emit();
					}
					Ok(CacheDownloadOutcome::Skipped) => {
						self.cache_skipped.insert(key);
					}
					Ok(CacheDownloadOutcome::Cancelled) => {}
					Err(error) => {
						self.cache_skipped.insert(key);
						log::warn!("cache download failed: {error}");
					}
				}
				self.refresh_cache_prefetch();
			}
			Signal::LoudnessAnalyzed { key, fingerprint, result } => {
				self.loudness_running = self.loudness_running.saturating_sub(1);
				let token = format!("{key}|{fingerprint}");
				self.loudness_scheduled.remove(&token);
				match result {
					Ok(analysis) => {
						let changed = self
						. loudness
						. analysis_for(&key, &fingerprint)
						!= Some(&analysis);
						self
						. loudness
						. store(key.clone(), fingerprint.clone(), analysis);
						if let Err(error) = write_json(&self.loudness_path, &self.loudness) {
							log::warn!("could not save loudness cache: {error}");
						}
						if changed {
							self.apply_loudness_update(&key, &fingerprint);
						}
					}
					Err(error) => {
						log::warn!("could not analyze track loudness: {error}");
					}
				}
				self.pump_loudness_jobs();
			}
		}
	}

	fn handle_audio_signal(&mut self, signal: AudioSignal) {
		match signal {
			AudioSignal::Ready { active_device, devices, error } => {
				self.audio_devices = devices;
				self.active_output_device = active_device;
				if let Some(error) = error {
					log::warn!("audio output initialization: {error}");
					self.notify(NoticeKind::Error, error);
				}
				self.emit();
			}
			AudioSignal::DeviceChanged { active_device, devices, error } => {
				self.audio_devices = devices;
				let active = active_device.clone();
				self.active_output_device = active_device;
				if let Some(error) = error {
					self.notify(NoticeKind::Error, error);
					self.stop_transport();
					self.playback.duration_ms = 0;
				} else if (
					self.playback.status != PlaybackStatus::Stopped
					&& self.queue.current().is_some()
				) {
					let position = self.playback.position_ms;
					let status = self.playback.status;
					self.active_audio_session = None;
					self.load_current(position, status);
				}
				if let Some(name) = active {
					self.notify(NoticeKind::Info, format!("Audio output: {name}"));
				}
				self.emit();
			}
			AudioSignal::TrackStarted {
				session,
				queue_id,
				start_frame,
				start_ms,
				duration_ms,
				gain,
			} => {
				if self.active_audio_session != Some(session) {
					return;
				}
				let Some(_) = self.queue.on_started(queue_id) else {
					return;
				};
				let Some(current) = self.queue.current() else {
					return;
				};
				if current.id != queue_id {
					return;
				}
				self.playback.duration_ms = duration_ms.or(current.track.duration_ms).unwrap_or(0);
				self.playback.position_ms = start_ms;
				self.position_base_ms = start_ms;
				self.current_start_frame = start_frame;
				self.awaiting_start = false;
				if let Some(cached) = self.cache.cached_path(&current.track) {
					self.cache.touch_cached(&cached);
				}
				self.save_queue();
				self.reset_cache_prefetch();
				let desired_gain = self.track_normalization_gain(&current.track);
				if (
					self.settings.loudness_normalization
					&& (desired_gain - gain).abs() > 0.000_1
				) {
					self.audio.send(AudioCommand::ApplyTrackGain {
						queue_id,
						gain: desired_gain,
					});
				}
				self.emit();
			}
			AudioSignal::TrackGainApplied { session, volume } => {
				if self.active_audio_session != Some(session) {
					return;
				}
				self.playback.volume = volume.clamp(0.0, 1.0);
				self.emit();
			}
			AudioSignal::Ended { session } => {
				if self.active_audio_session != Some(session) {
					return;
				}
				self.active_audio_session = None;
				if self.queue.repeat_mode() == RepeatMode::PauseAfterCurrent {
					if let Some(next_id) = self.queue.next_id() {
						self.queue.jump_to(next_id);
						self.save_queue();
						self.load_current(0, PlaybackStatus::Paused);
						self.emit();
						return;
					}
				}
				self.playback.status = PlaybackStatus::Stopped;
				self.playback.position_ms = 0;
				self.position_base_ms = 0;
				self.awaiting_start = true;
				self.audio.set_paused(true);
				self.emit();
			}
			AudioSignal::TrackError { session, queue_id, message, active } => {
				if active {
					if self.active_audio_session != Some(session) {
						return;
					}
					self.active_audio_session = None;
					self.playback.status = PlaybackStatus::Stopped;
					self.playback.position_ms = 0;
					self.position_base_ms = 0;
					self.awaiting_start = true;
					self.audio.set_paused(true);
					let label = (
						self
						. queue
						. item(queue_id)
						. map(|entry| entry.track.display_title().to_string())
						. unwrap_or_else(|| "this track".to_string())
					);
					self.notify(NoticeKind::Error, format!("Could not play “{label}”: {message}"));
					self.emit();
				} else if self.active_audio_session == Some(session) {
					self.notify(NoticeKind::Error, format!("Skipped a queued track: {message}"));
					self.emit();
				}
			}
		}
	}
}

struct LocationDescription {
	title: String,
	breadcrumbs: Vec<Breadcrumb>,
	prepared: Result<ListRequest, String>,
}

async fn run_listing(request: ListRequest) -> Result<Vec<ExplorerEntry>, String> {
	match request {
		ListRequest::Local {
			root_id,
			root_path,
			relative,
		} => {
			tokio::task::spawn_blocking(move || list_local_entries(&root_id, &root_path, &relative))
			. await
			. map_err(|error| format!("folder listing task failed: {error}"))?
		}
		ListRequest::Saf {
			root_id,
			tree_uri,
			parent_document_id,
			parent_segments,
			documents,
		} => {
			tokio::task::spawn_blocking(move || {
				list_saf_entries(
					&root_id,
					&tree_uri,
					&parent_document_id,
					&parent_segments,
					&documents,
				)
			})
			. await
			. map_err(|error| format!("folder listing task failed: {error}"))?
		}
		ListRequest::WebDav {
			server_id,
			url,
			username,
			password,
			crumbs,
		} => {
			let raw_entries = webdav::list_remote(&url, &username, &password).await?;
			let mut entries = Vec::new();
			for raw in raw_entries {
				if raw.is_dir {
					let mut child_crumbs = crumbs.clone();
					child_crumbs.push(Crumb {
						name: raw.name.clone(),
						url: raw.url.clone(),
					});
					let location = ExplorerLocation::WebDav {
						server_id: server_id.clone(),
						url: raw.url,
						crumbs: child_crumbs,
					};
					entries.push(ExplorerEntry::folder(raw.name, location));
				} else {
					let audio_content_type = raw.content_type.as_deref().is_some_and(
						|value| value.to_ascii_lowercase().starts_with("audio/"),
					);
					if is_audio_file(&raw.name) || audio_content_type {
						entries.push(
							ExplorerEntry::track(Track::webdav(&server_id, &raw.url, &raw.name)),
						);
					}
				}
			}
			entries.sort_by(|left, right| {
				let left_folder = left.kind == ExplorerEntryKind::Folder;
				let right_folder = right.kind == ExplorerEntryKind::Folder;
				right_folder
				. cmp(&left_folder)
				. then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
			});
			Ok(entries)
		}
	}
}

fn list_local_entries(
	root_id: &str,
	root_path: &Path,
	relative: &str,
) -> Result<Vec<ExplorerEntry>, String> {
	let mut current_path = root_path.to_path_buf();
	for part in relative.split('/').filter(|part| !part.is_empty()) {
		if part == "." || part == ".." {
			return Err("That folder path is not valid.".to_string());
		}
		current_path.push(part);
	}
	if !current_path.is_dir() {
		return Err(format!("Folder not found: {}", current_path.display()));
	}
	let read_dir = (
		std::fs::read_dir(&current_path)
		. map_err(|error| format!("Could not open {}: {error}", current_path.display()))?
	);
	let mut entries = Vec::new();
	for entry in read_dir {
		let Ok(entry) = entry else {
			continue;
		};
		let name = entry.file_name().to_string_lossy().into_owned();
		let path = entry.path();
		let Ok(metadata) = std::fs::metadata(&path) else {
			continue;
		};
		if metadata.is_dir() {
			let child_relative = if relative.is_empty() { name.clone() } else { format!("{relative}/{name}") };
			entries.push(ExplorerEntry::folder(
				name,
				ExplorerLocation::Local {
					root_id: root_id.to_string(),
					relative: child_relative,
				},
			));
		} else if metadata.is_file() && is_audio_file(&name) {
			entries.push(ExplorerEntry::track(Track::local(&path)));
		}
	}
	entries.sort_by(|left, right| {
		let left_folder = left.kind == ExplorerEntryKind::Folder;
		let right_folder = right.kind == ExplorerEntryKind::Folder;
		right_folder
		. cmp(&left_folder)
		. then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
	});
	Ok(entries)
}

fn list_saf_entries(
	root_id: &str,
	tree_uri: &str,
	parent_document_id: &str,
	parent_segments: &[SafSegment],
	documents: &Arc<dyn DocumentProvider>,
) -> Result<Vec<ExplorerEntry>, String> {
	let raw_entries = documents.list_documents(tree_uri, parent_document_id)?;
	let mut entries = Vec::new();
	for raw in raw_entries {
		if raw.is_dir {
			let mut segments = parent_segments.to_vec();
			segments.push(SafSegment {
				name: raw.name.clone(),
				document_id: raw.document_id,
			});
			let location = ExplorerLocation::Saf {
				root_id: root_id.to_string(),
				segments,
			};
			entries.push(ExplorerEntry::folder(raw.name, location));
		} else if is_audio_file(&raw.name) {
			entries.push(ExplorerEntry::track(Track::saf(
				root_id,
				&raw.document_id,
				&raw.uri,
				&raw.name,
				parent_segments.to_vec(),
			)));
		}
	}
	entries.sort_by(|left, right| {
		let left_folder = left.kind == ExplorerEntryKind::Folder;
		let right_folder = right.kind == ExplorerEntryKind::Folder;
		right_folder
		. cmp(&left_folder)
		. then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
	});
	Ok(entries)
}

fn local_loudness_fingerprint(path: &Path) -> Option<String> {
	let metadata = std::fs::metadata(path).ok()?;
	if !metadata.is_file() {
		return None;
	}
	let modified = metadata
	. modified()
	. ok()
	. and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
	. map(|duration| format!("{}.{}", duration.as_secs(), duration.subsec_nanos()))
	. unwrap_or_else(|| "unknown".to_string());
	Some(format!("local:{}:{modified}", metadata.len()))
}

fn cached_loudness_fingerprint(path: &Path) -> Option<String> {
	let metadata = std::fs::metadata(path).ok()?;
	if !metadata.is_file() {
		return None;
	}
	Some(format!("cache:{}", metadata.len()))
}

fn normalize_remote_details(
	name: &str,
	url: &str,
	folder: &str,
) -> Result<(String, String, String), String> {
	let normalized = webdav::normalize_remote_url(url)?;
	let normalized_folder = webdav::normalize_remote_folder(folder)?;
	let fallback_name = (
		normalized_folder
		. rsplit('/')
		. next()
		. filter(|value| !value.is_empty())
		. map(str::to_string)
		. or_else(|| {
			url::Url::parse(&normalized)
			. ok()
			. and_then(|parsed| parsed.host_str().map(str::to_string))
		})
		. unwrap_or_else(|| "WebDAV".to_string())
	);
	let trimmed = name.trim();
	let display_name = if trimmed.is_empty() {
		fallback_name
	} else {
		trimmed.to_string()
	};
	Ok((normalized, normalized_folder, display_name))
}

fn path_key(path: &Path) -> String {
	let text = path.to_string_lossy().replace('\\', "/");
	if cfg!(windows) {
		text.to_lowercase().trim_end_matches('/').to_string()
	} else {
		text.trim_end_matches('/').to_string()
	}
}

fn load_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
	match std::fs::read(path) {
		Ok(bytes) => {
			let value = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
			Ok(Some(value))
		}
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
		Err(error) => Err(error.to_string()),
	}
}

fn write_json<T: serde::Serialize>(path: &Path, value: &T) -> Result<(), String> {
	let parent = path.parent().ok_or_else(|| "path has no parent folder".to_string())?;
	std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
	let json = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
	let temp = path.with_extension("json.tmp");
	std::fs::write(&temp, &json).map_err(|error| error.to_string())?;
	if let Err(first_error) = std::fs::rename(&temp, path) {
		if path.exists() {
			std::fs::remove_file(path).map_err(|error| error.to_string())?;
			std::fs::rename(&temp, path)
			. map_err(|error| format!("{first_error}; retry failed: {error}"))?;
		} else {
			return Err(first_error.to_string());
		}
	}
	Ok(())
}
