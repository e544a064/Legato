pub(crate) mod decoder;
mod http_source;
mod resampler;
mod thread;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use crate::model::Track;

pub(crate) use thread::spawn_audio_thread;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum StreamSource {
	Local {
		path: PathBuf,
	},
	WebDav {
		url: String,
		username: String,
		password: String,
	},
}

#[derive(Clone, Debug)]
pub(crate) struct PlanItem {
	pub queue_id: u64,
	pub track: Track,
	pub source: StreamSource,
	pub duration_ms: Option<u64>,
}

impl PlanItem {
	pub fn same_track(&self, other: &PlanItem) -> bool {
		(self.queue_id == other.queue_id)
		&& (self.track.id == other.track.id)
	}
}

/// A complete playback plan. A new session restarts playback at `start_ms`;
/// the same session only updates what comes after the current track.
#[derive(Clone, Debug)]
pub(crate) struct AudioPlan {
	pub session: u64,
	pub current: PlanItem,
	pub upcoming: Vec<PlanItem>,
	pub cycle: bool,
	pub start_ms: u64,
}

#[derive(Clone, Debug)]
pub(crate) enum AudioCommand {
	Load(AudioPlan),
	CacheReady {
		queue_id: u64,
		path: PathBuf,
	},
	SetDevice(Option<String>),
	Stop,
	Shutdown,
}

#[derive(Clone, Debug)]
pub(crate) enum AudioSignal {
	Ready {
		active_device: Option<String>,
		devices: Vec<String>,
		error: Option<String>,
	},
	DeviceChanged {
		active_device: Option<String>,
		devices: Vec<String>,
		error: Option<String>,
	},
	TrackStarted {
		session: u64,
		queue_id: u64,
		start_frame: u64,
		start_ms: u64,
		duration_ms: Option<u64>,
	},
	Ended {
		session: u64,
	},
	TrackError {
		session: u64,
		queue_id: u64,
		message: String,
		active: bool,
	},
}

pub(crate) type AudioSignalSink = Arc<dyn Fn(AudioSignal) + Send + Sync>;

pub(crate) trait AudioBackend: Send + Sync {
	fn set_paused(&self, paused: bool);
	fn set_volume(&self, volume: f32);
	fn send(&self, command: AudioCommand);
	fn played_frames(&self) -> u64;
	fn sample_rate(&self) -> u32;
	fn shutdown(&self) {}
}

pub(crate) struct SharedControl {
	paused: AtomicBool,
	volume_bits: AtomicU32,
	played_frames: AtomicU64,
	flush_generation: AtomicU64,
	flush_acknowledged: AtomicU64,
	sample_rate: AtomicU32,
}

impl SharedControl {
	pub fn new() -> Self {
		Self {
			paused: AtomicBool::new(false),
			volume_bits: AtomicU32::new(0.8_f32.to_bits()),
			played_frames: AtomicU64::new(0),
			flush_generation: AtomicU64::new(0),
			flush_acknowledged: AtomicU64::new(0),
			sample_rate: AtomicU32::new(48_000),
		}
	}

	pub fn set_paused(&self, paused: bool) {
		self.paused.store(paused, Ordering::Release);
	}

	pub fn paused(&self) -> bool {
		self.paused.load(Ordering::Acquire)
	}

	pub fn set_volume(&self, volume: f32) {
		let clamped = volume.clamp(0.0, 1.0);
		self.volume_bits.store(clamped.to_bits(), Ordering::Release);
	}

	pub fn volume(&self) -> f32 {
		f32::from_bits(self.volume_bits.load(Ordering::Acquire))
	}

	pub fn played_frames(&self) -> u64 {
		self.played_frames.load(Ordering::Acquire)
	}

	pub fn sample_rate(&self) -> u32 {
		self.sample_rate.load(Ordering::Acquire)
	}
}

pub(crate) struct AudioHandle {
	commands: std::sync::mpsc::Sender<AudioCommand>,
	shared: Arc<SharedControl>,
}

impl AudioHandle {
	pub fn shutdown(&self) {
		let _ = self.commands.send(AudioCommand::Shutdown);
	}
}

impl AudioBackend for AudioHandle {
	fn set_paused(&self, paused: bool) {
		self.shared.set_paused(paused);
	}

	fn set_volume(&self, volume: f32) {
		self.shared.set_volume(volume);
	}

	fn send(&self, command: AudioCommand) {
		let _ = self.commands.send(command);
	}

	fn played_frames(&self) -> u64 {
		self.shared.played_frames()
	}

	fn sample_rate(&self) -> u32 {
		self.shared.sample_rate()
	}

	fn shutdown(&self) {
		self.shutdown();
	}
}
