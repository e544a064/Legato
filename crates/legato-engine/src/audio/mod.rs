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
	Saf {
		uri: String,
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
	pub gain: f32,
}

impl PlanItem {
	pub fn same_track(&self, other: &PlanItem) -> bool {
		(self.queue_id == other.queue_id)
		&& (self.track.id == other.track.id)
	}
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct GainEvent {
	pub frame: u64,
	pub gain: f32,
	/// When non-zero, interpolate from the previous gain to `gain` in dB over
	/// this many output frames instead of stepping immediately.
	pub ramp_frames: u64,
}

pub(crate) const NO_GAIN_OVERRIDE_FRAME: u64 = u64::MAX;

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
	ApplyTrackGain {
		queue_id: u64,
		gain: f32,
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
		gain: f32,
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
	TrackGainApplied {
		session: u64,
		volume: f32,
	},
}

pub(crate) type AudioSignalSink = Arc<dyn Fn(AudioSignal) + Send + Sync>;

pub(crate) trait AudioBackend: Send + Sync {
	fn set_paused(&self, paused: bool);
	fn set_muted(&self, muted: bool);
	fn set_volume(&self, volume: f32);
	fn send(&self, command: AudioCommand);
	fn played_frames(&self) -> u64;
	fn sample_rate(&self) -> u32;
	fn shutdown(&self) {}
}

pub(crate) struct SharedControl {
	paused: AtomicBool,
	muted: AtomicBool,
	volume_bits: AtomicU32,
	played_frames: AtomicU64,
	flush_generation: AtomicU64,
	flush_acknowledged: AtomicU64,
	sample_rate: AtomicU32,
	override_generation: AtomicU64,
	override_from: AtomicU64,
	override_until: AtomicU64,
	override_gain_bits: AtomicU32,
	override_ratio_bits: AtomicU32,
	override_applied_generation: AtomicU64,
	output_underrun_frames: AtomicU64,
	output_callback_count: AtomicU64,
	output_min_callback_frames: AtomicU64,
	output_max_callback_frames: AtomicU64,
	output_max_callback_gap_us: AtomicU64,
	output_long_gaps: AtomicU64,
	output_long_gap_max_us: AtomicU64,
	output_primed: AtomicBool,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct OutputCallbackStats {
	pub callbacks: u64,
	pub min_frames: u64,
	pub max_frames: u64,
	pub max_gap_us: u64,
}

impl SharedControl {
	pub fn new() -> Self {
		Self {
			paused: AtomicBool::new(false),
			muted: AtomicBool::new(false),
			volume_bits: AtomicU32::new(0.8_f32.to_bits()),
			played_frames: AtomicU64::new(0),
			flush_generation: AtomicU64::new(0),
			flush_acknowledged: AtomicU64::new(0),
			sample_rate: AtomicU32::new(48_000),
			override_generation: AtomicU64::new(0),
			override_from: AtomicU64::new(NO_GAIN_OVERRIDE_FRAME),
			override_until: AtomicU64::new(0),
			override_gain_bits: AtomicU32::new(1.0_f32.to_bits()),
			override_ratio_bits: AtomicU32::new(1.0_f32.to_bits()),
			override_applied_generation: AtomicU64::new(0),
			output_underrun_frames: AtomicU64::new(0),
			output_callback_count: AtomicU64::new(0),
			output_min_callback_frames: AtomicU64::new(u64::MAX),
			output_max_callback_frames: AtomicU64::new(0),
			output_max_callback_gap_us: AtomicU64::new(0),
			output_long_gaps: AtomicU64::new(0),
			output_long_gap_max_us: AtomicU64::new(0),
			output_primed: AtomicBool::new(false),
		}
	}

	pub fn set_paused(&self, paused: bool) {
		self.paused.store(paused, Ordering::Release);
	}

	pub fn paused(&self) -> bool {
		self.paused.load(Ordering::Acquire)
	}

	pub fn set_muted(&self, muted: bool) {
		self.muted.store(muted, Ordering::Release);
	}

	pub fn muted(&self) -> bool {
		self.muted.load(Ordering::Acquire)
	}

	pub fn set_volume(&self, volume: f32) {
		let clamped = volume.clamp(0.0, 1.0);
		self.volume_bits.store(clamped.to_bits(), Ordering::Release);
	}

	pub fn volume(&self) -> f32 {
		f32::from_bits(self.volume_bits.load(Ordering::Acquire))
	}

	pub fn compensate_volume(&self, ratio: f32) -> f32 {
		loop {
			let current_bits = self.volume_bits.load(Ordering::Acquire);
			let current = f32::from_bits(current_bits);
			let next = (current * ratio).clamp(0.0, 1.0);
			let result = (
				self
				. volume_bits
				. compare_exchange_weak(
					current_bits,
					next.to_bits(),
					Ordering::AcqRel,
					Ordering::Acquire,
				)
			);
			if result.is_ok() {
				return next;
			}
		}
	}

	pub fn schedule_gain_override(
		&self,
		from: u64,
		until: u64,
		gain: f32,
		volume_ratio: f32,
	) -> u64 {
		self.override_from.store(from, Ordering::Release);
		self.override_until.store(until, Ordering::Release);
		self.override_gain_bits.store(gain.to_bits(), Ordering::Release);
		self
		. override_ratio_bits
		. store(volume_ratio.to_bits(), Ordering::Release);
		self.override_generation.fetch_add(1, Ordering::AcqRel) + 1
	}

	pub fn set_gain_override_until(&self, until: u64) {
		self.override_until.store(until, Ordering::Release);
	}

	pub fn cancel_gain_override(&self) {
		self.override_from.store(NO_GAIN_OVERRIDE_FRAME, Ordering::Release);
		self.override_until.store(0, Ordering::Release);
		self.override_generation.fetch_add(1, Ordering::AcqRel);
	}

	pub fn gain_override_generation(&self) -> u64 {
		self.override_generation.load(Ordering::Acquire)
	}

	pub fn gain_override_from(&self) -> u64 {
		self.override_from.load(Ordering::Acquire)
	}

	pub fn gain_override_until(&self) -> u64 {
		self.override_until.load(Ordering::Acquire)
	}

	pub fn gain_override_gain(&self) -> f32 {
		f32::from_bits(self.override_gain_bits.load(Ordering::Acquire))
	}

	pub fn gain_override_ratio(&self) -> f32 {
		f32::from_bits(self.override_ratio_bits.load(Ordering::Acquire))
	}

	pub fn mark_gain_override_applied(&self, generation: u64) {
		self
		. override_applied_generation
		. store(generation, Ordering::Release);
	}

	pub fn gain_override_applied_generation(&self) -> u64 {
		self.override_applied_generation.load(Ordering::Acquire)
	}

	pub fn played_frames(&self) -> u64 {
		self.played_frames.load(Ordering::Acquire)
	}

	pub fn sample_rate(&self) -> u32 {
		self.sample_rate.load(Ordering::Acquire)
	}

	pub fn record_output_underrun(&self, frames: u64) {
		self.output_underrun_frames.fetch_add(frames, Ordering::Relaxed);
	}

	pub fn take_output_underrun_frames(&self) -> u64 {
		self.output_underrun_frames.swap(0, Ordering::Relaxed)
	}

	pub fn record_output_callback(&self, frames: u64, gap_us: u64, long_gap: bool) {
		self.output_callback_count.fetch_add(1, Ordering::Relaxed);
		self
		. output_min_callback_frames
		. fetch_min(frames, Ordering::Relaxed);
		self
		. output_max_callback_frames
		. fetch_max(frames, Ordering::Relaxed);
		self
		. output_max_callback_gap_us
		. fetch_max(gap_us, Ordering::Relaxed);
		if long_gap {
			self.output_long_gaps.fetch_add(1, Ordering::Relaxed);
			self
			. output_long_gap_max_us
			. fetch_max(gap_us, Ordering::Relaxed);
		}
	}

	pub fn take_output_callback_stats(&self) -> OutputCallbackStats {
		OutputCallbackStats {
			callbacks: self.output_callback_count.swap(0, Ordering::Relaxed),
			min_frames: self.output_min_callback_frames.swap(u64::MAX, Ordering::Relaxed),
			max_frames: self.output_max_callback_frames.swap(0, Ordering::Relaxed),
			max_gap_us: self.output_max_callback_gap_us.swap(0, Ordering::Relaxed),
		}
	}

	pub fn take_output_long_gaps(&self) -> (u64, u64) {
		let count = self.output_long_gaps.swap(0, Ordering::Relaxed);
		let max_gap_us = self.output_long_gap_max_us.swap(0, Ordering::Relaxed);
		(count, max_gap_us)
	}

	pub fn set_output_primed(&self, primed: bool) {
		self.output_primed.store(primed, Ordering::Release);
	}

	pub fn output_primed(&self) -> bool {
		self.output_primed.load(Ordering::Acquire)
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

	fn set_muted(&self, muted: bool) {
		self.shared.set_muted(muted);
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
