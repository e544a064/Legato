use std::collections::VecDeque;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
	BufferSize,
	Device,
	FromSample,
	SampleFormat,
	SizedSample,
	Stream,
	StreamConfig,
	SupportedStreamConfig,
};
use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};

use crate::documents::DocumentProvider;

use super::decoder::{MediaInput, TrackDecoder};
use super::resampler::CubicResampler;
use super::{
	AudioCommand,
	AudioHandle,
	AudioPlan,
	AudioSignal,
	AudioSignalSink,
	GainEvent,
	NO_GAIN_OVERRIDE_FRAME,
	PlanItem,
	SharedControl,
	StreamSource,
};

const DECODE_TARGET_FRAMES: usize = 4096;
const SERVICE_INTERVAL: Duration = Duration::from_millis(4);
const FLUSH_TIMEOUT: Duration = Duration::from_millis(500);
const BOUNDARY_SILENCE_THRESHOLD: f32 = 1.0e-3;
const BOUNDARY_SILENCE_MIN_MS: u32 = 2;
const BOUNDARY_SILENCE_MAX_HOLD_MS: u32 = 10_000;
const WINDOWS_OUTPUT_BUFFER_MS: u32 = 60;
const GAIN_TRANSITION_MS: u32 = 2_000;
const GAIN_BRIDGE_MIN_DIFF: f32 = 1.0e-4;
const OUTPUT_LONG_GAP_US: u64 = 25_000;
const OUTPUT_STATS_INTERVAL: Duration = Duration::from_secs(2);

struct AudioDiag {
	file: File,
	started: Instant,
}

impl AudioDiag {
	fn open(path: &Path) -> Option<Self> {
		match File::create(path) {
			Ok(file) => Some(Self {
				file,
				started: Instant::now(),
			}),
			Err(error) => {
				log::warn!(
					"could not create audio diagnostics log {}: {error}",
					path.display(),
				);
				None
			}
		}
	}

	fn log(&mut self, line: impl AsRef<str>) {
		let elapsed = self.started.elapsed().as_secs_f32();
		let _ = writeln!(self.file, "[{elapsed:9.3}] {}", line.as_ref());
		let _ = self.file.flush();
	}
}

fn diag_log(diag: &mut Option<AudioDiag>, line: impl AsRef<str>) {
	if let Some(diag) = diag.as_mut() {
		diag.log(line);
	}
}

fn describe_source(source: &StreamSource) -> String {
	match source {
		StreamSource::Local { path } => format!("local:{}", path.display()),
		StreamSource::Saf { uri } => format!("saf:{uri}"),
		StreamSource::WebDav { url, .. } => format!("webdav:{url}"),
	}
}

fn describe_plan_item(item: &PlanItem) -> String {
	format!(
		"queue_id={} name={:?} source={} gain={:.4}",
		item.queue_id,
		item.track.name,
		describe_source(&item.source),
		item.gain,
	)
}

pub(crate) fn spawn_audio_thread(
	sink: AudioSignalSink,
	initial_device: Option<String>,
	documents: Arc<dyn DocumentProvider>,
	diagnostics_path: Option<PathBuf>,
) -> AudioHandle {
	let shared = Arc::new(SharedControl::new());
	let (command_tx, command_rx) = channel();
	let thread_shared = shared.clone();
	let spawn_result = (
		thread::Builder::new()
		. name("legato-audio".to_string())
		. spawn(move || {
			let runtime = AudioRuntime::new(sink, thread_shared, documents, diagnostics_path);
			runtime.run(command_rx, initial_device);
		})
	);
	if let Err(error) = spawn_result {
		log::error!("could not start the audio thread: {error}");
	}
	AudioHandle {
		commands: command_tx,
		shared,
	}
}

struct BoundaryFilter {
	enabled: bool,
	leading_done: bool,
	min_silence_frames: usize,
	max_hold_frames: usize,
	leading_hold: Vec<[f32; 2]>,
	trailing_hold: VecDeque<[f32; 2]>,
}

impl BoundaryFilter {
	fn new(sample_rate: u32, start_ms: u64, enabled: bool) -> Self {
		let rate = sample_rate.max(1);
		let min_silence_frames = (
			(rate as u64 * BOUNDARY_SILENCE_MIN_MS as u64 / 1000) as usize
		)
		. max(1);
		let max_hold_frames = (
			(rate as u64 * BOUNDARY_SILENCE_MAX_HOLD_MS as u64 / 1000) as usize
		)
		. max(min_silence_frames);
		Self {
			enabled,
			leading_done: start_ms > 0 || !enabled,
			min_silence_frames,
			max_hold_frames,
			leading_hold: Vec::new(),
			trailing_hold: VecDeque::new(),
		}
	}

	fn is_silent(frame: &[f32; 2]) -> bool {
		frame[0].abs() <= BOUNDARY_SILENCE_THRESHOLD
		&& frame[1].abs() <= BOUNDARY_SILENCE_THRESHOLD
	}

	fn process(&mut self, frames: &[[f32; 2]], out: &mut Vec<[f32; 2]>) {
		out.clear();
		if !self.enabled {
			out.extend_from_slice(frames);
			return;
		}
		for &frame in frames {
			if !self.leading_done {
				if Self::is_silent(&frame) {
					self.leading_hold.push(frame);
					if self.leading_hold.len() >= self.max_hold_frames {
						// Treat an unusually long intro quiet section as content.
						out.extend(self.leading_hold.drain(..));
						self.leading_done = true;
					}
				} else {
					if self.leading_hold.len() < self.min_silence_frames {
						out.extend(self.leading_hold.drain(..));
					} else {
						self.leading_hold.clear();
					}
					self.leading_done = true;
					out.push(frame);
				}
				continue;
			}
			if Self::is_silent(&frame) {
				self.trailing_hold.push_back(frame);
				if self.trailing_hold.len() > self.max_hold_frames {
					if let Some(released) = self.trailing_hold.pop_front() {
						out.push(released);
					}
				}
			} else {
				out.extend(self.trailing_hold.drain(..));
				out.push(frame);
			}
		}
	}

	fn finish(&mut self, out: &mut Vec<[f32; 2]>) {
		out.clear();
		if !self.enabled {
			return;
		}
		if !self.leading_done {
			// The whole track was quiet. Keep it only if it was shorter than
			// the minimum boundary-silence length.
			if self.leading_hold.len() < self.min_silence_frames {
				out.extend(self.leading_hold.drain(..));
			} else {
				self.leading_hold.clear();
			}
			self.leading_done = true;
			return;
		}
		if self.trailing_hold.len() < self.min_silence_frames {
			out.extend(self.trailing_hold.drain(..));
		} else {
			self.trailing_hold.clear();
		}
	}
}

struct TrackStream {
	decoder: TrackDecoder,
	resampler: Option<CubicResampler>,
	pending: VecDeque<[f32; 2]>,
	decoded: Vec<[f32; 2]>,
	filtered: Vec<[f32; 2]>,
	converted: Vec<[f32; 2]>,
	push_buffer: Vec<f32>,
	decoder_eof: bool,
	duration_ms: Option<u64>,
	boundary: BoundaryFilter,
}

impl TrackStream {
	fn open(
		item: &PlanItem,
		output_rate: u32,
		start_ms: u64,
		documents: &Arc<dyn DocumentProvider>,
	) -> Result<Self, String> {
		let input = match &item.source {
			StreamSource::Local { path } => MediaInput::File { path: path.clone() },
			StreamSource::Saf { uri } => MediaInput::Document {
				uri: uri.clone(),
				provider: documents.clone(),
			},
			StreamSource::WebDav { url, username, password } => MediaInput::Http {
				url: url.clone(),
				username: Some(username.clone()),
				password: Some(password.clone()),
			},
		};
		let decoder = TrackDecoder::open(&input, &item.track.name, start_ms)?;
		let resampler = (
			(decoder.sample_rate() != output_rate)
			. then(|| CubicResampler::new(decoder.sample_rate(), output_rate))
		);
		let duration_ms = decoder.duration_ms().or(item.duration_ms);
		let boundary = BoundaryFilter::new(decoder.sample_rate(), start_ms, true);
		Ok(Self {
			decoder,
			resampler,
			pending: VecDeque::new(),
			decoded: Vec::new(),
			filtered: Vec::new(),
			converted: Vec::new(),
			push_buffer: Vec::new(),
			decoder_eof: false,
			duration_ms,
			boundary,
		})
	}

	fn extend_filtered(&mut self) {
		if self.filtered.is_empty() {
			return;
		}
		if let Some(resampler) = self.resampler.as_mut() {
			self.converted.clear();
			resampler.push(&self.filtered, false, &mut self.converted);
			self.pending.extend(self.converted.iter().copied());
		} else {
			self.pending.extend(self.filtered.iter().copied());
		}
	}

	fn fill_pending(&mut self, target: usize) -> Result<(), String> {
		while self.pending.len() < target && !self.decoder_eof {
			let got_audio = self.decoder.next_chunk(&mut self.decoded)?;
			if !got_audio {
				self.decoder_eof = true;
				self.boundary.finish(&mut self.filtered);
				self.extend_filtered();
				if let Some(resampler) = self.resampler.as_mut() {
					self.converted.clear();
					resampler.push(&[], true, &mut self.converted);
					self.pending.extend(self.converted.iter().copied());
				}
				break;
			}
			self.boundary.process(&self.decoded, &mut self.filtered);
			self.extend_filtered();
		}
		Ok(())
	}

	fn push_pending(&mut self, producer: &mut HeapProd<f32>, max_frames: usize) -> usize {
		let frames = max_frames.min(self.pending.len());
		if frames == 0 {
			return 0;
		}
		self.push_buffer.clear();
		self.push_buffer.reserve(frames * 2);
		for _ in 0..frames {
			if let Some(frame) = self.pending.pop_front() {
				self.push_buffer.push(frame[0]);
				self.push_buffer.push(frame[1]);
			}
		}
		let samples_pushed = producer.push_slice(&self.push_buffer);
		samples_pushed / 2
	}

	fn is_finished(&self) -> bool {
		self.decoder_eof && self.pending.is_empty()
	}

	fn switch_to_file(&mut self, path: &Path) -> Result<(), String> {
		self.decoder.switch_to_file(path)
	}
}

struct StartMarker {
	start_frame: u64,
	queue_id: u64,
	start_ms: u64,
	duration_ms: Option<u64>,
	gain: f32,
}

struct ActiveTrack {
	plan: PlanItem,
	stream: TrackStream,
	instance: u64,
	start_frame: u64,
	pushed_done: bool,
	bridge_out: bool,
	end_frame: Option<u64>,
}

impl ActiveTrack {
	fn new(plan: PlanItem, stream: TrackStream, instance: u64, start_frame: u64) -> Self {
		Self {
			plan,
			stream,
			instance,
			start_frame,
			pushed_done: false,
			bridge_out: false,
			end_frame: None,
		}
	}
}

struct RingTrack {
	instance: u64,
	queue_id: u64,
	start_frame: u64,
	end_frame: Option<u64>,
	gain: f32,
}

struct PendingOverride {
	generation: u64,
}

#[derive(Clone, Copy, Debug)]
struct OverrideRange {
	from: u64,
	until: u64,
	gain: f32,
}

#[derive(Clone, Copy, Debug)]
struct GainRamp {
	frame: u64,
	end_frame: u64,
	target_gain: f32,
	current_gain: f64,
	factor: f64,
}

struct OutputMixer {
	gain_events: HeapCons<GainEvent>,
	next_event: Option<GainEvent>,
	current_gain: f32,
	ramp: Option<GainRamp>,
	applied_override_generation: u64,
	override_range: Option<OverrideRange>,
}

impl OutputMixer {
	fn new(gain_events: HeapCons<GainEvent>) -> Self {
		Self {
			gain_events,
			next_event: None,
			current_gain: 1.0,
			ramp: None,
			applied_override_generation: 0,
			override_range: None,
		}
	}

	fn reset(&mut self) {
		self.gain_events.clear();
		self.next_event = None;
		self.current_gain = 1.0;
		self.ramp = None;
		self.applied_override_generation = 0;
		self.override_range = None;
	}

	fn begin_block(&mut self, shared: &SharedControl, base_frame: u64) {
		let generation = shared.gain_override_generation();
		if generation != self.applied_override_generation {
			let from = shared.gain_override_from();
			if from != NO_GAIN_OVERRIDE_FRAME && from > base_frame {
				return;
			}
			self.applied_override_generation = generation;
			if from == NO_GAIN_OVERRIDE_FRAME {
				self.override_range = None;
			} else {
				let until = shared.gain_override_until();
				let gain = shared.gain_override_gain();
				let ratio = shared.gain_override_ratio();
				shared.compensate_volume(ratio);
				self.override_range = Some(OverrideRange { from, until, gain });
			}
			shared.mark_gain_override_applied(generation);
		}
		if let Some(range) = self.override_range.as_mut() {
			range.until = shared.gain_override_until();
			if base_frame >= range.until {
				self.override_range = None;
			}
		}
	}

	fn gain_at(&mut self, frame_index: u64) -> f32 {
		if let Some(ramp) = self.ramp.as_mut() {
			if frame_index >= ramp.end_frame {
				self.current_gain = ramp.target_gain;
				self.ramp = None;
			} else if frame_index > ramp.frame {
				let delta = frame_index - ramp.frame;
				ramp.current_gain *= ramp.factor.powf(delta as f64);
				ramp.frame = frame_index;
			}
		}
		if self.next_event.is_none() {
			self.next_event = self.gain_events.try_pop();
		}
		while let Some(event) = self.next_event {
			if event.frame > frame_index {
				break;
			}
			if self.override_range.is_some_and(|range| event.frame > range.from) {
				self.override_range = None;
			}
			let from_gain = sanitize_gain(
				self
				. ramp
				. map(|ramp| ramp.current_gain as f32)
				. unwrap_or(self.current_gain),
			);
			let target_gain = sanitize_gain(event.gain);
			if event.ramp_frames == 0 {
				self.current_gain = target_gain;
				self.ramp = None;
			} else {
				let ramp_end = event.frame.saturating_add(event.ramp_frames);
				if frame_index >= ramp_end {
					self.current_gain = target_gain;
					self.ramp = None;
				} else {
					let factor = (
						(target_gain as f64 / from_gain as f64)
						. powf(1.0 / event.ramp_frames as f64)
					);
					let elapsed = frame_index.saturating_sub(event.frame);
					let current_gain = from_gain as f64 * factor.powf(elapsed as f64);
					self.ramp = Some(GainRamp {
						frame: frame_index,
						end_frame: ramp_end,
						target_gain,
						current_gain,
						factor,
					});
				}
			}
			self.next_event = self.gain_events.try_pop();
		}
		if let Some(range) = self.override_range {
			if frame_index >= range.from && frame_index < range.until {
				return range.gain;
			}
		}
		if let Some(ramp) = self.ramp {
			return ramp.current_gain as f32;
		}
		self.current_gain
	}
}

fn sanitize_gain(gain: f32) -> f32 {
	if gain.is_finite() && gain > 0.0 {
		gain
	} else {
		1.0
	}
}

struct PreparedTrack {
	plan: PlanItem,
	stream: TrackStream,
	start_ms: u64,
}

struct PrepJob {
	plan: PlanItem,
	start_ms: u64,
	result: Receiver<Result<TrackStream, String>>,
}

fn poll_job(job: &PrepJob) -> Option<Result<TrackStream, String>> {
	match job.result.try_recv() {
		Ok(result) => Some(result),
		Err(TryRecvError::Empty) => None,
		Err(TryRecvError::Disconnected) => {
			Some(Err("preparation worker stopped unexpectedly".to_string()))
		}
	}
}

fn resolve_opened_plan(
	stream: &mut TrackStream,
	mut plan: PlanItem,
	desired: &PlanItem,
) -> PlanItem {
	if !plan.same_track(desired) {
		return plan;
	}
	if desired.source == plan.source {
		return desired.clone();
	}
	if (
		matches!(plan.source, StreamSource::WebDav { .. })
		&& matches!(desired.source, StreamSource::Local { .. })
	) {
		let StreamSource::Local { path } = &desired.source else {
			unreachable!()
		};
		match stream.switch_to_file(path) {
			Ok(()) => return desired.clone(),
			Err(error) => {
				log::warn!("could not switch prepared stream to cache: {error}");
			}
		}
	}
	plan.track = desired.track.clone();
	plan.duration_ms = desired.duration_ms;
	plan.gain = desired.gain;
	plan
}

fn reconcile_prepared_source(prepared: &mut PreparedTrack, desired: &PlanItem) {
	if !desired.same_track(&prepared.plan) {
		return;
	}
	prepared.plan = resolve_opened_plan(
		&mut prepared.stream,
		prepared.plan.clone(),
		desired,
	);
}

struct AudioRuntime {
	sink: AudioSignalSink,
	shared: Arc<SharedControl>,
	stream: Option<Stream>,
	producer: Option<HeapProd<f32>>,
	gain_producer: Option<HeapProd<GainEvent>>,
	ring_capacity: usize,
	output_rate: u32,
	devices: Vec<String>,
	active_device: Option<String>,
	documents: Arc<dyn DocumentProvider>,

	session: u64,
	active: Option<ActiveTrack>,
	prepared_next: Option<PreparedTrack>,
	pending_next: Option<PrepJob>,
	prepared_current: Option<PreparedTrack>,
	pending_current: Option<PrepJob>,
	current_plan: Option<PlanItem>,
	priming: bool,
	wait_for_next: bool,
	upcoming: VecDeque<PlanItem>,
	cycle_template: Vec<PlanItem>,
	cycle: bool,
	markers: VecDeque<StartMarker>,
	ring_tracks: VecDeque<RingTrack>,
	next_track_instance: u64,
	override_track: Option<(u64, bool)>,
	pending_override: Option<PendingOverride>,
	produced_frames: u64,
	drain_end: Option<u64>,
	flush_generation: u64,
	last_output_stats: Instant,
	diag: Option<AudioDiag>,
}

impl AudioRuntime {
	fn new(
		sink: AudioSignalSink,
		shared: Arc<SharedControl>,
		documents: Arc<dyn DocumentProvider>,
		diagnostics_path: Option<PathBuf>,
	) -> Self {
		let mut diag = diagnostics_path.and_then(|path| AudioDiag::open(&path));
		diag_log(&mut diag, "audio diagnostics started");
		Self {
			sink,
			shared,
			stream: None,
			producer: None,
			gain_producer: None,
			ring_capacity: 0,
			output_rate: 48_000,
			devices: Vec::new(),
			active_device: None,
			documents,
			session: 0,
			active: None,
			prepared_next: None,
			pending_next: None,
			prepared_current: None,
			pending_current: None,
			current_plan: None,
			priming: false,
			wait_for_next: false,
			upcoming: VecDeque::new(),
			cycle_template: Vec::new(),
			cycle: false,
			markers: VecDeque::new(),
			ring_tracks: VecDeque::new(),
			next_track_instance: 1,
			override_track: None,
			pending_override: None,
			produced_frames: 0,
			drain_end: None,
			flush_generation: 0,
			last_output_stats: Instant::now(),
			diag,
		}
	}

	fn run(mut self, commands: Receiver<AudioCommand>, initial_device: Option<String>) {
		self.rebuild_stream(initial_device.as_deref(), false);
		loop {
			let mut shutdown = false;
			while let Ok(command) = commands.try_recv() {
				if self.handle_command(command) {
					shutdown = true;
					break;
				}
			}
			if shutdown {
				break;
			}
			self.service_playback();
			match commands.recv_timeout(SERVICE_INTERVAL) {
				Ok(command) => {
					if self.handle_command(command) {
						break;
					}
				}
				Err(RecvTimeoutError::Timeout) => {}
				Err(RecvTimeoutError::Disconnected) => break,
			}
		}
		self.stream = None;
		self.producer = None;
	}

	fn log_diag(&mut self, line: impl AsRef<str>) {
		diag_log(&mut self.diag, line);
	}

	fn handle_command(&mut self, command: AudioCommand) -> bool {
		match command {
			AudioCommand::Load(plan) => {
				let upcoming = (
					plan
					. upcoming
					. iter()
					. map(describe_plan_item)
					. collect::<Vec<_>>()
					. join("; ")
				);
				let line = format!(
					"Load session={} current=[{}] upcoming=[{}] cycle={} start_ms={}",
					plan.session,
					describe_plan_item(&plan.current),
					upcoming,
					plan.cycle,
					plan.start_ms,
				);
				self.log_diag(line);
				if plan.session != self.session {
					self.start_plan(plan);
				} else {
					self.update_plan(plan);
				}
				false
			}
			AudioCommand::CacheReady { queue_id, path } => {
				self.log_diag(format!(
					"CacheReady queue_id={queue_id} path={}",
					path.display(),
				));
				self.switch_to_cached(queue_id, &path);
				false
			}
			AudioCommand::ApplyTrackGain { queue_id, gain } => {
				self.log_diag(format!(
					"ApplyTrackGain queue_id={queue_id} gain={gain:.4}",
				));
				self.apply_track_gain(queue_id, gain);
				false
			}
			AudioCommand::SetDevice(name) => {
				self.log_diag(format!("SetDevice {name:?}"));
				self.rebuild_stream(name.as_deref(), true);
				false
			}
			AudioCommand::Stop => {
				self.log_diag("Stop");
				self.stop_playback();
				false
			}
			AudioCommand::Shutdown => {
				self.log_diag("Shutdown");
				true
			}
		}
	}

	fn clear_playback_state(&mut self) {
		self.shared.cancel_gain_override();
		self.active = None;
		self.prepared_next = None;
		self.pending_next = None;
		self.prepared_current = None;
		self.pending_current = None;
		self.current_plan = None;
		self.priming = false;
		self.wait_for_next = false;
		self.upcoming.clear();
		self.cycle_template.clear();
		self.markers.clear();
		self.ring_tracks.clear();
		self.override_track = None;
		self.pending_override = None;
		self.drain_end = None;
	}

	fn stop_playback(&mut self) {
		self.flush_ring();
		self.clear_playback_state();
	}

	fn create_prepare_job(&mut self, plan: PlanItem, start_ms: u64) -> PrepJob {
		let output_rate = self.output_rate;
		let worker_plan = plan.clone();
		let documents = self.documents.clone();
		let (result_tx, result_rx) = channel();
		let spawn_result = (
			thread::Builder::new()
			. name("legato-prepare".to_string())
			. spawn(move || {
				let result = (
					TrackStream::open(&worker_plan, output_rate, start_ms, &documents)
					. and_then(|mut stream| {
						stream.fill_pending(DECODE_TARGET_FRAMES)?;
						Ok(stream)
					})
				);
				let _ = result_tx.send(result);
			})
		);
		if let Err(error) = spawn_result {
			log::warn!("could not start preparation worker: {error}");
		}
		PrepJob {
			plan,
			start_ms,
			result: result_rx,
		}
	}

	fn start_plan(&mut self, plan: AudioPlan) {
		self.log_diag(format!(
			"start_plan session={} start_ms={} cycle={} upcoming_count={}",
			plan.session,
			plan.start_ms,
			plan.cycle,
			plan.upcoming.len(),
		));
		self.session = plan.session;
		let old_prepared = self.prepared_next.take();
		let old_pending = self.pending_next.take();
		self.active = None;
		self.prepared_current = None;
		self.pending_current = None;
		self.markers.clear();
		self.ring_tracks.clear();
		self.override_track = None;
		self.pending_override = None;
		self.drain_end = None;
		self.cycle = plan.cycle;
		self.cycle_template = plan.upcoming.clone();
		let upcoming: VecDeque<PlanItem> = plan.upcoming.into_iter().collect();
		let front = upcoming.front().cloned();
		let keep_prepared = old_prepared.filter(|prepared| {
			front
			. as_ref()
			. is_some_and(|next| next.same_track(&prepared.plan))
		});
		let keep_pending = old_pending.filter(|job| {
			front
			. as_ref()
			. is_some_and(|next| next.same_track(&job.plan))
		});
		self.upcoming = upcoming;
		self.prepared_next = None;
		self.pending_next = None;
		self.current_plan = Some(plan.current.clone());
		self.wait_for_next = plan.start_ms > 0;
		self.priming = true;
		self.flush_ring();
		if self.producer.is_none() {
			let queue_id = plan.current.queue_id;
			self.cycle = false;
			self.upcoming.clear();
			self.cycle_template.clear();
			self.priming = false;
			self.wait_for_next = false;
			self.current_plan = None;
			(
				self.sink
			)(AudioSignal::TrackError {
				session: self.session,
				queue_id,
				message: "No audio output device is available.".to_string(),
				active: true,
			});
			return;
		}
		self.pending_current = Some(self.create_prepare_job(plan.current, plan.start_ms));
		if let Some(mut prepared) = keep_prepared {
			if let Some(next) = self.upcoming.front().cloned() {
				reconcile_prepared_source(&mut prepared, &next);
			}
			self.prepared_next = Some(prepared);
		} else if let Some(job) = keep_pending {
			self.pending_next = Some(job);
		} else {
			self.ensure_next_job();
		}
	}

	fn update_plan(&mut self, plan: AudioPlan) {
		let active_id = self.active.as_ref().map(|active| active.plan.queue_id);
		let upcoming_ids: Vec<u64> = plan.upcoming.iter().map(|item| item.queue_id).collect();
		self.log_diag(format!(
			"update_plan session={} current_queue={} active_queue={active_id:?} upcoming_ids={upcoming_ids:?}",
			plan.session,
			plan.current.queue_id,
		));
		self.cycle = plan.cycle;
		self.cycle_template = plan.upcoming.clone();
		let mut upcoming: VecDeque<PlanItem> = plan.upcoming.into_iter().collect();
		if let Some(active) = &self.active {
			if active.plan.queue_id != plan.current.queue_id {
				if let Some(position) = (
					upcoming.iter().position(|item| item.queue_id == active.plan.queue_id)
				) {
					upcoming.drain(..=position);
				}
			}
		}
		self.upcoming = upcoming;
		if self.priming {
			if let Some(current) = self.prepared_current.as_mut() {
				if current.plan.same_track(&plan.current) {
					current.plan.gain = plan.current.gain;
					current.plan.duration_ms = plan.current.duration_ms;
				}
			}
			if let Some(job) = self.pending_current.as_mut() {
				if job.plan.same_track(&plan.current) {
					job.plan.gain = plan.current.gain;
				}
			}
			if self.current_plan.as_ref().is_some_and(|current| {
				current.same_track(&plan.current)
			}) {
				self.current_plan = Some(plan.current);
			}
		}
		self.retain_next_preparation();
	}

	fn retain_next_preparation(&mut self) {
		if let Some(mut prepared) = self.prepared_next.take() {
			if let Some(next) = self.upcoming.front().cloned() {
				if next.same_track(&prepared.plan) {
					reconcile_prepared_source(&mut prepared, &next);
					self.prepared_next = Some(prepared);
				}
			}
		}
		if self.prepared_next.is_some() {
			self.pending_next = None;
			return;
		}
		let keep_pending = (
			self.pending_next
			. as_ref()
			. zip(self.upcoming.front())
			. is_some_and(|(job, next)| next.same_track(&job.plan))
		);
		if !keep_pending {
			self.pending_next = None;
		} else if let (Some(job), Some(next)) = (
			self.pending_next.as_mut(),
			self.upcoming.front(),
		) {
			job.plan.gain = next.gain;
		}
	}

	fn switch_to_cached(&mut self, queue_id: u64, path: &Path) {
		let mut notes = Vec::new();
		if let Some(active) = self.active.as_mut() {
			if (
				active.plan.queue_id == queue_id
				&& matches!(active.plan.source, StreamSource::WebDav { .. })
			) {
				match active.stream.switch_to_file(path) {
					Ok(()) => {
						active.plan.source = StreamSource::Local { path: path.to_path_buf() };
						notes.push(format!(
							"cache switch: active queue_id={queue_id} switched to local file",
						));
					}
					Err(error) => {
						let line = format!(
							"cache switch: active queue_id={queue_id} failed: {error}",
						);
						log::warn!("could not switch active stream to cache: {error}");
						notes.push(line);
					}
				}
			}
		}
		if let Some(prepared) = self.prepared_next.as_mut() {
			if (
				prepared.plan.queue_id == queue_id
				&& matches!(prepared.plan.source, StreamSource::WebDav { .. })
			) {
				match prepared.stream.switch_to_file(path) {
					Ok(()) => {
						prepared.plan.source = StreamSource::Local {
							path: path.to_path_buf(),
						};
						notes.push(format!(
							"cache switch: prepared_next queue_id={queue_id} switched to local file",
						));
					}
					Err(error) => {
						let line = format!(
							"cache switch: prepared_next queue_id={queue_id} failed: {error}",
						);
						log::warn!("could not switch prepared stream to cache: {error}");
						notes.push(line);
					}
				}
			}
		}
		if let Some(prepared) = self.prepared_current.as_mut() {
			if (
				prepared.plan.queue_id == queue_id
				&& matches!(prepared.plan.source, StreamSource::WebDav { .. })
			) {
				match prepared.stream.switch_to_file(path) {
					Ok(()) => {
						prepared.plan.source = StreamSource::Local {
							path: path.to_path_buf(),
						};
						notes.push(format!(
							"cache switch: prepared_current queue_id={queue_id} switched to local file",
						));
					}
					Err(error) => {
						let line = format!(
							"cache switch: prepared_current queue_id={queue_id} failed: {error}",
						);
						log::warn!("could not switch prepared stream to cache: {error}");
						notes.push(line);
					}
				}
			}
		}
		if let Some(current) = self.current_plan.as_mut() {
			if (
				current.queue_id == queue_id
				&& matches!(current.source, StreamSource::WebDav { .. })
			) {
				current.source = StreamSource::Local { path: path.to_path_buf() };
			}
		}
		if notes.is_empty() {
			notes.push(format!(
				"cache switch: queue_id={queue_id} not matched (active={:?} prepared_next={:?} prepared_current={:?})",
				self.active.as_ref().map(|active| active.plan.queue_id),
				self.prepared_next.as_ref().map(|prepared| prepared.plan.queue_id),
				self.prepared_current.as_ref().map(|prepared| prepared.plan.queue_id),
			));
		}
		for note in notes {
			self.log_diag(note);
		}
	}

	fn ensure_next_job(&mut self) {
		if self.prepared_next.is_some() || self.pending_next.is_some() {
			return;
		}
		if self.upcoming.is_empty() && self.cycle && !self.cycle_template.is_empty() {
			self.upcoming = self.cycle_template.iter().cloned().collect();
		}
		let Some(next) = self.upcoming.front().cloned() else {
			return;
		};
		self.pending_next = Some(self.create_prepare_job(next, 0));
	}

	fn poll_pending_next(&mut self) {
		let Some(job) = self.pending_next.take() else {
			return;
		};
		let Some(result) = poll_job(&job) else {
			self.pending_next = Some(job);
			return;
		};
		let Some(next) = self.upcoming.front().cloned() else {
			return;
		};
		if !next.same_track(&job.plan) {
			return;
		}
		match result {
			Ok(mut stream) => {
				let plan = resolve_opened_plan(&mut stream, job.plan, &next);
				self.prepared_next = Some(PreparedTrack {
					plan,
					stream,
					start_ms: 0,
				});
			}
			Err(message) => {
				self.upcoming.pop_front();
				self.report_prefetch_error(&next, message);
				self.ensure_next_job();
			}
		}
	}

	fn report_prefetch_error(&mut self, plan: &PlanItem, message: String) {
		if self.cycle {
			self.cycle = false;
			self.upcoming.clear();
			self.cycle_template.clear();
		}
		(
			self.sink
		)(AudioSignal::TrackError {
			session: self.session,
			queue_id: plan.queue_id,
			message,
			active: false,
		});
	}

	fn poll_priming(&mut self) -> bool {
		if self.prepared_current.is_none() {
			let Some(job) = self.pending_current.take() else {
				return false;
			};
			let Some(result) = poll_job(&job) else {
				self.pending_current = Some(job);
				return false;
			};
			match result {
				Ok(mut stream) => {
					let desired = (
						self.current_plan.clone().unwrap_or_else(|| job.plan.clone())
					);
					let plan = resolve_opened_plan(&mut stream, job.plan, &desired);
					self.prepared_current = Some(PreparedTrack {
						plan,
						stream,
						start_ms: job.start_ms,
					});
				}
				Err(message) => {
					self.fail_without_active(job.plan.queue_id, message);
					return false;
				}
			}
		}
		if (
			self.wait_for_next
			&& !self.upcoming.is_empty()
			&& self.prepared_next.is_none()
		) {
			self.ensure_next_job();
			return false;
		}
		let Some(prepared) = self.prepared_current.take() else {
			return false;
		};
		self.activate_track(prepared.plan, prepared.stream, prepared.start_ms, 0);
		self.priming = false;
		self.wait_for_next = false;
		self.current_plan = None;
		self.ensure_next_job();
		true
	}

	fn activate_track(
		&mut self,
		mut plan: PlanItem,
		stream: TrackStream,
		start_ms: u64,
		ramp_frames: u64,
	) {
		let start_frame = self.produced_frames;
		let gain = sanitize_gain(plan.gain);
		plan.gain = gain;
		let instance = self.next_track_instance;
		self.next_track_instance += 1;
		let pending_frames = stream.pending.len();
		let source = describe_source(&plan.source);
		let queue_id = plan.queue_id;
		if let Some(producer) = self.gain_producer.as_mut() {
			if (
				producer
				. try_push(GainEvent { frame: start_frame, gain, ramp_frames })
				. is_err()
			) {
				log::warn!("the audio gain event queue is full");
			}
		}
		self.ring_tracks.push_back(RingTrack {
			instance,
			queue_id: plan.queue_id,
			start_frame,
			end_frame: None,
			gain,
		});
		self.markers.push_back(StartMarker {
			start_frame,
			queue_id: plan.queue_id,
			start_ms,
			duration_ms: stream.duration_ms,
			gain,
		});
		self.active = Some(ActiveTrack::new(plan, stream, instance, start_frame));
		self.log_diag(format!(
			"activate track queue_id={queue_id} instance={instance} start_frame={start_frame} pending_frames={pending_frames} gain={gain:.4} ramp_frames={ramp_frames} start_ms={start_ms} source={source}",
		));
	}

	fn next_planned_gain(&self) -> Option<f32> {
		if let Some(prepared) = &self.prepared_next {
			return Some(prepared.plan.gain);
		}
		if let Some(job) = &self.pending_next {
			return Some(job.plan.gain);
		}
		self.upcoming.front().map(|item| item.gain)
	}

	fn schedule_outgoing_gain_bridge(&mut self, active: &mut ActiveTrack, end_frame: u64) {
		let Some(next_gain) = self.next_planned_gain() else {
			return;
		};
		let outgoing = sanitize_gain(active.plan.gain);
		let incoming = sanitize_gain(next_gain);
		if (outgoing - incoming).abs() <= GAIN_BRIDGE_MIN_DIFF {
			return;
		}
		let ramp_frames = gain_transition_frames(self.output_rate);
		let ramp_start = (
			end_frame
			. saturating_sub(ramp_frames)
			. max(active.start_frame)
		);
		let ramp_frames = end_frame.saturating_sub(ramp_start);
		if ramp_frames == 0 {
			return;
		}
		let midpoint = ((outgoing as f64 * incoming as f64).sqrt()) as f32;
		active.bridge_out = true;
		if let Some(producer) = self.gain_producer.as_mut() {
			if (
				producer
				. try_push(GainEvent {
					frame: ramp_start,
					gain: midpoint,
					ramp_frames,
				})
				. is_err()
			) {
				log::warn!("the audio gain event queue is full");
			}
		}
		self.log_diag(format!(
			"gain bridge out queue_id={} from={outgoing:.4} to={midpoint:.4} next={incoming:.4} frames={ramp_start}..{end_frame}",
			active.plan.queue_id,
		));
	}

	fn finish_ring_track(&mut self, instance: u64, end_frame: u64) {
		if let Some(track) = self.ring_tracks.iter_mut().find(|track| track.instance == instance) {
			track.end_frame = Some(end_frame);
		}
		if self.override_track.is_some_and(|(track, _)| track == instance) {
			self.shared.set_gain_override_until(end_frame);
			self.override_track = None;
		}
		self.log_diag(format!(
			"track pushed done instance={instance} end_frame={end_frame}",
		));
	}

	fn prune_ring_tracks(&mut self, played: u64) {
		while let Some(track) = self.ring_tracks.front() {
			if track.end_frame.is_some_and(|end| end <= played) {
				self.ring_tracks.pop_front();
			} else {
				break;
			}
		}
	}

	fn apply_track_gain(&mut self, queue_id: u64, gain: f32) {
		let gain = sanitize_gain(gain);
		let played = self.shared.played_frames();
		self.prune_ring_tracks(played);
		let Some(index) = self.ring_tracks.iter().position(|track| {
			track.queue_id == queue_id
			&& track.start_frame <= played
			&& track.end_frame.is_none_or(|end| played < end)
		}) else {
			self.log_diag(format!(
				"ApplyTrackGain ignored queue_id={queue_id} gain={gain:.4} played={played} (no active ring track)",
			));
			return;
		};
		let old_gain = self.ring_tracks[index].gain;
		if (old_gain - gain).abs() <= 0.000_1 {
			self.log_diag(format!(
				"ApplyTrackGain unchanged queue_id={queue_id} gain={gain:.4}",
			));
			return;
		}
		let instance = self.ring_tracks[index].instance;
		let until = self.ring_tracks[index].end_frame.unwrap_or(NO_GAIN_OVERRIDE_FRAME);
		self.ring_tracks[index].gain = gain;
		let ratio = old_gain / gain;
		let generation = (
			self
			. shared
			. schedule_gain_override(played, until, gain, ratio)
		);
		self.log_diag(format!(
			"ApplyTrackGain applied queue_id={queue_id} instance={instance} old_gain={old_gain:.4} gain={gain:.4} ratio={ratio:.4} from={played} until={until}",
		));
		self.pending_override = Some(PendingOverride { generation });
		self.override_track = if until == NO_GAIN_OVERRIDE_FRAME {
			Some((instance, false))
		} else {
			None
		};
		if let Some(active) = self.active.as_mut() {
			if active.instance == instance {
				active.plan.gain = gain;
			}
		}
	}

	fn emit_gain_applied(&mut self) {
		let Some(pending) = self.pending_override.as_ref() else {
			return;
		};
		if self.shared.gain_override_applied_generation() < pending.generation {
			return;
		}
		self.pending_override = None;
		let volume = self.shared.volume();
		(self.sink)(AudioSignal::TrackGainApplied {
			session: self.session,
			volume,
		});
	}

	fn service_playback(&mut self) {
		self.report_output_diagnostics();
		self.emit_signals();
		self.emit_gain_applied();
		let played = self.shared.played_frames();
		self.prune_ring_tracks(played);
		if self.pending_next.is_some() {
			self.poll_pending_next();
		}
		if self.priming {
			if !self.poll_priming() {
				self.emit_signals();
				return;
			}
		}
		if self.active.is_some() {
			self.ensure_next_job();
		}
		if let Err(message) = self.fill_ring() {
			let queue_id = self.active.as_ref().map(|active| active.plan.queue_id).unwrap_or(0);
			self.fail_active(queue_id, message);
			return;
		}
		self.emit_signals();
	}

	fn report_output_diagnostics(&mut self) {
		let (long_gaps, long_gap_max_us) = self.shared.take_output_long_gaps();
		if long_gaps > 0 {
			let line = format!(
				"audio callback stalls >=25 ms: count={long_gaps} longest={:.1} ms",
				long_gap_max_us as f32 / 1000.0,
			);
			log::warn!("{line}");
			self.log_diag(line);
		}
		let underrun_frames = self.shared.take_output_underrun_frames();
		if underrun_frames > 0 {
			let line = format!(
				"audio output underrun: {underrun_frames} frames of silence written from an empty ring buffer",
			);
			log::warn!("{line}");
			self.log_diag(line);
		}
		if self.last_output_stats.elapsed() >= OUTPUT_STATS_INTERVAL {
			let stats = self.shared.take_output_callback_stats();
			if stats.callbacks > 0 {
				let min_frames = if stats.min_frames == u64::MAX {
					0
				} else {
					stats.min_frames
				};
				let line = format!(
					"output stats: callbacks={} frames={}..{} max_gap={:.1} ms",
					stats.callbacks,
					min_frames,
					stats.max_frames,
					stats.max_gap_us as f32 / 1000.0,
				);
				self.log_diag(line);
			}
			self.last_output_stats = Instant::now();
		}
	}

	fn has_future_audio(&self) -> bool {
		self.prepared_next.is_some()
		|| self.pending_next.is_some()
		|| !self.upcoming.is_empty()
		|| (self.cycle && !self.cycle_template.is_empty())
	}

	fn fill_ring(&mut self) -> Result<(), String> {
		let result = self.fill_ring_inner();
		let capacity = self.ring_capacity;
		let primed = self.producer.as_ref().is_some_and(|producer| {
			producer.vacant_len() < capacity
		});
		self.shared.set_output_primed(primed);
		result
	}

	fn fill_ring_inner(&mut self) -> Result<(), String> {
		loop {
			let Some(mut active) = self.active.take() else {
				break;
			};
			if !active.pushed_done {
				let mut failure = None;
				let mut finished = None;
				if let Some(producer) = self.producer.as_mut() {
					loop {
						if let Err(error) = active.stream.fill_pending(DECODE_TARGET_FRAMES) {
							failure = Some(error);
							break;
						}
						let vacant_frames = producer.vacant_len() / 2;
						let pushed = active.stream.push_pending(producer, vacant_frames);
						self.produced_frames += pushed as u64;
						if active.stream.is_finished() {
							active.pushed_done = true;
							active.end_frame = Some(self.produced_frames);
							finished = Some((active.instance, self.produced_frames));
							break;
						}
						if pushed == 0 || producer.vacant_len() < 2 {
							break;
						}
					}
				} else {
					active.pushed_done = true;
					active.end_frame = Some(self.produced_frames);
					finished = Some((active.instance, self.produced_frames));
				}
				if let Some((instance, end_frame)) = finished {
					self.finish_ring_track(instance, end_frame);
					self.schedule_outgoing_gain_bridge(&mut active, end_frame);
				}
				if let Some(error) = failure {
					self.active = Some(active);
					return Err(error);
				}
			}
			if !active.pushed_done {
				self.active = Some(active);
				break;
			}
			if let Some(prepared) = self.prepared_next.take() {
				if self.upcoming.front().is_some_and(|next| {
					next.same_track(&prepared.plan)
				}) {
					self.upcoming.pop_front();
				}
				let ramp_frames = if active.bridge_out {
					gain_transition_frames(self.output_rate)
				} else {
					0
				};
				self.activate_track(prepared.plan, prepared.stream, prepared.start_ms, ramp_frames);
				continue;
			}
			if self.has_future_audio() {
				self.active = Some(active);
				break;
			}
			let end_frame = active.end_frame.unwrap_or(self.produced_frames);
			self.drain_end = Some(end_frame);
			break;
		}
		Ok(())
	}

	fn emit_signals(&mut self) {
		let played = self.shared.played_frames();
		while let Some(marker) = self.markers.front() {
			if played < marker.start_frame {
				break;
			}
			let marker = self.markers.pop_front().unwrap_or_else(|| unreachable!());
			let line = format!(
				"TrackStarted session={} queue_id={} start_frame={} played={} start_ms={} duration_ms={:?} gain={:.4}",
				self.session,
				marker.queue_id,
				marker.start_frame,
				played,
				marker.start_ms,
				marker.duration_ms,
				marker.gain,
			);
			(
				self.sink
			)(AudioSignal::TrackStarted {
				session: self.session,
				queue_id: marker.queue_id,
				start_frame: marker.start_frame,
				start_ms: marker.start_ms,
				duration_ms: marker.duration_ms,
				gain: marker.gain,
			});
			self.log_diag(line);
		}
		if let Some(end_frame) = self.drain_end {
			if played >= end_frame {
				let line = format!(
					"Ended session={} end_frame={} played={played}",
					self.session,
					end_frame,
				);
				self.drain_end = None;
				(self.sink)(AudioSignal::Ended { session: self.session });
				self.log_diag(line);
			}
		}
	}

	fn fail_without_active(&mut self, queue_id: u64, message: String) {
		self.flush_ring();
		self.clear_playback_state();
		self.cycle = false;
		(
			self.sink
		)(AudioSignal::TrackError {
			session: self.session,
			queue_id,
			message,
			active: true,
		});
	}

	fn fail_active(&mut self, queue_id: u64, message: String) {
		self.fail_without_active(queue_id, message);
	}

	fn flush_ring(&mut self) {
		self.shared.cancel_gain_override();
		self.shared.set_output_primed(false);
		self.pending_override = None;
		self.override_track = None;
		self.ring_tracks.clear();
		let before_played = self.shared.played_frames();
		if self.producer.is_none() {
			self.produced_frames = before_played;
			self.log_diag(format!(
				"flush_ring skipped (no output) played={before_played}",
			));
			return;
		}
		self.flush_generation += 1;
		let generation = self.flush_generation;
		self.shared.flush_generation.store(generation, Ordering::Release);
		let started = Instant::now();
		let deadline = started + FLUSH_TIMEOUT;
		let mut late = false;
		while self.shared.flush_acknowledged.load(Ordering::Acquire) != generation {
			if Instant::now() >= deadline {
				late = true;
				log::warn!("audio callback did not acknowledge a flush in time");
				break;
			}
			thread::sleep(Duration::from_millis(1));
		}
		self.produced_frames = self.shared.played_frames();
		let after_played = self.produced_frames;
		self.log_diag(format!(
			"flush_ring gen={generation} late={late} elapsed_ms={:.2} before_played={before_played} after_played={after_played}",
			started.elapsed().as_secs_f32() * 1000.0,
		));
	}

	fn rebuild_stream(&mut self, requested: Option<&str>, device_changed: bool) {
		self.log_diag(format!(
			"rebuild_stream requested={requested:?} device_changed={device_changed}",
		));
		self.stream = None;
		self.producer = None;
		self.gain_producer = None;
		self.clear_playback_state();
		self.cycle = false;
		self.produced_frames = self.shared.played_frames();
		self.active_device = None;
		self.output_rate = 48_000;

		let host = cpal::default_host();
		let enumerated: Vec<Device> = (
			host
			. output_devices()
			. map(|devices| devices.collect())
			. unwrap_or_default()
		);
		let mut names: Vec<String> = enumerated.iter().map(device_name).collect();
		names.sort_by_key(|name| name.to_lowercase());
		names.dedup();
		self.devices = names;

		let default_device = host.default_output_device();
		let selected = match requested {
			Some(name) => {
				enumerated
				. iter()
				. find(|device| device_name(device) == name)
				. cloned()
				. or_else(|| default_device.filter(|device| device_name(device) == name))
			}
			None => default_device.or_else(|| enumerated.into_iter().next()),
		};
		let Some(device) = selected else {
			let error = match requested {
				Some(name) => format!("Output device \"{name}\" was not found."),
				None => "No audio output device was found.".to_string(),
			};
			self.emit_device_signal(device_changed, Some(error));
			return;
		};
		let supported = match device.default_output_config() {
			Ok(supported) => supported,
			Err(error) => {
				self.emit_device_signal(
					device_changed,
					Some(format!("Could not read the output device configuration: {error}")),
				);
				return;
			}
		};
		let device_name_value = device_name(&device);
		self.log_diag(format!(
			"selected output device={device_name_value:?} format={:?} rate={} channels={} supported_buffer={:?}",
			supported.sample_format(),
			supported.sample_rate().0,
			supported.channels(),
			supported.buffer_size(),
		));
		let shared = self.shared.clone();
		match create_output_stream(&device, supported, shared, &mut self.diag) {
			Ok((stream, producer, gain_producer, rate)) => {
				self.output_rate = rate;
				self.ring_capacity = ring_capacity_for(rate);
				self.shared.sample_rate.store(rate, Ordering::Release);
				self.active_device = Some(device_name_value);
				self.stream = Some(stream);
				self.producer = Some(producer);
				self.gain_producer = Some(gain_producer);
				self.emit_device_signal(device_changed, None);
			}
			Err(error) => {
				self.log_diag(format!("output open failed: {error}"));
				self.emit_device_signal(device_changed, Some(error));
			}
		}
	}

	fn emit_device_signal(&self, device_changed: bool, error: Option<String>) {
		let devices = self.devices.clone();
		let active_device = self.active_device.clone();
		if device_changed {
			(
				self.sink
			)(AudioSignal::DeviceChanged {
				active_device,
				devices,
				error,
			});
		} else {
			(
				self.sink
			)(AudioSignal::Ready {
				active_device,
				devices,
				error,
			});
		}
	}
}

fn device_name(device: &Device) -> String {
	device.name().unwrap_or_else(|_| "Unknown output".to_string())
}

fn buffered_output_config(config: &StreamConfig, buffer_ms: u32) -> StreamConfig {
	let frames = (
		(config.sample_rate.0 as u64 * buffer_ms as u64 + 500) / 1000
	)
	. max(1)
	. min(u32::MAX as u64) as u32;
	StreamConfig {
		channels: config.channels,
		sample_rate: config.sample_rate,
		buffer_size: BufferSize::Fixed(frames),
	}
}

fn create_output_stream(
	device: &Device,
	supported: SupportedStreamConfig,
	shared: Arc<SharedControl>,
	diag: &mut Option<AudioDiag>,
) -> Result<(Stream, HeapProd<f32>, HeapProd<GainEvent>, u32), String> {
	let sample_rate = supported.sample_rate().0;
	let format = supported.sample_format();
	let default_config: StreamConfig = supported.config();
	let mut configs = Vec::new();
	if cfg!(windows) {
		configs.push(buffered_output_config(&default_config, WINDOWS_OUTPUT_BUFFER_MS));
	}
	configs.push(default_config);
	let last_index = configs.len() - 1;
	let mut last_error = None;
	for (index, config) in configs.into_iter().enumerate() {
		diag_log(
			diag,
			format!(
				"trying output config rate={} channels={} format={:?} buffer={:?}",
				config.sample_rate.0,
				config.channels,
				format,
				config.buffer_size,
			),
		);
		match build_output_stream_with_ring(device, format, &config, shared.clone()) {
			Ok((stream, producer, gain_producer)) => {
				let line = format!(
					"audio output opened: {} Hz, {} ch, {:?}, buffer {:?}",
					config.sample_rate.0,
					config.channels,
					format,
					config.buffer_size,
				);
				log::info!("{line}");
				diag_log(diag, line);
				return Ok((stream, producer, gain_producer, sample_rate));
			}
			Err(error) => {
				if index < last_index {
					let line = format!(
						"could not open audio output with buffer {:?} ({error}); using the device default",
						config.buffer_size,
					);
					log::warn!("{line}");
					diag_log(diag, line);
				} else {
					diag_log(
						diag,
						format!(
							"could not open audio output with buffer {:?}: {error}",
							config.buffer_size,
						),
					);
				}
				last_error = Some(error);
			}
		}
	}
	Err(last_error.unwrap_or_else(|| "could not open audio output".to_string()))
}

fn ring_capacity_for(sample_rate: u32) -> usize {
	// Three seconds of stereo samples: enough lookahead to schedule the
	// two-second outgoing normalization bridge before its first frame plays.
	((sample_rate as usize * 6).max(16_384) + 1) & !1
}

fn gain_transition_frames(sample_rate: u32) -> u64 {
	(
		(sample_rate as u64 * GAIN_TRANSITION_MS as u64 + 500) / 1000
	)
	. max(1)
}

fn build_output_stream_with_ring(
	device: &Device,
	format: SampleFormat,
	config: &StreamConfig,
	shared: Arc<SharedControl>,
) -> Result<(Stream, HeapProd<f32>, HeapProd<GainEvent>), String> {
	let sample_rate = config.sample_rate.0;
	let capacity = ring_capacity_for(sample_rate);
	let ring = HeapRb::<f32>::new(capacity);
	let (producer, consumer) = ring.split();
	let gain_ring = HeapRb::<GainEvent>::new(64);
	let (gain_producer, gain_consumer) = gain_ring.split();
	let stream = match format {
		SampleFormat::I8 => build_stream::<i8>(device, config, consumer, gain_consumer, shared)?,
		SampleFormat::I16 => build_stream::<i16>(device, config, consumer, gain_consumer, shared)?,
		SampleFormat::I32 => build_stream::<i32>(device, config, consumer, gain_consumer, shared)?,
		SampleFormat::I64 => build_stream::<i64>(device, config, consumer, gain_consumer, shared)?,
		SampleFormat::U8 => build_stream::<u8>(device, config, consumer, gain_consumer, shared)?,
		SampleFormat::U16 => build_stream::<u16>(device, config, consumer, gain_consumer, shared)?,
		SampleFormat::U32 => build_stream::<u32>(device, config, consumer, gain_consumer, shared)?,
		SampleFormat::U64 => build_stream::<u64>(device, config, consumer, gain_consumer, shared)?,
		SampleFormat::F32 => build_stream::<f32>(device, config, consumer, gain_consumer, shared)?,
		SampleFormat::F64 => build_stream::<f64>(device, config, consumer, gain_consumer, shared)?,
		other => return Err(format!("unsupported output sample format: {other:?}")),
	};
	stream.play().map_err(|error| format!("could not start audio output: {error}"))?;
	Ok((stream, producer, gain_producer))
}

fn build_stream<T>(
	device: &Device,
	config: &StreamConfig,
	mut consumer: HeapCons<f32>,
	gain_consumer: HeapCons<GainEvent>,
	shared: Arc<SharedControl>,
) -> Result<Stream, String>
where T: SizedSample + FromSample<f32>,
{
	let channels = (config.channels as usize).max(1);
	let mut consumer_generation = shared.flush_generation.load(Ordering::Acquire);
	let mut mixer = OutputMixer::new(gain_consumer);
	let mut last_callback = None;
	let callback = move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
		let frames = data.len() / channels;
		let now = Instant::now();
		let gap_us = match last_callback {
			Some(last) => (
				now.saturating_duration_since(last).as_micros().min(u64::MAX as u128) as u64
			),
			None => 0,
		};
		last_callback = Some(now);
		shared.record_output_callback(
			frames as u64,
			gap_us,
			gap_us >= OUTPUT_LONG_GAP_US,
		);
		let zero = T::from_sample(0.0_f32);
		let target_generation = shared.flush_generation.load(Ordering::Acquire);
		if target_generation != consumer_generation {
			consumer.clear();
			consumer_generation = target_generation;
			mixer.reset();
			shared.flush_acknowledged.store(target_generation, Ordering::Release);
			for sample in data.iter_mut() {
				*sample = zero;
			}
			return;
		}
		if shared.paused() {
			for sample in data.iter_mut() {
				*sample = zero;
			}
			return;
		}
		let base_frame = shared.played_frames.load(Ordering::Acquire);
		mixer.begin_block(&shared, base_frame);
		let volume = if shared.muted() { 0.0 } else { shared.volume() };
		let mut filled_samples = 0_usize;
		let mut played_frames = 0_u64;
		for _ in 0..frames {
			let mut frame = [0.0_f32; 2];
			if consumer.pop_slice(&mut frame) < 2 {
				break;
			}
			let gain = mixer.gain_at(base_frame + played_frames);
			let scale = gain * volume;
			let left = frame[0] * scale;
			let right = frame[1] * scale;
			if channels == 1 {
				data[filled_samples] = T::from_sample((left + right) * 0.5);
			} else {
				data[filled_samples] = T::from_sample(left);
				data[filled_samples + 1] = T::from_sample(right);
				for sample in &mut data[filled_samples + 2..filled_samples + channels] {
					*sample = zero;
				}
			}
			filled_samples += channels;
			played_frames += 1;
		}
		for sample in &mut data[filled_samples..] {
			*sample = zero;
		}
		let missing_frames = (frames as u64).saturating_sub(played_frames);
		if missing_frames > 0 && shared.output_primed() {
			shared.record_output_underrun(missing_frames);
		}
		if played_frames > 0 {
			shared.played_frames.fetch_add(played_frames, Ordering::AcqRel);
		}
	};
	device
	. build_output_stream(
		config,
		callback,
		|error| log::warn!("audio output stream error: {error}"),
		None,
	)
	. map_err(|error| format!("could not open audio output: {error}"))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::audio::decoder::write_test_wav;
	use crate::model::Track;
	use std::io::{BufRead, BufReader};
	use std::net::{TcpListener, TcpStream};
	use std::sync::atomic::AtomicBool;
	use std::sync::mpsc::{Receiver as StdReceiver, channel as std_channel};

	fn plan_item(queue_id: u64, path: &Path) -> PlanItem {
		PlanItem {
			queue_id,
			track: Track::local(path),
			source: StreamSource::Local { path: path.to_path_buf() },
			duration_ms: None,
			gain: 1.0,
		}
	}

	fn setup_test_runtime(
		capacity: usize,
		output_rate: u32,
	) -> (AudioRuntime, StdReceiver<AudioSignal>, HeapCons<f32>) {
		let (signal_tx, signal_rx) = std_channel();
		let sink: AudioSignalSink = Arc::new(move |signal| {
			let _ = signal_tx.send(signal);
		});
		let mut runtime = AudioRuntime::new(
			sink,
			Arc::new(SharedControl::new()),
			Arc::new(crate::documents::UnsupportedDocumentProvider),
			None,
		);
		let ring = HeapRb::<f32>::new(capacity);
		let (producer, consumer) = ring.split();
		runtime.producer = Some(producer);
		runtime.ring_capacity = capacity;
		runtime.output_rate = output_rate;
		(runtime, signal_rx, consumer)
	}

	fn setup_test_runtime_with_gain(
		capacity: usize,
		output_rate: u32,
	) -> (AudioRuntime, StdReceiver<AudioSignal>, HeapCons<f32>, HeapCons<GainEvent>) {
		let (mut runtime, signals, consumer) = setup_test_runtime(capacity, output_rate);
		let ring = HeapRb::<GainEvent>::new(64);
		let (producer, gain_consumer) = ring.split();
		runtime.gain_producer = Some(producer);
		(runtime, signals, consumer, gain_consumer)
	}

	fn ack_flushes(shared: &Arc<SharedControl>, stop: Arc<AtomicBool>) -> thread::JoinHandle<()> {
		let shared = shared.clone();
		thread::spawn(move || {
			while !stop.load(Ordering::Acquire) {
				let generation = shared.flush_generation.load(Ordering::Acquire);
				if generation > shared.flush_acknowledged.load(Ordering::Acquire) {
					shared.flush_acknowledged.store(generation, Ordering::Release);
				}
				thread::sleep(Duration::from_millis(1));
			}
		})
	}

	fn drain(consumer: &mut HeapCons<f32>, runtime: &AudioRuntime) -> Vec<[f32; 2]> {
		let mut frames = Vec::new();
		loop {
			let mut frame = [0.0_f32; 2];
			if consumer.pop_slice(&mut frame) < 2 {
				break;
			}
			frames.push(frame);
		}
		runtime.shared.played_frames.fetch_add(frames.len() as u64, Ordering::AcqRel);
		frames
	}

	fn callback_block(
		consumer: &mut HeapCons<f32>,
		runtime: &AudioRuntime,
		frames: usize,
	) -> (Vec<[f32; 2]>, usize) {
		let mut output = Vec::with_capacity(frames);
		let mut underrun = 0_usize;
		for _ in 0..frames {
			let mut frame = [0.0_f32; 2];
			if consumer.pop_slice(&mut frame) < 2 {
				underrun += 1;
				output.push([0.0_f32; 2]);
			} else {
				output.push(frame);
			}
		}
		let played = (frames - underrun) as u64;
		runtime.shared.played_frames.fetch_add(played, Ordering::AcqRel);
		(output, underrun)
	}

	fn collect_signals(
		signals: &StdReceiver<AudioSignal>,
		started: &mut Vec<(u64, u64)>,
		ended: &mut bool,
	) {
		while let Ok(signal) = signals.try_recv() {
			match signal {
				AudioSignal::TrackStarted { queue_id, start_frame, .. } => {
					started.push((queue_id, start_frame));
				}
				AudioSignal::Ended { .. } => *ended = true,
				AudioSignal::TrackError { message, .. } => {
					panic!("unexpected audio error: {message}");
				}
				_ => {}
			}
		}
	}

	fn run_plan_to_end_at(
		plan: AudioPlan,
		capacity: usize,
		output_rate: u32,
	) -> (Vec<[f32; 2]>, Vec<(u64, u64)>) {
		let (mut runtime, signals, mut consumer) = setup_test_runtime(capacity, output_rate);
		let stop = Arc::new(AtomicBool::new(false));
		let ack = ack_flushes(&runtime.shared, stop.clone());
		runtime.handle_command(AudioCommand::Load(plan));
		let mut output = Vec::new();
		let mut started = Vec::new();
		let mut ended = false;
		for _ in 0..2_000 {
			runtime.service_playback();
			output.extend(drain(&mut consumer, &runtime));
			collect_signals(&signals, &mut started, &mut ended);
			if ended {
				break;
			}
			thread::sleep(Duration::from_millis(1));
		}
		stop.store(true, Ordering::Release);
		ack.join().unwrap();
		assert!(ended, "playback should end");
		(output, started)
	}

	fn run_plan_to_end(
		plan: AudioPlan,
		capacity: usize,
	) -> (Vec<[f32; 2]>, Vec<(u64, u64)>) {
		run_plan_to_end_at(plan, capacity, 48_000)
	}

	fn serve_audio_range(stream: &mut TcpStream, bytes: &[u8], delay: Duration) {
		let Ok(clone) = stream.try_clone() else {
			return;
		};
		let mut reader = BufReader::new(clone);
		let mut line = String::new();
		if reader.read_line(&mut line).unwrap_or(0) == 0 {
			return;
		}
		let mut parts = line.split_whitespace();
		let method = parts.next().unwrap_or("").to_string();
		let mut range = None;
		loop {
			line.clear();
			if reader.read_line(&mut line).unwrap_or(0) == 0 {
				break;
			}
			let trimmed = line.trim_end_matches(['\r', '\n']);
			if trimmed.is_empty() {
				break;
			}
			if let Some((name, value)) = trimmed.split_once(':') {
				if name.eq_ignore_ascii_case("range") {
					range = Some(value.trim().to_string());
				}
			}
		}
		if !delay.is_zero() {
			thread::sleep(delay);
		}
		if method == "HEAD" {
			let response = format!(
				"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nContent-Type: audio/mpeg\r\nConnection: close\r\n\r\n",
				bytes.len()
			);
			let _ = stream.write_all(response.as_bytes());
			return;
		}
		if method == "GET" {
			let (status, extra, body) = if let Some(spec) = range {
				let spec = spec.strip_prefix("bytes=").unwrap_or("");
				let (start, end) = spec.split_once('-').unwrap_or(("0", ""));
				let start = start.parse::<usize>().unwrap_or(0).min(bytes.len());
				let end = (
					end
					. parse::<usize>()
					. map(|value| value.min(bytes.len().saturating_sub(1)))
					. unwrap_or(bytes.len().saturating_sub(1))
				);
				let status = "206 Partial Content";
				let extra = format!(
					"Content-Range: bytes {start}-{end}/{}\r\n",
					bytes.len(),
				);
				(status, extra, &bytes[start..=end])
			} else {
				("200 OK", String::new(), bytes)
			};
			let response = format!(
				"HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nContent-Type: audio/mpeg\r\nConnection: close\r\n\r\n",
				body.len(),
			);
			let _ = stream.write_all(response.as_bytes());
			let _ = stream.write_all(body);
		}
	}

	fn spawn_audio_server(bytes: Vec<u8>, delay: Duration) -> String {
		let listener = TcpListener::bind("127.0.0.1:0").unwrap();
		let address = listener.local_addr().unwrap();
		thread::spawn(move || {
			for stream in listener.incoming() {
				let Ok(mut stream) = stream else {
					break;
				};
				let bytes = bytes.clone();
				thread::spawn(move || serve_audio_range(&mut stream, &bytes, delay));
			}
		});
		format!("http://{address}/track.mp3")
	}

	#[test]
	fn gapless_transitions_across_formats_and_sample_rates() {
		let directory = tempfile::tempdir().unwrap();
		let path_a = directory.path().join("a.wav");
		let path_b = directory.path().join("b.wav");
		let path_c = directory.path().join("c.wav");
		write_test_wav(&path_a, 44_100, &vec![0.25_f32; 4410], &vec![0.25_f32; 4410]);
		write_test_wav(&path_b, 48_000, &vec![-0.25_f32; 4800], &vec![-0.25_f32; 4800]);
		write_test_wav(&path_c, 96_000, &vec![0.5_f32; 4800], &vec![0.5_f32; 4800]);
		let plan = AudioPlan {
			session: 1,
			current: plan_item(11, &path_a),
			upcoming: vec![plan_item(22, &path_b), plan_item(33, &path_c)],
			cycle: false,
			start_ms: 0,
		};
		let (output, started) = run_plan_to_end(plan, 1_000_000);
		assert_eq!(started, vec![(11, 0), (22, 4800), (33, 9600)]);
		assert_eq!(output.len(), 12_000);
		for frame in &output[..4800] {
			assert!((frame[0] - 0.25).abs() < 0.001);
		}
		for frame in &output[4800..9600] {
			assert!((frame[0] + 0.25).abs() < 0.001);
		}
		for frame in &output[9600..12_000] {
			assert!((frame[0] - 0.5).abs() < 0.001);
		}
	}

	#[test]
	fn local_transition_uses_exact_frames_at_192khz() {
		let directory = tempfile::tempdir().unwrap();
		let path_a = directory.path().join("a.wav");
		let path_b = directory.path().join("b.wav");
		write_test_wav(&path_a, 48_000, &vec![0.25_f32; 480], &vec![0.25_f32; 480]);
		write_test_wav(&path_b, 48_000, &vec![-0.25_f32; 480], &vec![-0.25_f32; 480]);
		let plan = AudioPlan {
			session: 2,
			current: plan_item(1, &path_a),
			upcoming: vec![plan_item(2, &path_b)],
			cycle: false,
			start_ms: 0,
		};
		let (output, started) = run_plan_to_end_at(plan, 1_000_000, 192_000);
		assert_eq!(started, vec![(1, 0), (2, 1920)]);
		assert_eq!(output.len(), 3840);
		for frame in &output[..1920] {
			assert!((frame[0] - 0.25).abs() < 0.002);
		}
		for frame in &output[1920..] {
			assert!((frame[0] + 0.25).abs() < 0.002);
		}
	}

	#[test]
	fn updating_upcoming_without_restart_replaces_the_prepared_track() {
		let directory = tempfile::tempdir().unwrap();
		let path_a = directory.path().join("a.wav");
		let path_b = directory.path().join("b.wav");
		let path_c = directory.path().join("c.wav");
		write_test_wav(&path_a, 48_000, &vec![0.25_f32; 480], &vec![0.25_f32; 480]);
		write_test_wav(&path_b, 48_000, &vec![-0.25_f32; 480], &vec![-0.25_f32; 480]);
		write_test_wav(&path_c, 48_000, &vec![0.5_f32; 480], &vec![0.5_f32; 480]);
		let (mut runtime, signals, mut consumer) = setup_test_runtime(400, 48_000);
		let stop = Arc::new(AtomicBool::new(false));
		let ack = ack_flushes(&runtime.shared, stop.clone());
		let initial = AudioPlan {
			session: 7,
			current: plan_item(1, &path_a),
			upcoming: vec![plan_item(2, &path_b)],
			cycle: false,
			start_ms: 0,
		};
		runtime.handle_command(AudioCommand::Load(initial));
		for _ in 0..500 {
			runtime.service_playback();
			if (
				runtime.active.as_ref().is_some_and(|active| active.plan.queue_id == 1)
				&& runtime.prepared_next.is_some()
			) {
				break;
			}
			thread::sleep(Duration::from_millis(1));
		}
		assert_eq!(runtime.active.as_ref().map(|active| active.plan.queue_id), Some(1));
		assert_eq!(
			runtime.prepared_next.as_ref().map(|prepared| prepared.plan.queue_id),
			Some(2),
		);
		let updated = AudioPlan {
			session: 7,
			current: plan_item(1, &path_a),
			upcoming: vec![plan_item(3, &path_c)],
			cycle: false,
			start_ms: 0,
		};
		runtime.handle_command(AudioCommand::Load(updated));
		assert_eq!(
			runtime.prepared_next.as_ref().map(|prepared| prepared.plan.queue_id),
			None,
		);
		let mut output = drain(&mut consumer, &runtime);
		let mut started = Vec::new();
		let mut ended = false;
		for _ in 0..500 {
			runtime.service_playback();
			output.extend(drain(&mut consumer, &runtime));
			collect_signals(&signals, &mut started, &mut ended);
			if ended {
				break;
			}
			thread::sleep(Duration::from_millis(1));
		}
		stop.store(true, Ordering::Release);
		ack.join().unwrap();
		assert!(ended);
		assert_eq!(
			started.iter().map(|(queue_id, _)| *queue_id).collect::<Vec<_>>(),
			vec![1, 3],
		);
		assert_eq!(output.len(), 960);
		for frame in &output[480..] {
			assert!((frame[0] - 0.5).abs() < 0.001);
		}
	}

	#[test]
	fn compressed_tracks_transition_without_padding_gaps() {
		let directory = tempfile::tempdir().unwrap();
		let paths = [
			("a.mp3", include_bytes!("../../tests/fixtures/gapless_a.mp3").as_slice()),
			("b.mp3", include_bytes!("../../tests/fixtures/gapless_b.mp3").as_slice()),
			("a.ogg", include_bytes!("../../tests/fixtures/gapless_a.ogg").as_slice()),
			("b.ogg", include_bytes!("../../tests/fixtures/gapless_b.ogg").as_slice()),
		];
		let mut local_paths = Vec::new();
		for (name, bytes) in paths {
			let path = directory.path().join(name);
			std::fs::write(&path, bytes).unwrap();
			local_paths.push(path);
		}
		let plan = AudioPlan {
			session: 11,
			current: plan_item(1, &local_paths[0]),
			upcoming: vec![
				plan_item(2, &local_paths[1]),
				plan_item(3, &local_paths[2]),
				plan_item(4, &local_paths[3]),
			],
			cycle: false,
			start_ms: 0,
		};
		let (output, started) = run_plan_to_end(plan, 1_000_000);
		assert_eq!(started, vec![(1, 0), (2, 12_000), (3, 24_000), (4, 36_000)]);
		assert_eq!(output.len(), 48_000);
	}

	#[test]
	fn boundary_silence_is_trimmed_between_tracks() {
		let directory = tempfile::tempdir().unwrap();
		let path_a = directory.path().join("a.wav");
		let path_b = directory.path().join("b.wav");
		let mut samples_a = vec![0.0_f32; 3600];
		samples_a.extend(vec![0.25_f32; 240]);
		samples_a.extend(vec![0.0_f32; 7200]);
		let mut samples_b = vec![0.0_f32; 7200];
		samples_b.extend(vec![-0.25_f32; 240]);
		samples_b.extend(vec![0.0_f32; 3600]);
		write_test_wav(&path_a, 48_000, &samples_a, &samples_a);
		write_test_wav(&path_b, 48_000, &samples_b, &samples_b);
		let plan = AudioPlan {
			session: 12,
			current: plan_item(1, &path_a),
			upcoming: vec![plan_item(2, &path_b)],
			cycle: false,
			start_ms: 0,
		};
		let (output, started) = run_plan_to_end(plan, 1_000_000);
		assert_eq!(started, vec![(1, 0), (2, 240)]);
		assert_eq!(output.len(), 480);
		for frame in &output[..240] {
			assert!((frame[0] - 0.25).abs() < 0.001);
		}
		for frame in &output[240..] {
			assert!((frame[0] + 0.25).abs() < 0.001);
		}
	}

	#[test]
	fn cache_ready_switches_active_and_prepared_sources() {
		let directory = tempfile::tempdir().unwrap();
		let path_a = directory.path().join("a.wav");
		let path_b = directory.path().join("b.wav");
		write_test_wav(&path_a, 48_000, &vec![0.25_f32; 480], &vec![0.25_f32; 480]);
		write_test_wav(&path_b, 48_000, &vec![-0.25_f32; 480], &vec![-0.25_f32; 480]);
		let (mut runtime, _signals, _consumer) = setup_test_runtime(10_000, 48_000);
		let mut active_plan = plan_item(1, &path_a);
		let active_stream = TrackStream::open(&active_plan, 48_000, 0, &runtime.documents).unwrap();
		active_plan.source = StreamSource::WebDav {
			url: "http://cached/a.wav".to_string(),
			username: String::new(),
			password: String::new(),
		};
		runtime.active = Some(ActiveTrack::new(active_plan, active_stream, 1, 0));
		let mut next_plan = plan_item(2, &path_b);
		let next_stream = TrackStream::open(&next_plan, 48_000, 0, &runtime.documents).unwrap();
		next_plan.source = StreamSource::WebDav {
			url: "http://cached/b.wav".to_string(),
			username: String::new(),
			password: String::new(),
		};
		runtime.prepared_next = Some(PreparedTrack {
			plan: next_plan,
			stream: next_stream,
			start_ms: 0,
		});
		runtime.handle_command(AudioCommand::CacheReady {
			queue_id: 1,
			path: path_a.clone(),
		});
		assert_eq!(
			runtime.active.as_ref().unwrap().plan.source,
			StreamSource::Local { path: path_a.clone() },
		);
		assert!(matches!(
			runtime.prepared_next.as_ref().unwrap().plan.source,
			StreamSource::WebDav { .. }
		));
		runtime.handle_command(AudioCommand::CacheReady {
			queue_id: 2,
			path: path_b.clone(),
		});
		assert_eq!(
			runtime.prepared_next.as_ref().unwrap().plan.source,
			StreamSource::Local { path: path_b.clone() },
		);
	}

	#[test]
	fn plan_update_after_promotion_does_not_duplicate_active_track() {
		let directory = tempfile::tempdir().unwrap();
		let path_a = directory.path().join("a.wav");
		let path_b = directory.path().join("b.wav");
		let path_c = directory.path().join("c.wav");
		write_test_wav(&path_a, 48_000, &vec![0.25_f32; 480], &vec![0.25_f32; 480]);
		write_test_wav(&path_b, 48_000, &vec![-0.25_f32; 480], &vec![-0.25_f32; 480]);
		write_test_wav(&path_c, 48_000, &vec![0.5_f32; 480], &vec![0.5_f32; 480]);
		let (mut runtime, signals, mut consumer) = setup_test_runtime(1_000_000, 48_000);
		let stop = Arc::new(AtomicBool::new(false));
		let ack = ack_flushes(&runtime.shared, stop.clone());
		let plan = AudioPlan {
			session: 12,
			current: plan_item(1, &path_a),
			upcoming: vec![plan_item(2, &path_b), plan_item(3, &path_c)],
			cycle: false,
			start_ms: 0,
		};
		runtime.handle_command(AudioCommand::Load(plan));
		for _ in 0..500 {
			runtime.service_playback();
			if runtime.active.as_ref().is_some_and(|active| active.plan.queue_id == 2) {
				break;
			}
			thread::sleep(Duration::from_millis(1));
		}
		assert_eq!(runtime.active.as_ref().map(|active| active.plan.queue_id), Some(2));
		let stale = AudioPlan {
			session: 12,
			current: plan_item(1, &path_a),
			upcoming: vec![plan_item(2, &path_b), plan_item(3, &path_c)],
			cycle: false,
			start_ms: 0,
		};
		runtime.handle_command(AudioCommand::Load(stale));
		let mut output = Vec::new();
		let mut started = Vec::new();
		let mut ended = false;
		for _ in 0..500 {
			runtime.service_playback();
			output.extend(drain(&mut consumer, &runtime));
			collect_signals(&signals, &mut started, &mut ended);
			if ended {
				break;
			}
			thread::sleep(Duration::from_millis(1));
		}
		stop.store(true, Ordering::Release);
		ack.join().unwrap();
		assert!(ended);
		assert_eq!(
			started.iter().map(|(queue_id, _)| *queue_id).collect::<Vec<_>>(),
			vec![1, 2, 3],
		);
		assert_eq!(output.len(), 1440);
	}

	#[test]
	fn webdav_mp3_cache_ready_keeps_gapless_transition() {
		let bytes = include_bytes!("../../tests/fixtures/large_gapless.mp3").to_vec();
		let url = spawn_audio_server(bytes.clone(), Duration::ZERO);
		let directory = tempfile::tempdir().unwrap();
		let cached = directory.path().join("cached.mp3");
		std::fs::write(&cached, &bytes).unwrap();
		let make_item = |queue_id: u64, source: StreamSource| PlanItem {
			queue_id,
			track: Track::local(Path::new("track.mp3")),
			source,
			duration_ms: None,
			gain: 1.0,
		};
		let local_source = || StreamSource::Local { path: cached.clone() };
		let webdav_source = || StreamSource::WebDav {
			url: url.clone(),
			username: String::new(),
			password: String::new(),
		};
		let run = |cache_step: Option<usize>| {
			let (mut runtime, signals, mut consumer) = setup_test_runtime(96_000, 48_000);
			let stop = Arc::new(AtomicBool::new(false));
			let ack = ack_flushes(&runtime.shared, stop.clone());
			let plan = AudioPlan {
				session: 20,
				current: make_item(1, webdav_source()),
				upcoming: vec![make_item(2, webdav_source())],
				cycle: false,
				start_ms: 0,
			};
			runtime.handle_command(AudioCommand::Load(plan));
			let mut output = Vec::new();
			let mut started = Vec::new();
			let mut ended = false;
			for step in 0..200 {
				runtime.service_playback();
				if cache_step == Some(step) {
					runtime.handle_command(AudioCommand::CacheReady {
						queue_id: 1,
						path: cached.clone(),
					});
					runtime.handle_command(AudioCommand::CacheReady {
						queue_id: 2,
						path: cached.clone(),
					});
					runtime.handle_command(AudioCommand::Load(AudioPlan {
						session: 20,
						current: make_item(1, local_source()),
						upcoming: vec![make_item(2, local_source())],
						cycle: false,
						start_ms: 0,
					}));
				}
				output.extend(drain(&mut consumer, &runtime));
				collect_signals(&signals, &mut started, &mut ended);
				if ended {
					break;
				}
				thread::sleep(Duration::from_millis(1));
			}
			stop.store(true, Ordering::Release);
			ack.join().unwrap();
			(output, started)
		};
		let (baseline, baseline_started) = run(None);
		for cache_step in [Some(2), Some(5)] {
			let (actual, started) = run(cache_step);
			assert_eq!(started, baseline_started);
			assert_eq!(started, vec![(1, 0), (2, 384_000)]);
			assert_eq!(actual.len(), baseline.len());
			assert_eq!(actual, baseline);
		}
	}

	#[test]
	fn seek_near_end_preserves_prefetched_transition() {
		let bytes = include_bytes!("../../tests/fixtures/large_gapless.mp3").to_vec();
		let fast_url = spawn_audio_server(bytes.clone(), Duration::ZERO);
		let directory = tempfile::tempdir().unwrap();
		let cached = directory.path().join("cached.mp3");
		std::fs::write(&cached, &bytes).unwrap();
		let make_item = |queue_id: u64, source: StreamSource| PlanItem {
			queue_id,
			track: Track::local(Path::new("track.mp3")),
			source,
			duration_ms: None,
			gain: 1.0,
		};
		let local_source = || StreamSource::Local { path: cached.clone() };
		let webdav_source = || StreamSource::WebDav {
			url: fast_url.clone(),
			username: String::new(),
			password: String::new(),
		};
		let baseline_plan = AudioPlan {
			session: 40,
			current: make_item(1, local_source()),
			upcoming: vec![make_item(2, local_source())],
			cycle: false,
			start_ms: 7_800,
		};
		let (baseline_output, baseline_started) = run_plan_to_end(baseline_plan, 96_000);
		assert_eq!(baseline_started.len(), 2);
		let tail_frames = baseline_started[1].1 - baseline_started[0].1;

		let (mut runtime, signals, mut consumer) = setup_test_runtime(96_000, 48_000);
		let stop = Arc::new(AtomicBool::new(false));
		let ack = ack_flushes(&runtime.shared, stop.clone());
		let initial_plan = AudioPlan {
			session: 39,
			current: make_item(1, webdav_source()),
			upcoming: vec![make_item(2, webdav_source())],
			cycle: false,
			start_ms: 0,
		};
		runtime.handle_command(AudioCommand::Load(initial_plan));
		for _ in 0..500 {
			runtime.service_playback();
			if runtime.active.is_some() {
				break;
			}
			thread::sleep(Duration::from_millis(1));
		}
		assert!(runtime.active.is_some());
		while signals.try_recv().is_ok() {}
		let seek_plan = AudioPlan {
			session: 41,
			current: make_item(1, webdav_source()),
			upcoming: vec![make_item(2, webdav_source())],
			cycle: false,
			start_ms: 7_800,
		};
		runtime.handle_command(AudioCommand::Load(seek_plan));
		consumer.clear();
		let seek_start_frame = runtime.produced_frames;
		let mut output = Vec::new();
		let mut started = Vec::new();
		let mut ended = false;
		for _ in 0..500 {
			runtime.service_playback();
			output.extend(drain(&mut consumer, &runtime));
			collect_signals(&signals, &mut started, &mut ended);
			if ended {
				break;
			}
			thread::sleep(Duration::from_millis(1));
		}
		stop.store(true, Ordering::Release);
		ack.join().unwrap();
		assert!(ended);
		assert_eq!(output, baseline_output);
		assert_eq!(started.len(), 2);
		assert_eq!(started[0], (1, seek_start_frame));
		assert_eq!(started[1], (2, seek_start_frame + tail_frames));
	}

	#[test]
	fn seek_near_end_paced_callback_has_no_gap() {
		let bytes = include_bytes!("../../tests/fixtures/large_gapless.mp3").to_vec();
		let fast_url = spawn_audio_server(bytes.clone(), Duration::ZERO);
		let slow_url = spawn_audio_server(bytes.clone(), Duration::from_millis(1_100));
		let directory = tempfile::tempdir().unwrap();
		let cached = directory.path().join("cached.mp3");
		std::fs::write(&cached, &bytes).unwrap();
		let make_item = |queue_id: u64, source: StreamSource| PlanItem {
			queue_id,
			track: Track::local(Path::new("track.mp3")),
			source,
			duration_ms: None,
			gain: 1.0,
		};
		let local_source = || StreamSource::Local { path: cached.clone() };
		let fast_source = || StreamSource::WebDav {
			url: fast_url.clone(),
			username: String::new(),
			password: String::new(),
		};
		let slow_source = || StreamSource::WebDav {
			url: slow_url.clone(),
			username: String::new(),
			password: String::new(),
		};
		let baseline_plan = AudioPlan {
			session: 80,
			current: make_item(1, local_source()),
			upcoming: vec![make_item(2, local_source())],
			cycle: false,
			start_ms: 6_000,
		};
		let (baseline_output, baseline_started) = run_plan_to_end(baseline_plan, 96_000);
		assert_eq!(baseline_started.len(), 2);
		let tail_frames = (baseline_started[1].1 - baseline_started[0].1) as usize;
		let check_frames = tail_frames + 24_000;
		assert!(baseline_output.len() >= check_frames);

		let (mut runtime, signals, mut consumer) = setup_test_runtime(96_000, 48_000);
		let stop = Arc::new(AtomicBool::new(false));
		let ack = ack_flushes(&runtime.shared, stop.clone());
		let initial_plan = AudioPlan {
			session: 81,
			current: make_item(1, fast_source()),
			upcoming: vec![make_item(2, slow_source())],
			cycle: false,
			start_ms: 0,
		};
		runtime.handle_command(AudioCommand::Load(initial_plan));
		for _ in 0..500 {
			runtime.service_playback();
			if runtime.active.is_some() {
				break;
			}
			thread::sleep(Duration::from_millis(1));
		}
		assert!(runtime.active.is_some());
		assert!(runtime.pending_next.is_some());
		while signals.try_recv().is_ok() {}
		let seek_plan = AudioPlan {
			session: 82,
			current: make_item(1, fast_source()),
			upcoming: vec![make_item(2, slow_source())],
			cycle: false,
			start_ms: 6_000,
		};
		let seek_started = Instant::now();
		let deadline = seek_started + Duration::from_secs(30);
		runtime.handle_command(AudioCommand::Load(seek_plan));
		consumer.clear();
		assert!(runtime.priming);
		assert!(runtime.wait_for_next);
		let seek_start_frame = runtime.produced_frames;
		let mut collected = Vec::with_capacity(check_frames);
		let mut started = Vec::new();
		let mut ended = false;
		let mut underrun_blocks = 0_usize;
		let mut heard_audio = false;
		while collected.len() < check_frames && Instant::now() < deadline {
			runtime.service_playback();
			let (block, underrun) = callback_block(&mut consumer, &runtime, 480);
			collect_signals(&signals, &mut started, &mut ended);
			let real_frames = 480 - underrun;
			if !heard_audio {
				if real_frames == 0 {
					thread::sleep(Duration::from_millis(10));
					continue;
				}
				heard_audio = true;
			}
			let gap_before_end = (
				underrun > 0 && collected.len() + real_frames < check_frames
			);
			if gap_before_end {
				underrun_blocks += 1;
			}
			let take = real_frames.min(check_frames - collected.len());
			collected.extend_from_slice(&block[..take]);
			if collected.len() >= check_frames {
				break;
			}
			thread::sleep(Duration::from_millis(10));
		}
		stop.store(true, Ordering::Release);
		ack.join().unwrap();
		runtime.service_playback();
		collect_signals(&signals, &mut started, &mut ended);

		assert!(heard_audio, "audio should start after prefetch finishes");
		assert_eq!(
			collected.len(),
			check_frames,
			"paced callback did not finish within the test deadline",
		);
		assert_eq!(underrun_blocks, 0, "callback underrun inside the transition");
		assert_eq!(collected.as_slice(), &baseline_output[..check_frames]);
		assert_eq!(started.len(), 2);
		assert_eq!(started[0], (1, seek_start_frame));
		assert_eq!(started[1], (2, seek_start_frame + tail_frames as u64));
	}

	#[test]
	fn reconcile_pending_webdav_source_to_local_cache() {
		let bytes = include_bytes!("../../tests/fixtures/large_gapless.mp3").to_vec();
		let url = spawn_audio_server(bytes, Duration::ZERO);
		let directory = tempfile::tempdir().unwrap();
		let path = directory.path().join("track.mp3");
		std::fs::write(&path, include_bytes!("../../tests/fixtures/large_gapless.mp3")).unwrap();
		let (mut runtime, _signals, _consumer) = setup_test_runtime(10_000, 48_000);
		let mut desired = plan_item(2, &path);
		desired.source = StreamSource::Local { path: path.clone() };
		runtime.upcoming.push_back(desired);
		let mut opened = plan_item(2, &path);
		opened.source = StreamSource::WebDav {
			url,
			username: String::new(),
			password: String::new(),
		};
		let stream = TrackStream::open(&opened, 48_000, 0, &runtime.documents).unwrap();
		let (result_tx, result_rx) = std_channel();
		result_tx.send(Ok(stream)).unwrap();
		runtime.pending_next = Some(PrepJob {
			plan: opened,
			start_ms: 0,
			result: result_rx,
		});
		runtime.poll_pending_next();
		assert_eq!(
			runtime.prepared_next.as_ref().unwrap().plan.source,
			StreamSource::Local { path: path.clone() },
		);
	}

	#[test]
	fn prefetch_open_runs_off_service_thread() {
		let bytes = include_bytes!("../../tests/fixtures/large_gapless.mp3").to_vec();
		let url = spawn_audio_server(bytes.clone(), Duration::from_millis(500));
		let directory = tempfile::tempdir().unwrap();
		let local_path = directory.path().join("track.mp3");
		std::fs::write(&local_path, &bytes).unwrap();
		let (mut runtime, _signals, mut consumer) = setup_test_runtime(96_000, 48_000);
		let stop = Arc::new(AtomicBool::new(false));
		let ack = ack_flushes(&runtime.shared, stop.clone());
		let plan = AudioPlan {
			session: 50,
			current: plan_item(1, &local_path),
			upcoming: vec![PlanItem {
				queue_id: 2,
				track: Track::local(Path::new("track.mp3")),
				source: StreamSource::WebDav {
					url,
					username: String::new(),
					password: String::new(),
				},
				duration_ms: None,
				gain: 1.0,
			}],
			cycle: false,
			start_ms: 0,
		};
		let load_started = Instant::now();
		runtime.handle_command(AudioCommand::Load(plan));
		let load_elapsed = load_started.elapsed();
		assert!(
			load_elapsed < Duration::from_millis(250),
			"loading blocked on prefetch: {load_elapsed:?}",
		);
		for _ in 0..500 {
			let service_started = Instant::now();
			runtime.service_playback();
			let service_elapsed = service_started.elapsed();
			assert!(
				service_elapsed < Duration::from_millis(250),
				"service playback blocked on prefetch: {service_elapsed:?}",
			);
			if runtime.active.is_some() {
				break;
			}
			thread::sleep(Duration::from_millis(1));
		}
		assert!(runtime.active.is_some(), "local current track should start");
		assert!(runtime.pending_next.is_some(), "slow next track should still be preparing");
		let served = drain(&mut consumer, &runtime);
		assert_eq!(served.len(), 48_000);
		stop.store(true, Ordering::Release);
		ack.join().unwrap();
	}

	#[test]
	fn repeat_all_loops_without_a_gap() {
		let directory = tempfile::tempdir().unwrap();
		let path_a = directory.path().join("a.wav");
		let path_b = directory.path().join("b.wav");
		write_test_wav(&path_a, 48_000, &vec![0.25_f32; 240], &vec![0.25_f32; 240]);
		write_test_wav(&path_b, 48_000, &vec![-0.25_f32; 240], &vec![-0.25_f32; 240]);
		let (mut runtime, signals, mut consumer) = setup_test_runtime(200_000, 48_000);
		let stop = Arc::new(AtomicBool::new(false));
		let ack = ack_flushes(&runtime.shared, stop.clone());
		let plan = AudioPlan {
			session: 3,
			current: plan_item(1, &path_a),
			upcoming: vec![plan_item(2, &path_b), plan_item(1, &path_a)],
			cycle: true,
			start_ms: 0,
		};
		runtime.handle_command(AudioCommand::Load(plan));
		for _ in 0..200 {
			runtime.service_playback();
			drain(&mut consumer, &runtime);
			thread::sleep(Duration::from_millis(1));
		}
		stop.store(true, Ordering::Release);
		ack.join().unwrap();
		let mut started = Vec::new();
		while let Ok(signal) = signals.try_recv() {
			if let AudioSignal::TrackStarted { queue_id, start_frame, .. } = signal {
				started.push((queue_id, start_frame));
			}
		}
		assert!(started.len() >= 4, "started events: {started:?}");
		assert_eq!(started[0], (1, 0));
		assert_eq!(started[1], (2, 240));
		assert_eq!(started[2], (1, 480));
		assert_eq!(started[3], (2, 720));
	}

	#[test]
	fn seek_into_trailing_silence_starts_next_track_without_gap() {
		let directory = tempfile::tempdir().unwrap();
		let path_a = directory.path().join("a.wav");
		let path_b = directory.path().join("b.wav");
		let mut samples_a = vec![0.25_f32; 240];
		samples_a.extend(vec![0.0_f32; 7200]);
		let mut samples_b = vec![0.0_f32; 7200];
		samples_b.extend(vec![-0.25_f32; 240]);
		write_test_wav(&path_a, 48_000, &samples_a, &samples_a);
		write_test_wav(&path_b, 48_000, &samples_b, &samples_b);
		let (mut runtime, signals, mut consumer) = setup_test_runtime(96_000, 48_000);
		let stop = Arc::new(AtomicBool::new(false));
		let ack = ack_flushes(&runtime.shared, stop.clone());
		let initial_plan = AudioPlan {
			session: 21,
			current: plan_item(1, &path_a),
			upcoming: vec![plan_item(2, &path_b)],
			cycle: false,
			start_ms: 0,
		};
		runtime.handle_command(AudioCommand::Load(initial_plan));
		for _ in 0..500 {
			runtime.service_playback();
			if runtime.active.is_some() {
				break;
			}
			thread::sleep(Duration::from_millis(1));
		}
		while signals.try_recv().is_ok() {}
		let seek_plan = AudioPlan {
			session: 22,
			current: plan_item(1, &path_a),
			upcoming: vec![plan_item(2, &path_b)],
			cycle: false,
			start_ms: 100,
		};
		runtime.handle_command(AudioCommand::Load(seek_plan));
		consumer.clear();
		let mut output = drain(&mut consumer, &runtime);
		let mut started = Vec::new();
		let mut ended = false;
		for _ in 0..500 {
			runtime.service_playback();
			output.extend(drain(&mut consumer, &runtime));
			collect_signals(&signals, &mut started, &mut ended);
			if ended {
				break;
			}
			thread::sleep(Duration::from_millis(1));
		}
		stop.store(true, Ordering::Release);
		ack.join().unwrap();
		assert!(ended);
		assert_eq!(output.len(), 240);
		for frame in &output {
			assert!((frame[0] + 0.25).abs() < 0.001);
		}
		assert_eq!(started.len(), 2);
		assert_eq!(started[1].0, 2);
		assert_eq!(started[0].1, started[1].1);
	}

	#[test]
	fn missing_active_file_reports_an_error_instead_of_panicking() {
		let (mut runtime, signals, _consumer) = setup_test_runtime(10_000, 48_000);
		let stop = Arc::new(AtomicBool::new(false));
		let ack = ack_flushes(&runtime.shared, stop.clone());
		let plan = AudioPlan {
			session: 9,
			current: plan_item(5, &std::path::PathBuf::from("Z:/missing/legato-file.wav")),
			upcoming: Vec::new(),
			cycle: false,
			start_ms: 0,
		};
		runtime.handle_command(AudioCommand::Load(plan));
		let deadline = Instant::now() + Duration::from_secs(1);
		let mut error = None;
		while Instant::now() < deadline {
			runtime.service_playback();
			if let Ok(signal) = signals.try_recv() {
				if let AudioSignal::TrackError { session, queue_id, active, message } = signal {
					error = Some((session, queue_id, active, message));
					break;
				}
			}
			thread::sleep(Duration::from_millis(1));
		}
		stop.store(true, Ordering::Release);
		ack.join().unwrap();
		let (session, queue_id, active, _) = error.expect("expected track error");
		assert_eq!(session, 9);
		assert_eq!(queue_id, 5);
		assert!(active);
	}

	#[test]
	fn output_mixer_applies_gain_events_at_exact_frames() {
		let shared = SharedControl::new();
		let ring = HeapRb::<GainEvent>::new(16);
		let (mut producer, consumer) = ring.split();
		producer
		. try_push(GainEvent { frame: 0, gain: 2.0, ramp_frames: 0 })
		. unwrap();
		producer
		. try_push(GainEvent { frame: 3, gain: 0.5, ramp_frames: 0 })
		. unwrap();
		producer
		. try_push(GainEvent { frame: 5, gain: 1.5, ramp_frames: 0 })
		. unwrap();
		let mut mixer = OutputMixer::new(consumer);
		mixer.begin_block(&shared, 0);
		let gains: Vec<f32> = (0..7).map(|frame| mixer.gain_at(frame)).collect();
		assert_eq!(gains, vec![2.0, 2.0, 2.0, 0.5, 0.5, 1.5, 1.5]);
	}

	#[test]
	fn output_mixer_ramps_gains_in_db_with_a_geometric_midpoint() {
		let shared = SharedControl::new();
		let ring = HeapRb::<GainEvent>::new(16);
		let (mut producer, consumer) = ring.split();
		producer
		. try_push(GainEvent { frame: 0, gain: 1.0, ramp_frames: 0 })
		. unwrap();
		producer
		. try_push(GainEvent { frame: 10, gain: 2.0, ramp_frames: 8 })
		. unwrap();
		producer
		. try_push(GainEvent { frame: 18, gain: 4.0, ramp_frames: 8 })
		. unwrap();
		let mut mixer = OutputMixer::new(consumer);
		mixer.begin_block(&shared, 0);
		assert!((mixer.gain_at(0) - 1.0).abs() < 1.0e-6);
		assert!((mixer.gain_at(9) - 1.0).abs() < 1.0e-6);
		assert!((mixer.gain_at(10) - 1.0).abs() < 1.0e-6);
		assert!((mixer.gain_at(14) - 2.0_f32.sqrt()).abs() < 1.0e-5);
		assert!((mixer.gain_at(18) - 2.0).abs() < 1.0e-5);
		assert!((mixer.gain_at(22) - 8.0_f32.sqrt()).abs() < 1.0e-5);
		assert!((mixer.gain_at(26) - 4.0).abs() < 1.0e-5);
		assert!((mixer.gain_at(27) - 4.0).abs() < 1.0e-6);
	}

	#[test]
	fn runtime_bridges_normalized_gains_across_a_track_boundary() {
		let directory = tempfile::tempdir().unwrap();
		let path_a = directory.path().join("a.wav");
		let path_b = directory.path().join("b.wav");
		let frames = 192_000_usize;
		write_test_wav(&path_a, 48_000, &vec![0.25_f32; frames], &vec![0.25_f32; frames]);
		write_test_wav(&path_b, 48_000, &vec![0.25_f32; frames], &vec![0.25_f32; frames]);
		let (mut runtime, _signals, mut consumer, gain_consumer) = (
			setup_test_runtime_with_gain(288_000, 48_000)
		);
		let stop = Arc::new(AtomicBool::new(false));
		let ack = ack_flushes(&runtime.shared, stop.clone());
		let mut first = plan_item(1, &path_a);
		first.gain = 0.5;
		let mut second = plan_item(2, &path_b);
		second.gain = 1.0;
		let plan = AudioPlan {
			session: 41,
			current: first,
			upcoming: vec![second],
			cycle: false,
			start_ms: 0,
		};
		runtime.handle_command(AudioCommand::Load(plan));
		for _ in 0..500 {
			runtime.service_playback();
			if runtime.active.is_some() && runtime.prepared_next.is_some() {
				break;
			}
			thread::sleep(Duration::from_millis(1));
		}
		assert!(runtime.active.is_some());
		assert!(runtime.prepared_next.is_some());
		let total = frames * 2;
		let mut mixer = OutputMixer::new(gain_consumer);
		let mut output = Vec::with_capacity(total);
		let mut played = 0_u64;
		for _ in 0..2_000 {
			if output.len() >= total {
				break;
			}
			runtime.service_playback();
			mixer.begin_block(&runtime.shared, played);
			let mut popped = 0_usize;
			for _ in 0..480 {
				if output.len() >= total {
					break;
				}
				let mut frame = [0.0_f32; 2];
				if consumer.pop_slice(&mut frame) < 2 {
					break;
				}
				let gain = mixer.gain_at(played);
				output.push([frame[0] * gain, frame[1] * gain]);
				played += 1;
				popped += 1;
			}
			runtime.shared.played_frames.fetch_add(popped as u64, Ordering::AcqRel);
			if popped == 0 {
				thread::sleep(Duration::from_millis(1));
			}
		}
		stop.store(true, Ordering::Release);
		ack.join().unwrap();
		assert_eq!(output.len(), total);
		let midpoint = 0.5_f32.sqrt();
		let sample = |index: usize| output[index][0];
		assert!((sample(0) - 0.125).abs() < 0.001);
		assert!((sample(95_999) - 0.125).abs() < 0.001);
		assert!((sample(96_000) - 0.125).abs() < 0.001);
		let half_out = 0.25 * (0.5 * midpoint).sqrt();
		assert!((sample(144_000) - half_out).abs() < 0.002);
		assert!((sample(192_000) - 0.25 * midpoint).abs() < 0.002);
		let half_in = 0.25 * midpoint.sqrt();
		assert!((sample(240_000) - half_in).abs() < 0.002);
		assert!((sample(288_000) - 0.25).abs() < 0.001);
		assert!((sample(383_999) - 0.25).abs() < 0.001);
	}

	#[test]
	fn output_mixer_override_compensates_volume_once_and_ends_at_until() {
		let shared = SharedControl::new();
		shared.set_volume(0.8);
		let ring = HeapRb::<GainEvent>::new(16);
		let (mut producer, consumer) = ring.split();
		producer
		. try_push(GainEvent { frame: 0, gain: 1.5, ramp_frames: 0 })
		. unwrap();
		producer
		. try_push(GainEvent { frame: 10, gain: 1.0, ramp_frames: 0 })
		. unwrap();
		let mut mixer = OutputMixer::new(consumer);
		mixer.begin_block(&shared, 0);
		assert_eq!(mixer.gain_at(0), 1.5);
		let generation = shared.schedule_gain_override(5, 10, 3.0, 0.5);
		mixer.begin_block(&shared, 5);
		assert!((shared.volume() - 0.4).abs() < 1.0e-6);
		assert_eq!(mixer.gain_at(5), 3.0);
		assert_eq!(mixer.gain_at(9), 3.0);
		assert_eq!(shared.gain_override_applied_generation(), generation);
		mixer.begin_block(&shared, 10);
		assert!((shared.volume() - 0.4).abs() < 1.0e-6);
		assert_eq!(mixer.gain_at(10), 1.0);
		assert_eq!(mixer.gain_at(12), 1.0);
	}

	#[test]
	fn output_mixer_volume_compensation_clamps_at_full_volume() {
		let shared = SharedControl::new();
		shared.set_volume(0.9);
		let ring = HeapRb::<GainEvent>::new(8);
		let (_producer, consumer) = ring.split();
		let mut mixer = OutputMixer::new(consumer);
		shared.schedule_gain_override(0, 4, 0.5, 2.0);
		mixer.begin_block(&shared, 0);
		assert_eq!(shared.volume(), 1.0);
		assert_eq!(mixer.gain_at(0), 0.5);
	}

	#[test]
	fn apply_track_gain_schedules_override_and_emits_applied_volume() {
		let directory = tempfile::tempdir().unwrap();
		let path = directory.path().join("long.wav");
		let frames = 48_000_usize;
		write_test_wav(&path, 48_000, &vec![0.25_f32; frames], &vec![0.25_f32; frames]);
		let (mut runtime, signals, mut consumer, _gain_consumer) = (
			setup_test_runtime_with_gain(10_000, 48_000)
		);
		let stop = Arc::new(AtomicBool::new(false));
		let ack = ack_flushes(&runtime.shared, stop.clone());
		let plan = AudioPlan {
			session: 3,
			current: plan_item(7, &path),
			upcoming: Vec::new(),
			cycle: false,
			start_ms: 0,
		};
		runtime.handle_command(AudioCommand::Load(plan));
		for _ in 0..500 {
			runtime.service_playback();
			if runtime.active.is_some() {
				break;
			}
			thread::sleep(Duration::from_millis(1));
		}
		assert!(runtime.active.is_some());
		let _ = callback_block(&mut consumer, &runtime, 480);
		runtime.handle_command(AudioCommand::ApplyTrackGain { queue_id: 7, gain: 2.0 });
		assert_eq!(runtime.ring_tracks[0].gain, 2.0);
		assert_eq!(runtime.shared.gain_override_from(), 480);
		assert_eq!(runtime.shared.gain_override_gain(), 2.0);
		assert!((runtime.shared.gain_override_ratio() - 0.5).abs() < 1.0e-6);
		assert_eq!(runtime.shared.gain_override_until(), NO_GAIN_OVERRIDE_FRAME);
		let generation = runtime.pending_override.as_ref().expect("pending override").generation;
		runtime.shared.compensate_volume(0.5);
		runtime.shared.mark_gain_override_applied(generation);
		runtime.service_playback();
		let mut applied_volume = None;
		while let Ok(signal) = signals.try_recv() {
			if let AudioSignal::TrackGainApplied { session, volume } = signal {
				assert_eq!(session, 3);
				applied_volume = Some(volume);
			}
		}
		assert!((applied_volume.expect("gain applied signal") - 0.4).abs() < 1.0e-5);
		assert!(runtime.pending_override.is_none());
		let mut guard = 0;
		while runtime.shared.gain_override_until() == NO_GAIN_OVERRIDE_FRAME && guard < 500 {
			let _ = callback_block(&mut consumer, &runtime, 480);
			runtime.service_playback();
			guard += 1;
		}
		assert_eq!(runtime.shared.gain_override_until(), runtime.produced_frames);
		stop.store(true, Ordering::Release);
		ack.join().unwrap();
	}

	#[test]
	fn short_boundary_silence_padding_is_trimmed_between_tracks() {
		let directory = tempfile::tempdir().unwrap();
		let path_a = directory.path().join("a.wav");
		let path_b = directory.path().join("b.wav");
		let mut samples_a = vec![0.25_f32; 240];
		samples_a.extend(vec![0.0005_f32; 144]);
		let mut samples_b = vec![0.0005_f32; 144];
		samples_b.extend(vec![-0.25_f32; 240]);
		write_test_wav(&path_a, 48_000, &samples_a, &samples_a);
		write_test_wav(&path_b, 48_000, &samples_b, &samples_b);
		let plan = AudioPlan {
			session: 13,
			current: plan_item(1, &path_a),
			upcoming: vec![plan_item(2, &path_b)],
			cycle: false,
			start_ms: 0,
		};
		let (output, started) = run_plan_to_end(plan, 1_000_000);
		assert_eq!(started, vec![(1, 0), (2, 240)]);
		assert_eq!(output.len(), 480);
		for frame in &output[..240] {
			assert!((frame[0] - 0.25).abs() < 0.001);
		}
		for frame in &output[240..] {
			assert!((frame[0] + 0.25).abs() < 0.001);
		}
	}

	#[test]
	fn diagnostics_log_records_startup_and_commands() {
		let directory = tempfile::tempdir().unwrap();
		let path = directory.path().join("audio-diagnostics.log");
		let (signal_tx, _signal_rx) = std_channel();
		let sink: AudioSignalSink = Arc::new(move |signal| {
			let _ = signal_tx.send(signal);
		});
		let mut runtime = AudioRuntime::new(
			sink,
			Arc::new(SharedControl::new()),
			Arc::new(crate::documents::UnsupportedDocumentProvider),
			Some(path.clone()),
		);
		runtime.handle_command(AudioCommand::Stop);
		let content = std::fs::read_to_string(&path).unwrap();
		assert!(content.contains("audio diagnostics started"));
		assert!(content.contains("Stop"));
	}

	#[test]
	fn buffered_output_config_requests_fixed_windows_headroom() {
		let config = StreamConfig {
			channels: 2,
			sample_rate: cpal::SampleRate(48_000),
			buffer_size: BufferSize::Default,
		};
		let buffered = buffered_output_config(&config, WINDOWS_OUTPUT_BUFFER_MS);
		assert_eq!(buffered.channels, 2);
		assert_eq!(buffered.sample_rate, config.sample_rate);
		assert!(matches!(
			buffered.buffer_size,
			BufferSize::Fixed(2880)
		));
	}

	#[test]
	fn paced_callback_crosses_multiple_track_boundaries_without_a_gap() {
		let directory = tempfile::tempdir().unwrap();
		let path_a = directory.path().join("a.wav");
		let path_b = directory.path().join("b.wav");
		let path_c = directory.path().join("c.wav");
		let frames = 9_600_usize;
		write_test_wav(&path_a, 48_000, &vec![0.25_f32; frames], &vec![0.25_f32; frames]);
		write_test_wav(&path_b, 48_000, &vec![-0.25_f32; frames], &vec![-0.25_f32; frames]);
		write_test_wav(&path_c, 48_000, &vec![0.5_f32; frames], &vec![0.5_f32; frames]);
		let (mut runtime, _signals, mut consumer) = setup_test_runtime(96_000, 48_000);
		let stop = Arc::new(AtomicBool::new(false));
		let ack = ack_flushes(&runtime.shared, stop.clone());
		let plan = AudioPlan {
			session: 12,
			current: plan_item(1, &path_a),
			upcoming: vec![plan_item(2, &path_b), plan_item(3, &path_c)],
			cycle: false,
			start_ms: 0,
		};
		runtime.handle_command(AudioCommand::Load(plan));
		for _ in 0..500 {
			runtime.service_playback();
			if runtime.active.is_some() {
				break;
			}
			thread::sleep(Duration::from_millis(1));
		}
		assert!(runtime.active.is_some());
		let mut output = Vec::with_capacity(frames * 3);
		let mut underrun_blocks = 0_usize;
		let mut blocks = 0_usize;
		while output.len() < frames * 3 && blocks < 300 {
			runtime.service_playback();
			let (block, underrun) = callback_block(&mut consumer, &runtime, 480);
			if underrun > 0 {
				underrun_blocks += 1;
			}
			let remaining = frames * 3 - output.len();
			output.extend_from_slice(&block[..remaining.min(block.len())]);
			blocks += 1;
			thread::sleep(Duration::from_millis(10));
		}
		stop.store(true, Ordering::Release);
		ack.join().unwrap();
		assert_eq!(output.len(), frames * 3);
		assert_eq!(underrun_blocks, 0, "paced callback underran across track boundaries");
		for frame in &output[..frames] {
			assert!((frame[0] - 0.25).abs() < 0.001);
		}
		for frame in &output[frames..frames * 2] {
			assert!((frame[0] + 0.25).abs() < 0.001);
		}
		for frame in &output[frames * 2..] {
			assert!((frame[0] - 0.5).abs() < 0.001);
		}
	}
}
