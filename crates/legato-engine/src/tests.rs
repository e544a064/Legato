use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use crate::audio::decoder::{MediaInput, TrackDecoder, write_test_wav};
use crate::audio::{AudioBackend, AudioCommand, AudioPlan, AudioSignal, StreamSource};
use crate::cache::{CacheDownloadOutcome, CacheManager, download_to_cache};
use crate::documents::{DocumentEntry, DocumentInfo, DocumentProvider, ReadSeek};
use crate::engine::{
	EngineConfig,
	EngineHandle,
	Signal,
	portable_base_dir,
	resolve_native_paths,
	spawn_with_signals_for_tests,
};
use crate::model::{
	AppSnapshot,
	Command,
	Crumb,
	ExplorerLocation,
	NoticeKind,
	PlaybackStatus,
	RemoteConfig,
	Track,
	TrackLocator,
};
use crate::secrets::{MemorySecretStore, SecretStore, remote_secret_key};

#[derive(Default)]
struct FakeAudioState {
	commands: Mutex<Vec<AudioCommand>>,
	paused: AtomicBool,
	muted: AtomicBool,
	volume_bits: AtomicU32,
	played_frames: AtomicU64,
	sample_rate: AtomicU32,
}

#[derive(Clone)]
struct FakeAudio {
	state: Arc<FakeAudioState>,
}

impl FakeAudio {
	fn new() -> Self {
		let state = FakeAudioState::default();
		state.volume_bits.store(0.8_f32.to_bits(), Ordering::Relaxed);
		state.sample_rate.store(48_000, Ordering::Relaxed);
		Self {
			state: Arc::new(state),
		}
	}

	fn commands(&self) -> Vec<AudioCommand> {
		self.state.commands.lock().unwrap().clone()
	}

	fn loads(&self) -> Vec<AudioPlan> {
		self
		. commands()
		. into_iter()
		. filter_map(|command| match command {
			AudioCommand::Load(plan) => Some(plan),
			_ => None,
		})
		. collect()
	}

	fn last_plan(&self) -> AudioPlan {
		self.loads().last().cloned().expect("expected at least one audio plan")
	}

	fn applied_gain(&self, queue_id: u64) -> Option<f32> {
		self
		. commands()
		. into_iter()
		. rev()
		. find_map(|command| match command {
			AudioCommand::ApplyTrackGain { queue_id: id, gain } if id == queue_id => Some(gain),
			_ => None,
		})
	}

	fn stop_count(&self) -> usize {
		self
		. commands()
		. iter()
		. filter(|command| matches!(command, AudioCommand::Stop))
		. count()
	}

	fn set_played_frames(&self, frames: u64) {
		self.state.played_frames.store(frames, Ordering::Release);
	}

	fn paused(&self) -> bool {
		self.state.paused.load(Ordering::Acquire)
	}

	fn muted(&self) -> bool {
		self.state.muted.load(Ordering::Acquire)
	}

	fn volume(&self) -> f32 {
		f32::from_bits(self.state.volume_bits.load(Ordering::Acquire))
	}
}

impl AudioBackend for FakeAudio {
	fn set_paused(&self, paused: bool) {
		self.state.paused.store(paused, Ordering::Release);
	}

	fn set_muted(&self, muted: bool) {
		self.state.muted.store(muted, Ordering::Release);
	}

	fn set_volume(&self, volume: f32) {
		self.state.volume_bits.store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Release);
	}

	fn send(&self, command: AudioCommand) {
		self.state.commands.lock().unwrap().push(command);
	}

	fn played_frames(&self) -> u64 {
		self.state.played_frames.load(Ordering::Acquire)
	}

	fn sample_rate(&self) -> u32 {
		self.state.sample_rate.load(Ordering::Acquire)
	}
}

struct TestEngine {
	handle: EngineHandle,
	audio: FakeAudio,
	signals: tokio::sync::mpsc::UnboundedSender<Signal>,
	secrets: Arc<dyn SecretStore>,
	data_dir: PathBuf,
	cache_dir: PathBuf,
}

struct FlakySecretStore {
	inner: MemorySecretStore,
	failures: AtomicU32,
	gets: AtomicU32,
}

impl FlakySecretStore {
	fn new(inner: MemorySecretStore, failures: u32) -> Self {
		Self {
			inner,
			failures: AtomicU32::new(failures),
			gets: AtomicU32::new(0),
		}
	}

	fn gets(&self) -> u32 {
		self.gets.load(Ordering::Acquire)
	}
}

impl SecretStore for FlakySecretStore {
	fn get(&self, key: &str) -> Result<Option<String>, String> {
		self.gets.fetch_add(1, Ordering::AcqRel);
		let remaining = self.failures.load(Ordering::Acquire);
		if remaining > 0 {
			self.failures.store(remaining - 1, Ordering::Release);
			return Err("credential store context unavailable".to_string());
		}
		self.inner.get(key)
	}

	fn set(&self, key: &str, value: &str) -> Result<(), String> {
		self.inner.set(key, value)
	}

	fn delete(&self, key: &str) -> Result<(), String> {
		self.inner.delete(key)
	}
}

impl TestEngine {
	fn start(temp: &tempfile::TempDir) -> Self {
		let data_dir = temp.path().join("data");
		let cache_dir = temp.path().join("cache");
		Self::start_at(data_dir, cache_dir)
	}

	fn start_at(data_dir: PathBuf, cache_dir: PathBuf) -> Self {
		Self::start_at_with_documents(data_dir, cache_dir, None)
	}

	fn start_with_secrets_at(
		data_dir: PathBuf,
		cache_dir: PathBuf,
		secrets: Arc<dyn SecretStore>,
	) -> Self {
		Self::start_with_store_and_documents(data_dir, cache_dir, secrets, None)
	}

	fn start_at_with_documents(
		data_dir: PathBuf,
		cache_dir: PathBuf,
		documents: Option<Arc<dyn DocumentProvider>>,
	) -> Self {
		let secrets: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
		Self::start_with_store_and_documents(data_dir, cache_dir, secrets, documents)
	}

	fn start_with_store_and_documents(
		data_dir: PathBuf,
		cache_dir: PathBuf,
		secrets: Arc<dyn SecretStore>,
		documents: Option<Arc<dyn DocumentProvider>>,
	) -> Self {
		let audio = FakeAudio::new();
		let config = EngineConfig::for_tests(data_dir.clone(), cache_dir.clone(), secrets.clone());
		let config = match documents {
			Some(documents) => config.with_documents(documents),
			None => config,
		};
		let (handle, signals) = spawn_with_signals_for_tests(
			config,
			Arc::new(audio.clone()),
			|_| {},
		);
		let engine = Self {
			handle,
			audio,
			signals,
			secrets,
			data_dir,
			cache_dir,
		};
		engine.wait_ready();
		engine
	}

	fn wait_ready(&self) -> Arc<AppSnapshot> {
		self.wait_for("initial snapshot", |snapshot| snapshot.revision > 0)
	}

	fn send(&self, command: Command) {
		self.handle.send(command);
	}

	fn wait_for(&self, label: &str, predicate: impl Fn(&AppSnapshot) -> bool) -> Arc<AppSnapshot> {
		let deadline = Instant::now() + Duration::from_secs(8);
		loop {
			let snapshot = self.handle.latest();
			if predicate(&snapshot) {
				return snapshot;
			}
			if Instant::now() >= deadline {
				panic!(
					"timed out waiting for {label}; latest revision={} queue={:?} playback={:?} explorer={:?} notice={:?}",
					snapshot.revision,
					snapshot
					. queue
					. items
					. iter()
					. map(|entry| entry.track.name.as_str())
					. collect::<Vec<_>>(),
					snapshot.playback,
					(
						snapshot.explorer.title.clone(),
						snapshot.explorer.loading,
						snapshot.explorer.error.clone(),
						snapshot
						. explorer
						. entries
						. iter()
						. map(|entry| entry.name.as_str())
						. collect::<Vec<_>>(),
					),
					snapshot.notice.as_ref().map(|notice| notice.message.as_str()),
				);
			}
			std::thread::sleep(Duration::from_millis(10));
		}
	}

	fn wait_until(&self, label: &str, predicate: impl Fn() -> bool) {
		let deadline = Instant::now() + Duration::from_secs(8);
		while !predicate() {
			if Instant::now() >= deadline {
				panic!("timed out waiting for {label}");
			}
			std::thread::sleep(Duration::from_millis(10));
		}
	}

	fn inject(&self, signal: AudioSignal) {
		let _ = self.signals.send(Signal::Audio(signal));
	}

	fn shutdown(self) {
		self.handle.shutdown();
	}
}

fn wav_bytes(sample_rate: u32, frames: usize, value: f32) -> Vec<u8> {
	let data_len = (frames * 4) as u32;
	let mut bytes = Vec::with_capacity(44 + data_len as usize);
	bytes.extend_from_slice(b"RIFF");
	bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
	bytes.extend_from_slice(b"WAVE");
	bytes.extend_from_slice(b"fmt ");
	bytes.extend_from_slice(&16_u32.to_le_bytes());
	bytes.extend_from_slice(&1_u16.to_le_bytes());
	bytes.extend_from_slice(&2_u16.to_le_bytes());
	bytes.extend_from_slice(&sample_rate.to_le_bytes());
	bytes.extend_from_slice(&(sample_rate * 4).to_le_bytes());
	bytes.extend_from_slice(&4_u16.to_le_bytes());
	bytes.extend_from_slice(&16_u16.to_le_bytes());
	bytes.extend_from_slice(b"data");
	bytes.extend_from_slice(&data_len.to_le_bytes());
	let sample = (value.clamp(-1.0, 1.0) * 32767.0).round() as i16;
	for _ in 0..frames {
		bytes.extend_from_slice(&sample.to_le_bytes());
		bytes.extend_from_slice(&sample.to_le_bytes());
	}
	bytes
}

fn write_wav(path: &Path, sample_rate: u32, frames: usize, value: f32) {
	if let Some(parent) = path.parent() {
		std::fs::create_dir_all(parent).unwrap();
	}
	std::fs::write(path, wav_bytes(sample_rate, frames, value)).unwrap();
}

fn write_tone_wav(path: &Path, sample_rate: u32, seconds: f32, amplitude: f32) {
	if let Some(parent) = path.parent() {
		std::fs::create_dir_all(parent).unwrap();
	}
	let frames = (sample_rate as f32 * seconds).round() as usize;
	let samples: Vec<f32> = (0..frames)
	. map(|index| {
		let phase = std::f64::consts::TAU * 997.0 * index as f64 / sample_rate as f64;
		(phase.sin() * amplitude as f64) as f32
	})
	. collect();
	write_test_wav(path, sample_rate, &samples, &samples);
}

fn track_names(snapshot: &AppSnapshot) -> Vec<String> {
	snapshot.queue.items.iter().map(|entry| entry.track.name.clone()).collect()
}

#[test]
fn local_folders_queue_transport_and_settings_flow() {
	let temp = tempfile::tempdir().unwrap();
	let music = temp.path().join("My Music");
	write_wav(&music.join("a.wav"), 48_000, 480, 0.25);
	write_wav(&music.join("b.wav"), 48_000, 480, 0.25);
	write_wav(&music.join("c.wav"), 48_000, 480, 0.25);
	write_wav(&music.join("Album").join("deep.flac"), 44_100, 441, 0.25);
	std::fs::write(music.join("notes.txt"), "not music").unwrap();
	let engine = TestEngine::start(&temp);
	// Keep audio load counts deterministic: background loudness analysis sends plan updates.
	engine.send(Command::SetLoudnessNormalization { enabled: false });
	engine.wait_for("loudness normalization off", |snapshot| {
		!snapshot.settings.loudness_normalization
	});

	engine.send(Command::AddLocalRoot { path: music.to_string_lossy().into_owned() });
	let snapshot = engine.wait_for(
		"local root added",
		|snapshot| snapshot.settings.local_roots.len() == 1,
	);
	assert_eq!(snapshot.settings.local_roots[0].name, "My Music");
	let root_id = snapshot.settings.local_roots[0].id.clone();

	// Adding the same folder again is rejected without duplicating it.
	engine.send(Command::AddLocalRoot { path: music.to_string_lossy().into_owned() });
	let snapshot = engine.wait_for("duplicate notice", |snapshot| {
		snapshot.notice.as_ref().is_some_and(|notice| notice.message.contains("already"))
	});
	assert_eq!(snapshot.settings.local_roots.len(), 1);

	engine.send(Command::OpenLocation(ExplorerLocation::Local {
		root_id: root_id.clone(),
		relative: String::new(),
	}));
	let snapshot = engine.wait_for("root folder listing", |snapshot| {
		!snapshot.explorer.loading && snapshot.explorer.entries.len() == 4
	});
	let names: Vec<&str> = (
		snapshot
		. explorer
		. entries
		. iter()
		. map(|entry| entry.name.as_str())
		. collect()
	);
	assert_eq!(names, vec!["Album", "a.wav", "b.wav", "c.wav"]);
	assert!(snapshot.explorer.can_go_back == false);
	assert_eq!(snapshot.explorer.breadcrumbs.len(), 1);
	assert!(snapshot.explorer.back_location.is_none());

	let folder_location = snapshot.explorer.entries[0].location.clone().unwrap();
	engine.send(Command::OpenLocation(folder_location));
	let snapshot = engine.wait_for("subfolder listing", |snapshot| {
		snapshot.explorer.title == "Album"
		&& !snapshot.explorer.loading
		&& snapshot.explorer.entries.len() == 1
	});
	assert_eq!(snapshot.explorer.entries[0].name, "deep.flac");
	assert_eq!(snapshot.explorer.breadcrumbs.len(), 2);
	assert!(snapshot.explorer.can_go_back);
	assert_eq!(
		snapshot.explorer.back_location,
		Some(ExplorerLocation::Local {
			root_id: root_id.clone(),
			relative: String::new(),
		}),
	);
	engine.send(Command::GoBack);
	let snapshot = engine.wait_for("back navigation", |snapshot| {
		snapshot.explorer.title == "My Music"
		&& !snapshot.explorer.loading
		&& snapshot.explorer.entries.len() == 4
	});
	assert!(snapshot.explorer.can_go_forward);
	assert!(snapshot.explorer.back_location.is_none());
	let tracks: HashMap<String, Track> = snapshot
	. explorer
	. entries
	. iter()
	. filter_map(|entry| entry.track.clone().map(|track| (track.name.clone(), track)))
	. collect();
	let a = tracks["a.wav"].clone();
	let b = tracks["b.wav"].clone();
	let c = tracks["c.wav"].clone();

	// Adding to an empty queue selects the first item but does not start audio.
	engine.send(Command::AddToQueue { track: a.clone() });
	let snapshot = engine.wait_for("a queued", |snapshot| snapshot.queue.items.len() == 1);
	assert_eq!(snapshot.playback.status, PlaybackStatus::Stopped);
	assert_eq!(snapshot.queue.current_index, Some(0));
	assert!(engine.audio.loads().is_empty());
	engine.send(Command::AddToQueue { track: b.clone() });
	let snapshot = engine.wait_for("b queued", |snapshot| snapshot.queue.items.len() == 2);
	assert_eq!(track_names(&snapshot), vec!["a.wav", "b.wav"]);
	assert_eq!(snapshot.queue.current_index, Some(0));

	// Play now inserts after the current track and switches to the new track.
	engine.send(Command::PlayNow { track: c.clone() });
	let snapshot = engine.wait_for("play now c", |snapshot| {
		snapshot.queue.items.len() == 3 && snapshot.queue.current_index == Some(
			1,
		) && snapshot.playback.status == PlaybackStatus::Playing
	});
	assert_eq!(track_names(&snapshot), vec!["a.wav", "c.wav", "b.wav"]);
	assert_eq!(snapshot.queue.current().unwrap().track.name, "c.wav");
	assert_eq!(snapshot.playback.duration_ms, 10);
	let plan = engine.audio.last_plan();
	assert_eq!(plan.current.track.name, "c.wav");
	assert_eq!(
		plan.upcoming.iter().map(|item| item.track.name.as_str()).collect::<Vec<_>>(),
		vec!["b.wav"],
	);
	assert!(!plan.cycle);

	// Play next inserts after the current track without switching to it.
	let loads_before = engine.audio.loads().len();
	engine.send(Command::PlayNext { track: a.clone() });
	let snapshot = engine.wait_for("play next a", |snapshot| snapshot.queue.items.len() == 4);
	assert_eq!(track_names(&snapshot), vec!["a.wav", "c.wav", "a.wav", "b.wav"]);
	assert_eq!(snapshot.queue.current_index, Some(1));
	assert_eq!(engine.audio.loads().len(), loads_before + 1);
	let plan = engine.audio.last_plan();
	assert_eq!(plan.session, engine.audio.loads().last().unwrap().session);
	assert_eq!(
		plan.upcoming.iter().map(|item| item.track.name.as_str()).collect::<Vec<_>>(),
		vec!["a.wav", "b.wav"],
	);

	// Add to queue appends and updates the upcoming plan.
	engine.send(Command::AddToQueue { track: c.clone() });
	let snapshot = engine.wait_for("add c to queue", |snapshot| snapshot.queue.items.len() == 5);
	assert_eq!(track_names(&snapshot), vec!["a.wav", "c.wav", "a.wav", "b.wav", "c.wav"]);
	assert_eq!(snapshot.queue.current_index, Some(1));
	let plan = engine.audio.last_plan();
	assert_eq!(
		plan.upcoming.iter().map(|item| item.track.name.as_str()).collect::<Vec<_>>(),
		vec!["a.wav", "b.wav", "c.wav"]
	);

	// Pausing and resuming reuses the loaded audio session.
	let loads_before = engine.audio.loads().len();
	engine.send(Command::PlayPause);
	let snapshot = engine.wait_for(
		"paused",
		|snapshot| snapshot.playback.status == PlaybackStatus::Paused,
	);
	assert!(engine.audio.paused());
	assert_eq!(engine.audio.loads().len(), loads_before);
	assert_eq!(snapshot.queue.current_index, Some(1));
	engine.send(Command::PlayPause);
	let snapshot = engine.wait_for(
		"resumed",
		|snapshot| snapshot.playback.status == PlaybackStatus::Playing,
	);
	assert!(!engine.audio.paused());
	assert_eq!(engine.audio.loads().len(), loads_before);
	assert_eq!(snapshot.queue.current_index, Some(1));

	// Next and previous switch tracks with new audio sessions.
	engine.send(Command::Next);
	let snapshot = engine.wait_for("next", |snapshot| snapshot.queue.current_index == Some(2));
	assert_eq!(snapshot.playback.status, PlaybackStatus::Playing);
	assert_eq!(snapshot.queue.current().unwrap().track.name, "a.wav");
	assert_eq!(engine.audio.last_plan().current.track.name, "a.wav");
	engine.send(Command::Next);
	let snapshot = engine.wait_for(
		"next again",
		|snapshot| snapshot.queue.current_index == Some(3),
	);
	assert_eq!(snapshot.queue.current().unwrap().track.name, "b.wav");
	engine.send(Command::Previous);
	let snapshot = engine.wait_for("previous", |snapshot| snapshot.queue.current_index == Some(2));
	assert_eq!(snapshot.queue.current().unwrap().track.name, "a.wav");
	engine.send(Command::Previous);
	let snapshot = engine.wait_for(
		"previous again",
		|snapshot| snapshot.queue.current_index == Some(1),
	);
	assert_eq!(snapshot.queue.current().unwrap().track.name, "c.wav");

	// Removing the current track advances to the next one.
	engine.send(Command::RemoveQueueItem { queue_id: snapshot.queue.current().unwrap().id });
	let snapshot = engine.wait_for("current removed", |snapshot| snapshot.queue.items.len() == 4);
	assert_eq!(track_names(&snapshot), vec!["a.wav", "a.wav", "b.wav", "c.wav"]);
	assert_eq!(snapshot.queue.current().unwrap().track.name, "a.wav");
	assert_eq!(snapshot.queue.current_index, Some(1));
	assert_eq!(snapshot.playback.status, PlaybackStatus::Playing);
	assert_eq!(engine.audio.last_plan().current.track.name, "a.wav");

	// Seeking restarts the current track at the requested position.
	engine.send(Command::Seek { position_ms: 5 });
	let snapshot = engine.wait_for("seeked", |snapshot| snapshot.playback.position_ms == 5);
	assert_eq!(snapshot.playback.status, PlaybackStatus::Playing);
	assert_eq!(engine.audio.last_plan().start_ms, 5);
	assert!(!engine.audio.paused());

	// Volume and mute are tracked independently so loudness compensation can
	// adjust the volume bar without losing the user's volume while muted.
	engine.send(Command::SetVolume { volume: 0.5 });
	engine.wait_for("volume", |snapshot| (snapshot.playback.volume - 0.5).abs() < 0.001);
	assert!((engine.audio.volume() - 0.5).abs() < 0.001);
	engine.send(Command::ToggleMute);
	let snapshot = engine.wait_for("muted", |snapshot| snapshot.playback.muted);
	assert_eq!(snapshot.playback.status, PlaybackStatus::Playing);
	assert!(engine.audio.muted());
	assert!((engine.audio.volume() - 0.5).abs() < 0.001);
	engine.send(Command::ToggleMute);
	engine.wait_for("unmuted", |snapshot| !snapshot.playback.muted);
	assert!(!engine.audio.muted());
	assert!((engine.audio.volume() - 0.5).abs() < 0.001);

	// Shuffle and repeat update the plan for the loaded session.
	let session_before = engine.audio.last_plan().session;
	engine.send(Command::ToggleShuffle);
	let snapshot = engine.wait_for("shuffle on", |snapshot| snapshot.queue.shuffle);
	assert_eq!(snapshot.queue.current().unwrap().track.name, "a.wav");
	engine.send(Command::CycleRepeat);
	let snapshot = engine.wait_for(
		"repeat all",
		|snapshot| snapshot.queue.repeat == crate::model::RepeatMode::All,
	);
	assert!(snapshot.queue.shuffle);
	assert!(engine.audio.last_plan().cycle);
	assert_eq!(engine.audio.last_plan().session, session_before);
	engine.send(Command::ToggleShuffle);
	engine.wait_for("shuffle off", |snapshot| !snapshot.queue.shuffle);
	engine.send(Command::CycleRepeat);
	engine.wait_for(
		"repeat one",
		|snapshot| snapshot.queue.repeat == crate::model::RepeatMode::One,
	);
	let plan = engine.audio.last_plan();
	assert!(plan.cycle);
	assert_eq!(plan.upcoming.len(), 1);
	assert_eq!(plan.upcoming[0].track.name, "a.wav");
	engine.send(Command::CycleRepeat);
	engine.wait_for(
		"pause after current",
		|snapshot| snapshot.queue.repeat == crate::model::RepeatMode::PauseAfterCurrent,
	);
	let plan = engine.audio.last_plan();
	assert!(!plan.cycle);
	assert!(plan.upcoming.is_empty());
	assert_eq!(plan.session, session_before);
	engine.send(Command::CycleRepeat);
	engine.wait_for(
		"repeat off",
		|snapshot| snapshot.queue.repeat == crate::model::RepeatMode::Off,
	);

	// Moving a queue item keeps the current track selected and updates the plan.
	let snapshot = engine.handle.latest();
	let current_id = snapshot.queue.current().unwrap().id;
	let last_id = snapshot.queue.items.last().unwrap().id;
	engine.send(Command::MoveQueueItem { queue_id: last_id, to_index: 0 });
	let snapshot = engine.wait_for(
		"queue reordered",
		|snapshot| snapshot.queue.items[0].id == last_id,
	);
	assert_eq!(snapshot.queue.current().unwrap().id, current_id);
	assert_eq!(snapshot.queue.current_index, Some(3));

	// Clearing while playing keeps only the current track and continues playback.
	let stops_before = engine.audio.stop_count();
	let loads_before = engine.audio.loads().len();
	let session_before = engine.audio.last_plan().session;
	engine.send(Command::ClearQueue);
	let snapshot = engine.wait_for("queue cleared", |snapshot| snapshot.queue.items.len() == 1);
	assert_eq!(snapshot.queue.current().unwrap().id, current_id);
	assert_eq!(snapshot.queue.current_index, Some(0));
	assert_eq!(snapshot.playback.status, PlaybackStatus::Playing);
	assert_eq!(engine.audio.stop_count(), stops_before);
	assert_eq!(engine.audio.loads().len(), loads_before + 1);
	let plan = engine.audio.last_plan();
	assert_eq!(plan.session, session_before);
	assert_eq!(plan.current.queue_id, current_id);
	assert!(plan.upcoming.is_empty());

	// Removing the local root resets the explorer if it was showing that root.
	engine.send(Command::OpenLocation(ExplorerLocation::Local {
		root_id: root_id.clone(),
		relative: String::new(),
	}));
	engine.wait_for(
		"root reopened",
		|snapshot| snapshot.explorer.location.is_some() && !snapshot.explorer.loading,
	);
	engine.send(Command::RemoveLocalRoot { id: root_id });
	let snapshot = engine.wait_for(
		"root removed",
		|snapshot| snapshot.settings.local_roots.is_empty(),
	);
	assert!(snapshot.explorer.location.is_none());
}

#[test]
fn go_parent_moves_up_within_the_source_and_keeps_history() {
	let temp = tempfile::tempdir().unwrap();
	let music = temp.path().join("music");
	std::fs::create_dir_all(music.join("Album").join("Sub")).unwrap();
	let engine = TestEngine::start(&temp);
	engine.send(Command::AddLocalRoot { path: music.to_string_lossy().into_owned() });
	let snapshot = engine.wait_for(
		"root added",
		|snapshot| snapshot.settings.local_roots.len() == 1,
	);
	let root_id = snapshot.settings.local_roots[0].id.clone();
	engine.send(Command::OpenLocation(ExplorerLocation::Local {
		root_id: root_id.clone(),
		relative: "Album/Sub".to_string(),
	}));
	let snapshot = engine.wait_for(
		"nested folder opened",
		|snapshot| snapshot.explorer.title == "Sub" && !snapshot.explorer.loading,
	);
	assert_eq!(snapshot.explorer.breadcrumbs.len(), 3);

	engine.send(Command::GoParent);
	let snapshot = engine.wait_for(
		"parent album",
		|snapshot| snapshot.explorer.title == "Album" && !snapshot.explorer.loading,
	);
	assert_eq!(snapshot.explorer.breadcrumbs.len(), 2);
	assert!(snapshot.explorer.can_go_back);
	assert!(!snapshot.explorer.can_go_forward);
	assert_eq!(
		snapshot.explorer.back_location,
		Some(ExplorerLocation::Local {
			root_id: root_id.clone(),
			relative: "Album/Sub".to_string(),
		}),
	);

	engine.send(Command::GoParent);
	let snapshot = engine.wait_for(
		"source root",
		|snapshot| snapshot.explorer.title == "music" && !snapshot.explorer.loading,
	);
	assert_eq!(snapshot.explorer.breadcrumbs.len(), 1);
	engine.send(Command::GoParent);
	std::thread::sleep(Duration::from_millis(80));
	let snapshot = engine.handle.latest();
	assert_eq!(snapshot.explorer.title, "music");
	assert_eq!(snapshot.explorer.breadcrumbs.len(), 1);

	engine.send(Command::GoBack);
	let snapshot = engine.wait_for(
		"history back to album",
		|snapshot| snapshot.explorer.title == "Album" && !snapshot.explorer.loading,
	);
	assert!(snapshot.explorer.can_go_forward);
	engine.shutdown();
}

#[test]
fn clear_queue_while_paused_keeps_current_track_and_paused_state() {
	let temp = tempfile::tempdir().unwrap();
	let music = temp.path().join("music");
	let a = Track::local(&music.join("a.wav"));
	let b = Track::local(&music.join("b.wav"));
	let c = Track::local(&music.join("c.wav"));
	let engine = TestEngine::start(&temp);
	engine.send(Command::AddToQueue { track: a });
	engine.send(Command::AddToQueue { track: b });
	engine.send(Command::AddToQueue { track: c });
	let snapshot = engine.wait_for("queue filled", |snapshot| snapshot.queue.items.len() == 3);
	let b_id = snapshot.queue.items[1].id;
	engine.send(Command::PlayQueueItem { queue_id: b_id });
	engine.wait_for("playing b", |snapshot| {
		snapshot.playback.status == PlaybackStatus::Playing
		&& snapshot.queue.current_index == Some(1)
	});
	engine.send(Command::PlayPause);
	engine.wait_for("paused", |snapshot| snapshot.playback.status == PlaybackStatus::Paused);
	let stops_before = engine.audio.stop_count();
	let loads_before = engine.audio.loads().len();
	let session_before = engine.audio.last_plan().session;
	engine.send(Command::ClearQueue);
	let snapshot = engine.wait_for("queue cleared", |snapshot| snapshot.queue.items.len() == 1);
	assert_eq!(snapshot.queue.items[0].id, b_id);
	assert_eq!(snapshot.queue.current_index, Some(0));
	assert_eq!(snapshot.playback.status, PlaybackStatus::Paused);
	assert!(engine.audio.paused());
	assert_eq!(engine.audio.stop_count(), stops_before);
	assert_eq!(engine.audio.loads().len(), loads_before + 1);
	let plan = engine.audio.last_plan();
	assert_eq!(plan.session, session_before);
	assert_eq!(plan.current.queue_id, b_id);
	assert!(plan.upcoming.is_empty());
	engine.shutdown();
}

#[test]
fn clear_queue_when_stopped_empties_the_queue() {
	let temp = tempfile::tempdir().unwrap();
	let music = temp.path().join("music");
	let a = Track::local(&music.join("a.wav"));
	let b = Track::local(&music.join("b.wav"));
	let engine = TestEngine::start(&temp);
	engine.send(Command::AddToQueue { track: a });
	engine.send(Command::AddToQueue { track: b });
	engine.wait_for("queue filled", |snapshot| snapshot.queue.items.len() == 2);
	engine.send(Command::ClearQueue);
	let snapshot = engine.wait_for("queue cleared", |snapshot| snapshot.queue.items.is_empty());
	assert_eq!(snapshot.queue.current_index, None);
	assert_eq!(snapshot.playback.status, PlaybackStatus::Stopped);
	assert_eq!(snapshot.playback.position_ms, 0);
	engine.shutdown();
}

#[test]
fn clear_queue_with_only_the_active_track_is_a_no_op() {
	let temp = tempfile::tempdir().unwrap();
	let music = temp.path().join("music");
	let a = Track::local(&music.join("a.wav"));
	let engine = TestEngine::start(&temp);
	engine.send(Command::AddToQueue { track: a });
	let snapshot = engine.wait_for("track queued", |snapshot| snapshot.queue.items.len() == 1);
	let a_id = snapshot.queue.items[0].id;
	engine.send(Command::PlayQueueItem { queue_id: a_id });
	engine.wait_for("playing", |snapshot| snapshot.playback.status == PlaybackStatus::Playing);
	let revision_before = engine.handle.latest().revision;
	let loads_before = engine.audio.loads().len();
	engine.send(Command::ClearQueue);
	std::thread::sleep(Duration::from_millis(50));
	let snapshot = engine.handle.latest();
	assert_eq!(snapshot.revision, revision_before);
	assert_eq!(snapshot.queue.items.len(), 1);
	assert_eq!(snapshot.queue.current().unwrap().id, a_id);
	assert_eq!(snapshot.playback.status, PlaybackStatus::Playing);
	assert_eq!(engine.audio.loads().len(), loads_before);
	engine.shutdown();
}

#[test]
fn queue_and_settings_persist_without_autoplay() {
	let temp = tempfile::tempdir().unwrap();
	let data_dir = temp.path().join("data");
	let cache_dir = temp.path().join("cache");
	let music = temp.path().join("music");
	write_wav(&music.join("one.wav"), 48_000, 480, 0.25);
	write_wav(&music.join("two.wav"), 48_000, 480, 0.25);
	let first_track = Track::local(&music.join("one.wav"));
	let second_track = Track::local(&music.join("two.wav"));

	let engine = TestEngine::start_at(data_dir.clone(), cache_dir.clone());
	engine.send(Command::AddLocalRoot { path: music.to_string_lossy().into_owned() });
	engine.wait_for("root added", |snapshot| snapshot.settings.local_roots.len() == 1);
	engine.send(Command::AddToQueue { track: first_track });
	engine.wait_for("first queued", |snapshot| snapshot.queue.items.len() == 1);
	engine.send(Command::AddToQueue { track: second_track });
	engine.wait_for("second queued", |snapshot| snapshot.queue.items.len() == 2);
	engine.send(Command::PlayPause);
	engine.wait_for("playing", |snapshot| snapshot.playback.status == PlaybackStatus::Playing);
	engine.shutdown();
	std::thread::sleep(Duration::from_millis(80));

	let second = TestEngine::start_at(data_dir, cache_dir);
	let snapshot = second.wait_for("restored queue", |snapshot| snapshot.queue.items.len() == 2);
	assert_eq!(track_names(&snapshot), vec!["one.wav", "two.wav"]);
	assert_eq!(snapshot.playback.status, PlaybackStatus::Stopped);
	assert_eq!(snapshot.playback.position_ms, 0);
	assert_eq!(snapshot.settings.local_roots.len(), 1);
	assert!(second.audio.loads().is_empty(), "restored queue must not start playing or load audio");
	second.shutdown();
}

#[test]
fn audio_signals_advance_tracks_update_progress_and_report_errors() {
	let temp = tempfile::tempdir().unwrap();
	let music = temp.path().join("music");
	let a = Track::local(&music.join("a.wav"));
	let b = Track::local(&music.join("b.wav"));
	write_wav(&music.join("a.wav"), 48_000, 4800, 0.25);
	write_wav(&music.join("b.wav"), 48_000, 4800, 0.25);
	let engine = TestEngine::start(&temp);

	engine.send(Command::AddToQueue { track: a });
	engine.send(Command::AddToQueue { track: b });
	let snapshot = engine.wait_for("queue filled", |snapshot| snapshot.queue.items.len() == 2);
	let a_id = snapshot.queue.items[0].id;
	let b_id = snapshot.queue.items[1].id;
	engine.send(Command::PlayPause);
	engine.wait_for("playing", |snapshot| snapshot.playback.status == PlaybackStatus::Playing);
	let first_session = engine.audio.last_plan().session;

	engine.inject(AudioSignal::TrackStarted {
		session: first_session,
		queue_id: a_id,
		start_frame: 100,
		start_ms: 0,
		duration_ms: Some(5000),
		gain: 1.0,
	});
	engine.wait_for("track started", |snapshot| snapshot.playback.duration_ms == 5000);
	engine.audio.set_played_frames(10_100);
	let snapshot = engine.wait_for(
		"progress advanced",
		|snapshot| snapshot.playback.position_ms >= 200,
	);
	assert!(snapshot.playback.position_ms < 220);

	engine.audio.set_played_frames(20_000);
	engine.inject(AudioSignal::TrackStarted {
		session: first_session,
		queue_id: b_id,
		start_frame: 48_100,
		start_ms: 250,
		duration_ms: Some(6000),
		gain: 1.0,
	});
	let snapshot = engine.wait_for(
		"advanced to b",
		|snapshot| snapshot.queue.current_index == Some(1) && snapshot.playback.duration_ms == 6000,
	);
	assert_eq!(snapshot.playback.position_ms, 250);
	assert_eq!(snapshot.queue.current().unwrap().id, b_id);
	engine.audio.set_played_frames(48_100 + 10_100);
	let snapshot = engine.wait_for(
		"new track progress",
		|snapshot| snapshot.playback.position_ms >= 450,
	);
	assert!(snapshot.playback.position_ms <= 470);

	// Signals from an old session are ignored.
	engine.inject(AudioSignal::Ended { session: first_session + 99 });
	std::thread::sleep(Duration::from_millis(40));
	assert_eq!(engine.handle.latest().playback.status, PlaybackStatus::Playing);

	engine.inject(AudioSignal::Ended { session: first_session });
	let snapshot = engine.wait_for(
		"ended",
		|snapshot| snapshot.playback.status == PlaybackStatus::Stopped,
	);
	assert_eq!(snapshot.queue.current_index, Some(1));
	assert_eq!(snapshot.playback.position_ms, 0);

	// Playing after the queue finished restarts the current track in a new session.
	engine.send(Command::PlayPause);
	engine.wait_for("replaying", |snapshot| snapshot.playback.status == PlaybackStatus::Playing);
	let replay_plan = engine.audio.last_plan();
	assert_ne!(replay_plan.session, first_session);
	assert_eq!(replay_plan.current.track.name, "b.wav");
	assert_eq!(replay_plan.start_ms, 0);

	engine.inject(AudioSignal::TrackError {
		session: replay_plan.session,
		queue_id: b_id,
		message: "remote read failed: connection reset".to_string(),
		active: true,
	});
	let snapshot = engine.wait_for("playback error", |snapshot| {
		snapshot.playback.status == PlaybackStatus::Stopped
		&& snapshot.notice.as_ref().is_some_and(
			|notice| notice.kind == NoticeKind::Error && notice.message.contains(
				"remote read failed",
			),
		)
	});
	assert!(snapshot.notice.as_ref().unwrap().message.contains("b.wav"));
}

#[test]
fn pause_after_current_advances_to_next_track_paused() {
	let temp = tempfile::tempdir().unwrap();
	let music = temp.path().join("music");
	let a = Track::local(&music.join("a.wav"));
	let b = Track::local(&music.join("b.wav"));
	write_wav(&music.join("a.wav"), 48_000, 4800, 0.25);
	write_wav(&music.join("b.wav"), 48_000, 4800, 0.25);
	let engine = TestEngine::start(&temp);

	engine.send(Command::AddToQueue { track: a });
	engine.send(Command::AddToQueue { track: b });
	let snapshot = engine.wait_for("queue filled", |snapshot| snapshot.queue.items.len() == 2);
	let a_id = snapshot.queue.items[0].id;
	let b_id = snapshot.queue.items[1].id;
	for _ in 0..3 {
		engine.send(Command::CycleRepeat);
	}
	engine.wait_for(
		"pause after current",
		|snapshot| snapshot.queue.repeat == crate::model::RepeatMode::PauseAfterCurrent,
	);

	engine.send(Command::PlayPause);
	engine.wait_for("playing", |snapshot| snapshot.playback.status == PlaybackStatus::Playing);
	let first_plan = engine.audio.last_plan();
	assert_eq!(first_plan.current.queue_id, a_id);
	assert!(!first_plan.cycle);
	assert!(first_plan.upcoming.is_empty());

	engine.inject(AudioSignal::Ended { session: first_plan.session });
	let snapshot = engine.wait_for("next track paused", |snapshot| {
		snapshot.queue.current_index == Some(1)
		&& snapshot.playback.status == PlaybackStatus::Paused
		&& snapshot.playback.position_ms == 0
	});
	assert_eq!(snapshot.queue.current().unwrap().id, b_id);
	assert_eq!(
		snapshot.queue.repeat,
		crate::model::RepeatMode::PauseAfterCurrent,
	);
	assert!(engine.audio.paused());
	let next_plan = engine.audio.last_plan();
	assert_ne!(next_plan.session, first_plan.session);
	assert_eq!(next_plan.current.queue_id, b_id);
	assert_eq!(next_plan.start_ms, 0);
	assert!(!next_plan.cycle);
	assert!(next_plan.upcoming.is_empty());

	let loads_before = engine.audio.loads().len();
	engine.send(Command::PlayPause);
	engine.wait_for("next track resumed", |snapshot| {
		snapshot.queue.current_index == Some(1)
		&& snapshot.playback.status == PlaybackStatus::Playing
	});
	assert_eq!(engine.audio.loads().len(), loads_before);
	assert!(!engine.audio.paused());
	let resumed_session = next_plan.session;

	engine.inject(AudioSignal::Ended { session: resumed_session });
	let snapshot = engine.wait_for("queue ended", |snapshot| {
		snapshot.queue.current_index == Some(1)
		&& snapshot.playback.status == PlaybackStatus::Stopped
	});
	assert_eq!(snapshot.playback.position_ms, 0);
	assert_eq!(
		snapshot.queue.repeat,
		crate::model::RepeatMode::PauseAfterCurrent,
	);
	engine.shutdown();
}

#[test]
fn local_source_remembers_last_folder_when_reopened() {
	let temp = tempfile::tempdir().unwrap();
	let music = temp.path().join("Music");
	write_wav(&music.join("Album").join("deep.wav"), 48_000, 480, 0.25);
	let engine = TestEngine::start(&temp);
	engine.send(Command::AddLocalRoot { path: music.to_string_lossy().into_owned() });
	let snapshot = engine.wait_for(
		"local root added",
		|snapshot| snapshot.settings.local_roots.len() == 1,
	);
	let root_id = snapshot.settings.local_roots[0].id.clone();
	let root = ExplorerLocation::Local {
		root_id,
		relative: String::new(),
	};
	engine.send(Command::OpenLocation(root.clone()));
	let snapshot = engine.wait_for("root listing", |snapshot| {
		!snapshot.explorer.loading
		&& !snapshot.explorer.entries.is_empty()
	});
	let album = snapshot.explorer.entries[0].location.clone().unwrap();
	engine.send(Command::OpenLocation(album.clone()));
	let snapshot = engine.wait_for("album listing", |snapshot| {
		!snapshot.explorer.loading
		&& snapshot.explorer.error.is_none()
		&& snapshot.explorer.title == "Album"
	});
	assert_eq!(snapshot.explorer.breadcrumbs.len(), 2);

	engine.send(Command::OpenSource(root.clone()));
	let snapshot = engine.wait_for("local source memory restored", |snapshot| {
		!snapshot.explorer.loading
		&& snapshot.explorer.error.is_none()
		&& snapshot.explorer.location.as_ref() == Some(&album)
	});
	assert_eq!(snapshot.explorer.title, "Album");
	assert_eq!(snapshot.explorer.breadcrumbs.len(), 2);

	engine.send(Command::OpenLocation(root.clone()));
	let snapshot = engine.wait_for("explicit local root", |snapshot| {
		!snapshot.explorer.loading
		&& snapshot.explorer.error.is_none()
		&& snapshot.explorer.location.as_ref() == Some(&root)
	});
	assert_eq!(snapshot.explorer.title, "Music");
	assert_eq!(snapshot.explorer.breadcrumbs.len(), 1);

	engine.send(Command::OpenSource(root.clone()));
	let snapshot = engine.wait_for("local source root remembered", |snapshot| {
		!snapshot.explorer.loading
		&& snapshot.explorer.error.is_none()
		&& snapshot.explorer.location.as_ref() == Some(&root)
	});
	assert_eq!(snapshot.explorer.title, "Music");
	engine.shutdown();
}

#[test]
fn remote_source_remembers_last_folder_and_resets_when_config_changes() {
	let wav = wav_bytes(48_000, 480, 0.25);
	let server = start_webdav_server(wav.clone());
	let temp = tempfile::tempdir().unwrap();
	let engine = TestEngine::start(&temp);
	engine.send(Command::SaveRemote {
		id: None,
		name: "Test Dav".to_string(),
		url: server.base_url.clone(),
		folder: "Music".to_string(),
		username: "user".to_string(),
		password: "secret".to_string(),
	});
	let snapshot = engine.wait_for("remote saved", |snapshot| snapshot.settings.remotes.len() == 1);
	let remote_id = snapshot.settings.remotes[0].id.clone();
	let root = ExplorerLocation::WebDav {
		server_id: remote_id.clone(),
		url: server.music_url.clone(),
		crumbs: Vec::new(),
	};
	engine.send(Command::OpenLocation(root.clone()));
	let snapshot = engine.wait_for("remote root listing", |snapshot| {
		!snapshot.explorer.loading
		&& snapshot.explorer.error.is_none()
		&& snapshot.explorer.entries.len() == 1
	});
	assert_eq!(snapshot.explorer.title, "Test Dav");
	let album = ExplorerLocation::WebDav {
		server_id: remote_id.clone(),
		url: server.album_url.clone(),
		crumbs: vec![
			Crumb {
				name: "Test Dav".to_string(),
				url: server.music_url.clone(),
			},
			Crumb {
				name: "Album".to_string(),
				url: server.album_url.clone(),
			},
		],
	};
	engine.send(Command::OpenLocation(album.clone()));
	let snapshot = engine.wait_for("remote album listing", |snapshot| {
		!snapshot.explorer.loading
		&& snapshot.explorer.error.is_none()
		&& snapshot.explorer.location.as_ref() == Some(&album)
	});
	assert_eq!(snapshot.explorer.title, "Album");
	assert_eq!(snapshot.explorer.breadcrumbs.len(), 2);

	engine.send(Command::OpenSource(root.clone()));
	let snapshot = engine.wait_for("remote source memory restored", |snapshot| {
		!snapshot.explorer.loading
		&& snapshot.explorer.error.is_none()
		&& snapshot.explorer.location.as_ref() == Some(&album)
	});
	assert_eq!(snapshot.explorer.title, "Album");
	assert_eq!(snapshot.explorer.breadcrumbs.len(), 2);

	engine.send(Command::OpenLocation(root.clone()));
	let snapshot = engine.wait_for("explicit remote root", |snapshot| {
		!snapshot.explorer.loading
		&& snapshot.explorer.error.is_none()
		&& snapshot.explorer.location.as_ref() == Some(&root)
	});
	assert_eq!(snapshot.explorer.title, "Test Dav");

	engine.send(Command::OpenLocation(album.clone()));
	engine.wait_for("remote album reopened", |snapshot| {
		!snapshot.explorer.loading
		&& snapshot.explorer.error.is_none()
		&& snapshot.explorer.location.as_ref() == Some(&album)
	});
	engine.send(Command::SaveRemote {
		id: Some(remote_id.clone()),
		name: "Test Dav".to_string(),
		url: server.base_url.clone(),
		folder: String::new(),
		username: "user".to_string(),
		password: String::new(),
	});
	engine.wait_for("remote root changed", |snapshot| {
		snapshot.settings.remotes.iter().any(|remote| {
			remote.id == remote_id && remote.folder.is_empty()
		})
	});
	let new_root = ExplorerLocation::WebDav {
		server_id: remote_id,
		url: server.base_url.clone(),
		crumbs: Vec::new(),
	};
	engine.send(Command::OpenSource(new_root.clone()));
	let snapshot = engine.wait_for("changed remote opens new root", |snapshot| {
		!snapshot.explorer.loading
		&& snapshot.explorer.error.is_none()
		&& snapshot.explorer.location.as_ref() == Some(&new_root)
	});
	assert_eq!(snapshot.explorer.title, "Test Dav");
	assert_eq!(snapshot.explorer.breadcrumbs.len(), 1);
	engine.shutdown();
}

struct FakeDocuments {
	root_name: String,
	root_document_id: String,
	children: HashMap<String, Vec<DocumentEntry>>,
	files: HashMap<String, Vec<u8>>,
	released: Mutex<Vec<String>>,
}

impl DocumentProvider for FakeDocuments {
	fn list_documents(
		&self,
		_tree_uri: &str,
		parent_document_id: &str,
	) -> Result<Vec<DocumentEntry>, String> {
		Ok(self.children.get(parent_document_id).cloned().unwrap_or_default())
	}

	fn root_info(&self, _tree_uri: &str) -> Result<DocumentInfo, String> {
		Ok(DocumentInfo {
			name: self.root_name.clone(),
			document_id: self.root_document_id.clone(),
			size: 0,
			modified_ms: None,
		})
	}

	fn fingerprint(&self, uri: &str) -> Result<String, String> {
		let bytes = self.files.get(uri).ok_or_else(|| "document missing".to_string())?;
		Ok(format!("saf:{}", bytes.len()))
	}

	fn open_document(&self, uri: &str) -> Result<Box<dyn ReadSeek>, String> {
		let bytes = self.files.get(uri).ok_or_else(|| "document missing".to_string())?;
		Ok(Box::new(Cursor::new(bytes.clone())))
	}

	fn release_tree(&self, tree_uri: &str) {
		self.released.lock().unwrap().push(tree_uri.to_string());
	}
}

#[test]
fn saf_roots_list_play_and_analyze_documents() {
	let wav = wav_bytes(48_000, 4800, 0.25);
	let tree_uri = "content://com.android.externalstorage.documents/tree/primary%3AMusic";
	let root_id = "primary:Music";
	let folder_id = "primary:Music/Album";
	let file_id = "primary:Music/Album/Track.wav";
	let folder_uri = "content://com.android.externalstorage.documents/tree/primary%3AMusic/document/primary%3AMusic%2FAlbum";
	let file_uri = "content://com.android.externalstorage.documents/tree/primary%3AMusic/document/primary%3AMusic%2FAlbum%2FTrack.wav";
	let mut children = HashMap::new();
	children.insert(
		root_id.to_string(),
		vec![
			DocumentEntry {
				name: "Album".to_string(),
				document_id: folder_id.to_string(),
				uri: folder_uri.to_string(),
				is_dir: true,
				size: 0,
				modified_ms: None,
			},
			DocumentEntry {
				name: "Readme.txt".to_string(),
				document_id: "primary:Music/Readme.txt".to_string(),
				uri: "content://example/Readme.txt".to_string(),
				is_dir: false,
				size: 10,
				modified_ms: None,
			},
		],
	);
	children.insert(
		folder_id.to_string(),
		vec![DocumentEntry {
			name: "Track.wav".to_string(),
			document_id: file_id.to_string(),
			uri: file_uri.to_string(),
			is_dir: false,
			size: wav.len() as u64,
			modified_ms: Some(1_234),
		}],
	);
	let mut files = HashMap::new();
	files.insert(file_uri.to_string(), wav);
	let documents = Arc::new(FakeDocuments {
		root_name: "Music".to_string(),
		root_document_id: root_id.to_string(),
		children,
		files,
		released: Mutex::new(Vec::new()),
	});
	let temp = tempfile::tempdir().unwrap();
	let engine = TestEngine::start_at_with_documents(
		temp.path().join("data"),
		temp.path().join("cache"),
		Some(documents.clone()),
	);
	engine.send(Command::AddSafRoot {
		uri: tree_uri.to_string(),
	});
	let snapshot = engine.wait_for("saf root added", |snapshot| {
		snapshot.settings.saf_roots.len() == 1
	});
	let root = snapshot.settings.saf_roots[0].clone();
	assert_eq!(root.name, "Music");
	assert_eq!(root.document_id, root_id);
	engine.send(Command::OpenSource(ExplorerLocation::Saf {
		root_id: root.id.clone(),
		segments: Vec::new(),
	}));
	let snapshot = engine.wait_for("saf root listing", |snapshot| {
		!snapshot.explorer.loading
		&& snapshot.explorer.error.is_none()
		&& snapshot.explorer.entries.len() == 1
	});
	assert_eq!(snapshot.explorer.title, "Music");
	assert_eq!(snapshot.explorer.entries[0].name, "Album");
	let album = snapshot.explorer.entries[0].location.clone().unwrap();
	engine.send(Command::OpenLocation(album));
	let snapshot = engine.wait_for("saf album listing", |snapshot| {
		!snapshot.explorer.loading
		&& snapshot.explorer.error.is_none()
		&& snapshot.explorer.title == "Album"
	});
	assert_eq!(snapshot.explorer.breadcrumbs.len(), 2);
	let track = snapshot.explorer.entries[0].track.clone().unwrap();
	assert!(matches!(
		&track.locator,
		TrackLocator::Saf { uri, folder, .. }
		if uri == file_uri && folder.len() == 1 && folder[0].name == "Album"
	));
	assert_eq!(
		track.explorer_location(&snapshot.settings).unwrap(),
		ExplorerLocation::Saf {
			root_id: root.id.clone(),
			segments: vec![crate::model::SafSegment {
				name: "Album".to_string(),
				document_id: folder_id.to_string(),
			}],
		},
	);
	engine.send(Command::PlayNow { track });
	let snapshot = engine.wait_for("saf playing", |snapshot| {
		snapshot.playback.status == PlaybackStatus::Playing
	});
	let plan = engine.audio.last_plan();
	assert_eq!(plan.current.source, StreamSource::Saf { uri: file_uri.to_string() });
	assert_eq!(plan.current.track.name, "Track.wav");
	engine.wait_until("saf loudness cached", || {
		engine.data_dir.join("loudness.json").is_file()
	});
	let loudness = std::fs::read_to_string(engine.data_dir.join("loudness.json")).unwrap();
	assert!(loudness.contains("saf|"));
	let queue_id = snapshot.queue.current().unwrap().id;
	assert_eq!(snapshot.queue.items[0].id, queue_id);
	engine.send(Command::RemoveSafRoot { id: root.id });
	engine.wait_for("saf root removed", |snapshot| snapshot.settings.saf_roots.is_empty());
	assert_eq!(documents.released.lock().unwrap().as_slice(), &[tree_uri.to_string()]);
	engine.shutdown();
}

// ---------------------------------------------------------------------------
// Minimal WebDAV + range server for integration tests.
// ---------------------------------------------------------------------------

struct TestWebDav {
	base_url: String,
	music_url: String,
	album_url: String,
	file_url: String,
}

fn start_webdav_server(file_bytes: Vec<u8>) -> TestWebDav {
	let listener = TcpListener::bind("127.0.0.1:0").unwrap();
	let address = listener.local_addr().unwrap();
	let server = TestWebDav {
		base_url: format!("http://{address}/dav/"),
		music_url: format!("http://{address}/dav/Music/"),
		album_url: format!("http://{address}/dav/Music/Album/"),
		file_url: format!("http://{address}/dav/Music/Track%20One.wav"),
	};
	let server_file = file_bytes;
	std::thread::spawn(move || {
		for stream in listener.incoming() {
			let Ok(stream) = stream else {
				break;
			};
			let file_bytes = server_file.clone();
			std::thread::spawn(move || handle_connection(stream, &file_bytes));
		}
	});
	server
}

fn handle_connection(mut stream: TcpStream, file_bytes: &[u8]) {
	let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
	let Ok(clone) = stream.try_clone() else {
		return;
	};
	let mut reader = BufReader::new(clone);
	let mut request_line = String::new();
	if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
		return;
	}
	let mut parts = request_line.split_whitespace();
	let method = parts.next().unwrap_or("").to_string();
	let target = parts.next().unwrap_or("").to_string();
	let mut headers: HashMap<String, String> = HashMap::new();
	loop {
		let mut line = String::new();
		if reader.read_line(&mut line).unwrap_or(0) == 0 {
			break;
		}
		let trimmed = line.trim_end_matches(['\r', '\n']);
		if trimmed.is_empty() {
			break;
		}
		if let Some((name, value)) = trimmed.split_once(':') {
			headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
		}
	}
	let content_length: usize = (
		headers
		. get("content-length")
		. and_then(|value| value.parse().ok())
		. unwrap_or(0)
	);
	if content_length > 0 {
		let mut body = vec![0_u8; content_length];
		let _ = reader.read_exact(&mut body);
	}
	let path = target.split('?').next().unwrap_or(&target).to_string();
	let authorized = (
		headers
		. get("authorization")
		. is_some_and(|value| value == "Basic dXNlcjpzZWNyZXQ=")
	);
	if !authorized {
		let body = b"unauthorized";
		let response = format!(
			"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"Legato Test\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
			body.len()
		);
		let _ = stream.write_all(response.as_bytes());
		let _ = stream.write_all(body);
		return;
	}
	match method.as_str() {
		"PROPFIND" => {
			let xml = match path.as_str() {
				"/dav/" => root_multistatus(),
				"/dav/Music/" => music_multistatus(),
				"/dav/Music/Album/" => album_multistatus(),
				_ => {
					send_response(
						&mut stream,
						"404 Not Found",
						&[("Content-Type", "text/plain")],
						b"not found",
					);
					return;
				}
			};
			send_response(
				&mut stream,
				"207 Multi-Status",
				&[("Content-Type", "application/xml; charset=utf-8")],
				xml.as_bytes(),
			);
		}
		"HEAD" if is_test_audio_path(&path) => {
			let length = file_bytes.len().to_string();
			let response = format!(
				"HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nAccept-Ranges: bytes\r\nContent-Type: audio/wav\r\nConnection: close\r\n\r\n"
			);
			let _ = stream.write_all(response.as_bytes());
		}
		"GET" if is_test_audio_path(&path) => {
			let range = (
				headers
				. get("range")
				. and_then(|value| parse_range(value, file_bytes.len() as u64))
			);
			match range {
				Some((start, end)) => {
					let slice = &file_bytes[start as usize..=end as usize];
					let content_range = format!("bytes {start}-{end}/{}", file_bytes.len());
					let response = format!(
						"HTTP/1.1 206 Partial Content\r\nContent-Range: {content_range}\r\nContent-Length: {}\r\nContent-Type: audio/wav\r\nConnection: close\r\n\r\n",
						slice.len()
					);
					let _ = stream.write_all(response.as_bytes());
					let _ = stream.write_all(slice);
				}
				None => {
					send_response(
						&mut stream,
						"200 OK",
						&[("Content-Type", "audio/wav")],
						file_bytes,
					);
				}
			}
		}
		_ => {
			send_response(
				&mut stream,
				"404 Not Found",
				&[("Content-Type", "text/plain")],
				b"not found",
			);
		}
	}
}

fn is_test_audio_path(path: &str) -> bool {
	path.starts_with("/dav/Music/")
	&& (
		path.ends_with(".wav")
		|| path.ends_with(".mp3")
		|| path.ends_with(".ogg")
	)
}

fn parse_range(value: &str, total: u64) -> Option<(u64, u64)> {
	let spec = value.strip_prefix("bytes=")?;
	let (start, end) = spec.split_once('-')?;
	let start: u64 = start.parse().ok()?;
	if start >= total {
		return None;
	}
	let end = if end.is_empty() { total - 1 } else { end.parse::<u64>().ok()?.min(total - 1) };
	Some((start, end))
}

fn send_response(stream: &mut TcpStream, status: &str, headers: &[(&str, &str)], body: &[u8]) {
	let mut response = format!(
		"HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
		body.len(),
	);
	for (name, value) in headers {
		response.push_str(&format!("{name}: {value}\r\n"));
	}
	response.push_str("\r\n");
	let _ = stream.write_all(response.as_bytes());
	let _ = stream.write_all(body);
}

fn root_multistatus() -> String {
	format!(
		r#"<?xml version="1.0" encoding="utf-8"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/dav/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype><d:displayname>Dav</d:displayname></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:response><d:href>/dav/Music/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype><d:displayname>Music</d:displayname></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:response><d:href>/dav/notes.txt</d:href><d:propstat><d:prop><d:getcontenttype>text/plain</d:getcontenttype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#
	)
}

fn music_multistatus() -> String {
	r#"<?xml version="1.0" encoding="utf-8"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/dav/Music/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype><d:displayname>Music</d:displayname></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:response><d:href>/dav/Music/Track%20One.wav</d:href><d:propstat><d:prop><d:getcontenttype>audio/wav</d:getcontenttype><d:getcontentlength>40000</d:getcontentlength><d:displayname>Track One.wav</d:displayname></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:response><d:href>/dav/Music/cover.jpg</d:href><d:propstat><d:prop><d:getcontenttype>image/jpeg</d:getcontenttype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#
	. to_string()
}

fn album_multistatus() -> String {
	r#"<?xml version="1.0" encoding="utf-8"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/dav/Music/Album/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype><d:displayname>Album</d:displayname></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#
	. to_string()
}

#[test]
fn webdav_folder_defaults_name_sanitizes_and_persists() {
	let wav = wav_bytes(48_000, 480, 0.25);
	let server = start_webdav_server(wav);
	let temp = tempfile::tempdir().unwrap();
	let data_dir = temp.path().join("data");
	let cache_dir = temp.path().join("cache");
	let engine = TestEngine::start_at(data_dir.clone(), cache_dir.clone());

	engine.send(Command::SaveRemote {
		id: None,
		name: String::new(),
		url: server.base_url.clone(),
		folder: " /Music/ ".to_string(),
		username: "user".to_string(),
		password: "secret".to_string(),
	});
	let snapshot = engine.wait_for(
		"folder remote saved",
		|snapshot| snapshot.settings.remotes.len() == 1,
	);
	let remote = &snapshot.settings.remotes[0];
	assert_eq!(remote.name, "Music");
	assert_eq!(remote.folder, "Music");
	assert_eq!(remote.root_url().unwrap(), server.music_url);
	let settings_file = std::fs::read_to_string(engine.data_dir.join("settings.json")).unwrap();
	assert!(settings_file.contains("\"folder\": \"Music\""));
	assert!(settings_file.contains("\"url\": \"http://127.0.0.1"));

	engine.send(Command::SaveRemote {
		id: None,
		name: "Bad folder".to_string(),
		url: server.base_url.clone(),
		folder: "Music/../Other".to_string(),
		username: "user".to_string(),
		password: "secret".to_string(),
	});
	let snapshot = engine.wait_for("invalid folder rejected", |snapshot| {
		snapshot.notice.as_ref().is_some_and(
			|notice| notice.kind == NoticeKind::Error && notice.message.contains("cannot contain"),
		)
	});
	assert_eq!(snapshot.settings.remotes.len(), 1);
	assert_eq!(snapshot.settings.remotes[0].folder, "Music");
	engine.shutdown();
	std::thread::sleep(Duration::from_millis(60));

	let second = TestEngine::start_at(data_dir, cache_dir);
	let snapshot = second.wait_for(
		"folder remote reloaded",
		|snapshot| snapshot.settings.remotes.len() == 1,
	);
	assert_eq!(snapshot.settings.remotes[0].name, "Music");
	assert_eq!(snapshot.settings.remotes[0].folder, "Music");
	assert_eq!(snapshot.settings.remotes[0].root_url().unwrap(), server.music_url);
	second.shutdown();
}

#[test]
fn webdav_koofr_style_browse_stream_decode_cache_and_secret_storage() {
	let wav = wav_bytes(48_000, 4800, 0.25);
	let server = start_webdav_server(wav.clone());
	let temp = tempfile::tempdir().unwrap();
	let engine = TestEngine::start(&temp);

	// Saving stores the password only in the secret store, never in settings.json.
	engine.send(Command::SaveRemote {
		id: None,
		name: "Test Dav".to_string(),
		url: server.base_url.clone(),
		folder: " /Music/ ".to_string(),
		username: "user".to_string(),
		password: "secret".to_string(),
	});
	let snapshot = engine.wait_for("remote saved", |snapshot| snapshot.settings.remotes.len() == 1);
	let remote_id = snapshot.settings.remotes[0].id.clone();
	assert_eq!(snapshot.settings.remotes[0].name, "Test Dav");
	assert_eq!(snapshot.settings.remotes[0].url, server.base_url);
	assert_eq!(snapshot.settings.remotes[0].folder, "Music");
	assert_eq!(snapshot.settings.remotes[0].root_url().unwrap(), server.music_url);
	assert_eq!(
		engine.secrets.get(&remote_secret_key(&remote_id)).unwrap().as_deref(),
		Some("secret"),
	);
	let settings_file = std::fs::read_to_string(engine.data_dir.join("settings.json")).unwrap();
	assert!(!settings_file.contains("secret"), "passwords must not be written to settings.json");
	assert!(!format!("{snapshot:?}").contains("secret"), "passwords must not appear in snapshots");

	engine.send(Command::TestRemote {
		id: None,
		name: "Test Dav".to_string(),
		url: server.base_url.clone(),
		folder: "Music".to_string(),
		username: "user".to_string(),
		password: "secret".to_string(),
	});
	engine.wait_for("connection test ok", |snapshot| {
		snapshot.notice.as_ref().is_some_and(
			|notice| notice.kind == NoticeKind::Success && notice.message.contains("Connected to"),
		)
	});

	engine.send(Command::TestRemote {
		id: None,
		name: "Test Dav".to_string(),
		url: server.base_url.clone(),
		folder: "Music".to_string(),
		username: "user".to_string(),
		password: "wrong".to_string(),
	});
	engine.wait_for("connection test rejected", |snapshot| {
		snapshot.notice.as_ref().is_some_and(
			|notice| notice.kind == NoticeKind::Error && notice.message.contains("rejected"),
		)
	});

	engine.send(Command::TestRemote {
		id: None,
		name: "Test Dav".to_string(),
		url: server.base_url.clone(),
		folder: "No Such Folder".to_string(),
		username: "user".to_string(),
		password: "secret".to_string(),
	});
	engine.wait_for("missing folder rejected", |snapshot| {
		snapshot.notice.as_ref().is_some_and(
			|notice| notice.kind == NoticeKind::Error && notice.message.contains("not found"),
		)
	});

	// Browsing starts at the configured folder: the parent server listing is never exposed.
	engine.send(Command::OpenLocation(ExplorerLocation::WebDav {
		server_id: remote_id.clone(),
		url: server.music_url.clone(),
		crumbs: Vec::new(),
	}));
	let snapshot = engine.wait_for("webdav scoped root listing", |snapshot| {
		!snapshot.explorer.loading
		&& snapshot.explorer.error.is_none()
		&& snapshot.explorer.entries.len() == 1
	});
	assert_eq!(snapshot.explorer.title, "Test Dav");
	assert_eq!(snapshot.explorer.entries[0].name, "Track One.wav");
	assert_eq!(snapshot.explorer.breadcrumbs.len(), 1);
	assert_eq!(snapshot.explorer.breadcrumbs[0].name, "Test Dav");
	assert!(!snapshot.explorer.can_go_back);
	let root_crumb_url = snapshot.explorer.breadcrumbs[0].location.clone().unwrap();
	match &root_crumb_url {
		ExplorerLocation::WebDav { url, crumbs, .. } => {
			assert_eq!(url, &server.music_url);
			assert_eq!(crumbs.len(), 1);
			assert_eq!(crumbs[0].url, server.music_url);
		}
		other => panic!("expected webdav root crumb, got {other:?}"),
	}
	let track = snapshot.explorer.entries[0].track.clone().unwrap();
	assert_eq!(
		track.locator,
		TrackLocator::WebDav { server_id: remote_id.clone(), url: server.file_url.clone() },
	);

	// The remote track is streamed with credentials first, then downloaded into the disk cache.
	engine.send(Command::PlayNow { track: track.clone() });
	let snapshot = engine.wait_for(
		"remote playing",
		|snapshot| snapshot.playback.status == PlaybackStatus::Playing,
	);
	let current_id = snapshot.queue.current().unwrap().id;
	let plan = engine.audio.loads().into_iter().next().expect("expected the initial audio plan");
	match &plan.current.source {
		StreamSource::WebDav { url, username, password } => {
			assert_eq!(url, &server.file_url);
			assert_eq!(username, "user");
			assert_eq!(password, "secret");
		}
		other => panic!("expected streaming source, got {other:?}"),
	}
	let cached = engine.wait_for("remote cached", |snapshot| snapshot.cache.entries == 1);
	assert!(cached.cache.used_bytes >= wav.len() as u64);
	assert_eq!(cached.settings.loudness_normalization, true);
	engine.wait_until("cached remote track analyzed", || {
		engine.data_dir.join("loudness.json").is_file()
	});
	let cache_files: Vec<PathBuf> = (
		std::fs::read_dir(&engine.cache_dir)
		. unwrap()
		. flatten()
		. map(|entry| entry.path())
		. collect()
	);
	assert_eq!(cache_files.len(), 1);
	assert_eq!(std::fs::metadata(&cache_files[0]).unwrap().len(), wav.len() as u64);
	assert!(engine.audio.commands().iter().any(|command| matches!(
		command,
		AudioCommand::CacheReady { queue_id, path }
		if *queue_id == current_id && path == &cache_files[0]
	)));

	// Playing the same item again resolves to the cached local copy.
	let previous_session = plan.session;
	engine.send(Command::PlayQueueItem { queue_id: current_id });
	engine.wait_until(
		"cached replay plan",
		|| engine.audio.last_plan().session != previous_session,
	);
	let plan = engine.audio.last_plan();
	assert!(
		matches!(plan.current.source, StreamSource::Local { .. }),
		"expected cached source, got {:?}",
		plan.current.source,
	);

	// Range streaming decodes the WAV directly over HTTP.
	let input = MediaInput::Http {
		url: server.file_url.clone(),
		username: Some("user".to_string()),
		password: Some("secret".to_string()),
	};
	let mut decoder = TrackDecoder::open(&input, "Track One.wav", 0).expect("streaming decoder");
	assert_eq!(decoder.sample_rate(), 48_000);
	let mut chunk = Vec::new();
	let mut decoded_frames = 0_usize;
	let mut first_sample = None;
	while decoder.next_chunk(&mut chunk).unwrap() {
		if first_sample.is_none() && !chunk.is_empty() {
			first_sample = Some(chunk[0][0]);
		}
		decoded_frames += chunk.len();
	}
	assert_eq!(decoded_frames, 4800);
	assert!((first_sample.unwrap() - 0.25).abs() < 0.001);
	let bad_input = MediaInput::Http {
		url: server.file_url.clone(),
		username: Some("user".to_string()),
		password: Some("wrong".to_string()),
	};
	let error = (
		TrackDecoder::open(&bad_input, "Track One.wav", 0)
		. err()
		. expect("wrong password must fail")
	);
	assert!(error.contains("credentials"), "unexpected error: {error}");

	// Reopening the root breadcrumb keeps the same scoped root and never reveals the server parent.
	if let ExplorerLocation::WebDav { server_id, url, crumbs } = root_crumb_url {
		engine.send(Command::OpenLocation(ExplorerLocation::WebDav { server_id, url, crumbs }));
		let snapshot = engine.wait_for("scoped root reopened", |snapshot| {
			!snapshot.explorer.loading
			&& snapshot.explorer.error.is_none()
			&& snapshot.explorer.entries.len() == 1
		});
		assert_eq!(snapshot.explorer.title, "Test Dav");
		assert_eq!(snapshot.explorer.breadcrumbs.len(), 1);
		assert_eq!(snapshot.explorer.entries[0].name, "Track One.wav");
	} else {
		panic!("expected webdav breadcrumb location");
	}

	// A wrong stored password surfaces a useful listing error.
	engine.secrets.set(&remote_secret_key(&remote_id), "wrong").unwrap();
	engine.send(Command::RemoveRemote { id: remote_id.clone() });
	engine.wait_for("remote removed", |snapshot| snapshot.settings.remotes.is_empty());
	assert!(engine.secrets.get(&remote_secret_key(&remote_id)).unwrap().is_none());
	engine.send(Command::SaveRemote {
		id: None,
		name: "Bad Auth".to_string(),
		url: server.base_url.clone(),
		folder: "Music".to_string(),
		username: "user".to_string(),
		password: "wrong".to_string(),
	});
	let snapshot = engine.wait_for(
		"bad remote saved",
		|snapshot| snapshot.settings.remotes.len() == 1,
	);
	let bad_id = snapshot.settings.remotes[0].id.clone();
	engine.send(Command::OpenLocation(ExplorerLocation::WebDav {
		server_id: bad_id,
		url: server.music_url.clone(),
		crumbs: Vec::new(),
	}));
	let snapshot = engine.wait_for("webdav auth error", |snapshot| {
		!snapshot.explorer.loading && snapshot.explorer.error.is_some()
	});
	assert!(snapshot.explorer.error.as_ref().unwrap().contains("rejected"));
}

#[test]
fn webdav_password_retries_after_transient_secret_store_failure() {
	let wav = wav_bytes(48_000, 480, 0.25);
	let server = start_webdav_server(wav);
	let temp = tempfile::tempdir().unwrap();
	let first = TestEngine::start(&temp);
	let data_dir = first.data_dir.clone();
	let cache_dir = first.cache_dir.clone();
	first.send(Command::SaveRemote {
		id: None,
		name: "Fallen".to_string(),
		url: server.base_url.clone(),
		folder: "Music".to_string(),
		username: "user".to_string(),
		password: "secret".to_string(),
	});
	let snapshot = first.wait_for("remote saved", |snapshot| snapshot.settings.remotes.len() == 1);
	let remote_id = snapshot.settings.remotes[0].id.clone();
	let key = remote_secret_key(&remote_id);
	let stored = first.secrets.get(&key).unwrap().unwrap();
	first.shutdown();
	std::thread::sleep(Duration::from_millis(60));

	let flaky = Arc::new(FlakySecretStore::new(
		MemorySecretStore::with_entry(&key, &stored),
		3,
	));
	let engine = (
		TestEngine::start_with_secrets_at(data_dir, cache_dir, flaky.clone())
	);
	// First retry (the first browse command) still fails after the startup attempt.
	engine.send(Command::OpenLocation(ExplorerLocation::WebDav {
		server_id: remote_id.clone(),
		url: server.music_url.clone(),
		crumbs: Vec::new(),
	}));
	let snapshot = engine.wait_for("credential error reported", |snapshot| {
		!snapshot.explorer.loading && snapshot.explorer.error.is_some()
	});
	let error = snapshot.explorer.error.clone().unwrap();
	assert!(error.contains("Could not read the stored password"), "{error}");
	assert!(!error.contains("401"), "must not fall back to an empty password: {error}");

	// The next attempt reloads the password without restarting the app.
	engine.send(Command::OpenLocation(ExplorerLocation::WebDav {
		server_id: remote_id.clone(),
		url: server.music_url.clone(),
		crumbs: Vec::new(),
	}));
	let snapshot = engine.wait_for("webdav listing after credential retry", |snapshot| {
		!snapshot.explorer.loading
		&& snapshot.explorer.error.is_none()
		&& snapshot.explorer.entries.len() == 1
	});
	assert_eq!(snapshot.explorer.title, "Fallen");
	assert_eq!(snapshot.explorer.entries[0].name, "Track One.wav");
	assert_eq!(flaky.gets(), 4);
	engine.shutdown();
}

#[test]
fn webdav_queue_prefetch_caches_lookahead_and_updates_plan() {
	let wav = wav_bytes(48_000, 480, 0.25);
	let server = start_webdav_server(wav);
	let temp = tempfile::tempdir().unwrap();
	let engine = TestEngine::start(&temp);
	engine.send(Command::SaveRemote {
		id: None,
		name: "Prefetch".to_string(),
		url: server.base_url.clone(),
		folder: "Music".to_string(),
		username: "user".to_string(),
		password: "secret".to_string(),
	});
	let snapshot = engine.wait_for("prefetch remote saved", |snapshot| {
		snapshot.settings.remotes.len() == 1
	});
	let remote_id = snapshot.settings.remotes[0].id.clone();
	for index in 0..5 {
		engine.send(Command::AddToQueue {
			track: Track::webdav(
				&remote_id,
				&format!("{}Track%20{index}.wav", server.music_url),
				&format!("Track {index}.wav"),
			),
		});
	}
	let snapshot = engine.wait_for("lookahead cached while stopped", |snapshot| {
		snapshot.queue.items.len() == 5
		&& snapshot.cache.entries == 4
		&& snapshot.playback.status == PlaybackStatus::Stopped
	});
	assert_eq!(snapshot.cache.entries, 4);

	engine.send(Command::PlayPause);
	engine.wait_for("prefetched playback starts", |snapshot| {
		snapshot.playback.status == PlaybackStatus::Playing
	});
	let plan = engine.audio.last_plan();
	assert!(matches!(plan.current.source, StreamSource::Local { .. }));
	assert_eq!(plan.upcoming.len(), 4);
	assert!(
		plan.upcoming[..3]
		. iter()
		. all(|item| matches!(item.source, StreamSource::Local { .. }))
	);
	assert!(matches!(plan.upcoming[3].source, StreamSource::WebDav { .. }));

	engine.send(Command::Next);
	engine.wait_for("next track selected", |snapshot| {
		snapshot.queue.current_index == Some(1)
	});
	engine.wait_until("sliding window caches and updates plan", || {
		engine.handle.latest().cache.entries == 5
		&& (
			engine
			. audio
			. last_plan()
			. upcoming
			. last()
			. is_some_and(|item| matches!(item.source, StreamSource::Local { .. }))
		)
	});
}

#[test]
fn webdav_streaming_decodes_trimmed_compressed_tracks() {
	let cases: [(&str, &[u8]); 2] = [
		("Track One.mp3", include_bytes!("../tests/fixtures/gapless_a.mp3")),
		("Track One.ogg", include_bytes!("../tests/fixtures/gapless_a.ogg")),
	];
	for (name, bytes) in cases {
		let server = start_webdav_server(bytes.to_vec());
		let input = MediaInput::Http {
			url: server.file_url.clone(),
			username: Some("user".to_string()),
			password: Some("secret".to_string()),
		};
		let mut decoder = TrackDecoder::open(&input, name, 0).unwrap();
		assert_eq!(decoder.sample_rate(), 44_100);
		let mut chunk = Vec::new();
		let mut total = 0_usize;
		while decoder.next_chunk(&mut chunk).unwrap() {
			total += chunk.len();
		}
		assert_eq!(total, 11_025, "{name} over HTTP should drop encoder delay and padding");
	}
}

#[test]
fn webdav_streaming_switches_to_cached_file_without_glitch() {
	let bytes = include_bytes!("../tests/fixtures/large_gapless.mp3");
	let server = start_webdav_server(bytes.to_vec());
	let input = MediaInput::Http {
		url: server.file_url.clone(),
		username: Some("user".to_string()),
		password: Some("secret".to_string()),
	};
	let streaming = TrackDecoder::open(&input, "Track One.mp3", 0).unwrap();
	let directory = tempfile::tempdir().unwrap();
	let short = directory.path().join("short.mp3");
	std::fs::write(&short, &bytes[..bytes.len() - 1]).unwrap();
	assert!(streaming.switch_to_file(&short).is_err());

	let cached = directory.path().join("cached.mp3");
	std::fs::write(&cached, bytes).unwrap();
	let mut local = (
		TrackDecoder::open(
			&MediaInput::File { path: cached.clone() },
			"cached.mp3",
			0,
		)
		. unwrap()
	);
	let mut expected = Vec::new();
	let mut chunk = Vec::new();
	while local.next_chunk(&mut chunk).unwrap() {
		expected.extend(chunk.iter().copied());
	}

	for switch_after in [0_usize, 2] {
		let mut streaming = TrackDecoder::open(&input, "Track One.mp3", 0).unwrap();
		let mut actual = Vec::new();
		let mut chunks = 0_usize;
		loop {
			if chunks == switch_after {
				streaming.switch_to_file(&cached).unwrap();
			}
			if !streaming.next_chunk(&mut chunk).unwrap() {
				break;
			}
			actual.extend(chunk.iter().copied());
			chunks += 1;
		}
		assert_eq!(actual.len(), expected.len());
		assert_eq!(actual, expected);
	}
}

#[tokio::test]
async fn cache_download_skips_when_budget_is_too_small() {
	let wav = wav_bytes(48_000, 480, 0.25);
	let wav_len = wav.len() as u64;
	let server = start_webdav_server(wav);
	let remote = RemoteConfig {
		id: "test".to_string(),
		name: "Test".to_string(),
		url: server.base_url.clone(),
		folder: "Music".to_string(),
		username: "user".to_string(),
	};
	let track = Track::webdav("test", &server.file_url, "Track One.wav");
	let temp = tempfile::tempdir().unwrap();
	let destination = temp.path().join("cached.wav");

	let skipped = (
		download_to_cache(
			&remote,
			"secret",
			&track,
			&destination,
			Some(wav_len - 1),
			None,
		)
		. await
		. unwrap()
	);
	assert_eq!(skipped, CacheDownloadOutcome::Skipped);
	assert!(!destination.exists());
	assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0);

	let cached = (
		download_to_cache(
			&remote,
			"secret",
			&track,
			&destination,
			Some(wav_len),
			None,
		)
		. await
		. unwrap()
	);
	assert_eq!(cached, CacheDownloadOutcome::Cached);
	assert_eq!(std::fs::metadata(&destination).unwrap().len(), wav_len);

	let cancelled_destination = temp.path().join("cancelled.wav");
	let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
	cancel_tx.send(()).unwrap();
	let cancelled = (
		download_to_cache(
			&remote,
			"secret",
			&track,
			&cancelled_destination,
			None,
			Some(cancel_rx),
		)
		. await
		. unwrap()
	);
	assert_eq!(cancelled, CacheDownloadOutcome::Cancelled);
	assert!(!cancelled_destination.exists());
	let partials = (
		std::fs::read_dir(temp.path())
		. unwrap()
		. filter_map(|entry| entry.ok())
		. filter(|entry| entry.file_name().to_string_lossy().contains(".part"))
		. count()
	);
	assert_eq!(partials, 0);
}

#[test]
fn cache_prune_keeps_protected_files_and_evicts_unprotected_ones() {
	let temp = tempfile::tempdir().unwrap();
	let manager = CacheManager::new(temp.path().to_path_buf(), 1);
	let protected = temp.path().join("protected.wav");
	let older = temp.path().join("older.wav");
	let newer = temp.path().join("newer.wav");
	std::fs::write(&protected, vec![0_u8; 600 * 1024]).unwrap();
	std::fs::write(&older, vec![0_u8; 500 * 1024]).unwrap();
	std::fs::write(&newer, vec![0_u8; 500 * 1024]).unwrap();
	let now = SystemTime::now();
	for (path, age) in [(&protected, 30), (&older, 20), (&newer, 10)] {
		let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
		let _ = file.set_modified(now - Duration::from_secs(age));
	}
	let keep: HashSet<PathBuf> = [protected.clone()].into_iter().collect();
	manager.prune(&keep).unwrap();
	assert!(protected.exists());
	assert!(!older.exists());
	assert!(!newer.exists());
}

#[test]
fn portable_paths_use_executable_data_folder() {
	let temp = tempfile::tempdir().unwrap();
	let exe_dir = temp.path().join("app");
	std::fs::create_dir_all(&exe_dir).unwrap();
	std::fs::write(exe_dir.join("portable.txt"), "").unwrap();
	let (data_dir, cache_dir) = resolve_native_paths(
		Some(&exe_dir),
		None,
		None,
		Some(temp.path().join("platform-data")),
		Some(temp.path().join("platform-cache")),
	);
	assert_eq!(data_dir, exe_dir.join("data"));
	assert_eq!(cache_dir, exe_dir.join("data").join("cache"));
}

#[test]
fn appimage_portable_marker_is_resolved_beside_the_outer_file() {
	let temp = tempfile::tempdir().unwrap();
	let app_dir = temp.path().join("downloads");
	let mount_dir = temp.path().join("mount").join("usr").join("bin");
	std::fs::create_dir_all(&app_dir).unwrap();
	std::fs::create_dir_all(&mount_dir).unwrap();
	std::fs::write(app_dir.join("portable.txt"), "").unwrap();
	let appimage = app_dir.join("Legato.AppImage");

	let base = portable_base_dir(Some(&mount_dir), Some(&appimage));
	assert_eq!(base.as_deref(), Some(app_dir.as_path()));
	let (data_dir, cache_dir) = resolve_native_paths(
		base.as_deref(),
		None,
		None,
		Some(temp.path().join("platform-data")),
		Some(temp.path().join("platform-cache")),
	);
	assert_eq!(data_dir, app_dir.join("data"));
	assert_eq!(cache_dir, app_dir.join("data").join("cache"));
}

#[test]
fn non_absolute_appimage_paths_do_not_change_portable_resolution() {
	let temp = tempfile::tempdir().unwrap();
	let exe_dir = temp.path().join("app");
	std::fs::create_dir_all(&exe_dir).unwrap();
	let relative = portable_base_dir(Some(&exe_dir), Some(std::path::Path::new("Legato.AppImage")));
	assert_eq!(relative.as_deref(), Some(exe_dir.as_path()));
}

#[test]
fn platform_paths_are_used_without_portable_marker() {
	let temp = tempfile::tempdir().unwrap();
	let exe_dir = temp.path().join("app");
	std::fs::create_dir_all(&exe_dir).unwrap();
	let platform_data = temp.path().join("platform-data");
	let platform_cache = temp.path().join("platform-cache");
	let (data_dir, cache_dir) = resolve_native_paths(
		Some(&exe_dir),
		None,
		None,
		Some(platform_data.clone()),
		Some(platform_cache.clone()),
	);
	assert_eq!(data_dir, platform_data.join("Legato"));
	assert_eq!(cache_dir, platform_cache.join("Legato").join("cache"));
}

#[test]
fn portable_marker_must_be_a_file() {
	let temp = tempfile::tempdir().unwrap();
	let exe_dir = temp.path().join("app");
	std::fs::create_dir_all(exe_dir.join("portable.txt")).unwrap();
	let platform_data = temp.path().join("platform-data");
	let platform_cache = temp.path().join("platform-cache");
	let (data_dir, cache_dir) = resolve_native_paths(
		Some(&exe_dir),
		None,
		None,
		Some(platform_data.clone()),
		Some(platform_cache.clone()),
	);
	assert_eq!(data_dir, platform_data.join("Legato"));
	assert_eq!(cache_dir, platform_cache.join("Legato").join("cache"));
}

#[test]
fn native_path_overrides_take_precedence() {
	let temp = tempfile::tempdir().unwrap();
	let exe_dir = temp.path().join("app");
	std::fs::create_dir_all(&exe_dir).unwrap();
	std::fs::write(exe_dir.join("portable.txt"), "").unwrap();
	let platform_data = temp.path().join("platform-data");
	let platform_cache = temp.path().join("platform-cache");
	let data_override = temp.path().join("override-data");
	let cache_override = temp.path().join("override-cache");

	let (data_dir, cache_dir) = resolve_native_paths(
		Some(&exe_dir),
		Some(data_override.clone()),
		Some(cache_override.clone()),
		Some(platform_data.clone()),
		Some(platform_cache.clone()),
	);
	assert_eq!(data_dir, data_override);
	assert_eq!(cache_dir, cache_override);

	let fallback_cache = data_override.join("cache");
	let (data_dir, cache_dir) = resolve_native_paths(
		Some(&exe_dir),
		Some(data_override.clone()),
		None,
		Some(platform_data.clone()),
		Some(platform_cache.clone()),
	);
	assert_eq!(data_dir, data_override);
	assert_eq!(cache_dir, fallback_cache);

	let (data_dir, cache_dir) = resolve_native_paths(
		Some(&exe_dir),
		None,
		Some(cache_override.clone()),
		Some(platform_data),
		Some(platform_cache),
	);
	assert_eq!(data_dir, exe_dir.join("data"));
	assert_eq!(cache_dir, cache_override);
}

#[test]
fn local_tracks_are_normalized_when_queued_and_settings_persist() {
	let temp = tempfile::tempdir().unwrap();
	let music = temp.path().join("music");
	let path = music.join("quiet.wav");
	write_tone_wav(&path, 48_000, 1.0, 0.1);
	let track = Track::local(&path);
	let engine = TestEngine::start(&temp);
	assert!(engine.handle.latest().settings.loudness_normalization);
	engine.send(Command::AddToQueue { track });
	let snapshot = engine.wait_for("track queued", |snapshot| snapshot.queue.items.len() == 1);
	let current_id = snapshot.queue.current().unwrap().id;
	engine.wait_until("local track analyzed", || {
		engine.data_dir.join("loudness.json").is_file()
	});
	engine.send(Command::PlayPause);
	engine.wait_for("playing", |snapshot| snapshot.playback.status == PlaybackStatus::Playing);
	let analysis_plan = engine.audio.last_plan();
	assert!(
		analysis_plan.current.gain > 1.5 && analysis_plan.current.gain < 2.5,
		"gain was {}",
		analysis_plan.current.gain,
	);
	engine.send(Command::SetLoudnessNormalization { enabled: false });
	engine.wait_for(
		"normalization disabled",
		|snapshot| !snapshot.settings.loudness_normalization,
	);
	let loads_before = engine.audio.loads().len();
	engine.send(Command::PlayQueueItem { queue_id: current_id });
	engine.wait_until("unnormalized plan", || engine.audio.loads().len() > loads_before);
	assert_eq!(engine.audio.last_plan().current.gain, 1.0);
	let data_dir = engine.data_dir.clone();
	let cache_dir = engine.cache_dir.clone();
	engine.shutdown();
	std::thread::sleep(Duration::from_millis(80));

	let restored = TestEngine::start_at(data_dir, cache_dir);
	let snapshot = restored.wait_for("settings restored", |snapshot| {
		!snapshot.settings.loudness_normalization
	});
	assert_eq!(snapshot.queue.items.len(), 1);
	restored.shutdown();
}

#[test]
fn late_local_analysis_applies_gain_and_compensates_volume() {
	let temp = tempfile::tempdir().unwrap();
	let path = temp.path().join("late.wav");
	write_tone_wav(&path, 48_000, 1.0, 0.1);
	let track = Track::local(&path);
	let engine = TestEngine::start(&temp);
	engine.send(Command::PlayNow { track });
	let snapshot = engine.wait_for("playing", |snapshot| {
		snapshot.playback.status == PlaybackStatus::Playing
	});
	let current_id = snapshot.queue.current().unwrap().id;
	let first_plan = engine.audio.loads().into_iter().next().expect("initial plan");
	assert_eq!(first_plan.current.gain, 1.0);
	let session = first_plan.session;
	engine.inject(AudioSignal::TrackStarted {
		session,
		queue_id: current_id,
		start_frame: 0,
		start_ms: 0,
		duration_ms: Some(1000),
		gain: 1.0,
	});
	engine.wait_until("late gain command", || {
		engine.audio.applied_gain(current_id).is_some_and(|gain| gain > 1.5)
	});
	let gain = engine.audio.applied_gain(current_id).unwrap();
	let compensated = 0.8 / gain;
	engine.inject(AudioSignal::TrackGainApplied {
		session,
		volume: compensated,
	});
	let snapshot = engine.wait_for("volume compensated", |snapshot| {
		(snapshot.playback.volume - compensated).abs() < 0.001
	});
	assert_eq!(snapshot.playback.status, PlaybackStatus::Playing);
	engine.shutdown();
}
