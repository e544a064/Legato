use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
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

use super::decoder::{MediaInput, TrackDecoder};
use super::resampler::CubicResampler;
use super::{
	AudioCommand,
	AudioHandle,
	AudioPlan,
	AudioSignal,
	AudioSignalSink,
	PlanItem,
	SharedControl,
	StreamSource,
};

const DECODE_TARGET_FRAMES: usize = 4096;
const SERVICE_INTERVAL: Duration = Duration::from_millis(4);
const FLUSH_TIMEOUT: Duration = Duration::from_millis(500);

pub(crate) fn spawn_audio_thread(
	sink: AudioSignalSink,
	initial_device: Option<String>,
) -> AudioHandle {
	let shared = Arc::new(SharedControl::new());
	let (command_tx, command_rx) = channel();
	let thread_shared = shared.clone();
	let spawn_result = (
		thread::Builder::new()
		. name("legato-audio".to_string())
		. spawn(move || {
			let runtime = AudioRuntime::new(sink, thread_shared);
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

struct TrackStream {
	decoder: TrackDecoder,
	resampler: Option<CubicResampler>,
	pending: VecDeque<[f32; 2]>,
	decoded: Vec<[f32; 2]>,
	converted: Vec<[f32; 2]>,
	push_buffer: Vec<f32>,
	decoder_eof: bool,
	duration_ms: Option<u64>,
}

impl TrackStream {
	fn open(item: &PlanItem, output_rate: u32, start_ms: u64) -> Result<Self, String> {
		let input = match &item.source {
			StreamSource::Local { path } => MediaInput::File { path: path.clone() },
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
		Ok(Self {
			decoder,
			resampler,
			pending: VecDeque::new(),
			decoded: Vec::new(),
			converted: Vec::new(),
			push_buffer: Vec::new(),
			decoder_eof: false,
			duration_ms,
		})
	}

	fn fill_pending(&mut self, target: usize) -> Result<(), String> {
		while self.pending.len() < target && !self.decoder_eof {
			let got_audio = self.decoder.next_chunk(&mut self.decoded)?;
			if !got_audio {
				self.decoder_eof = true;
				if let Some(resampler) = self.resampler.as_mut() {
					self.converted.clear();
					resampler.push(&[], true, &mut self.converted);
					self.pending.extend(self.converted.iter().copied());
				}
				break;
			}
			if let Some(resampler) = self.resampler.as_mut() {
				self.converted.clear();
				resampler.push(&self.decoded, false, &mut self.converted);
				self.pending.extend(self.converted.iter().copied());
			} else {
				self.pending.extend(self.decoded.iter().copied());
			}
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
}

struct StartEvent {
	start_frame: u64,
	queue_id: u64,
	start_ms: u64,
	duration_ms: Option<u64>,
}

struct ActiveStream {
	plan: PlanItem,
	stream: TrackStream,
	pushed_done: bool,
	end_frame: Option<u64>,
}

struct OpenedItem {
	plan: PlanItem,
	stream: TrackStream,
}

struct AudioRuntime {
	sink: AudioSignalSink,
	shared: Arc<SharedControl>,
	stream: Option<Stream>,
	producer: Option<HeapProd<f32>>,
	output_rate: u32,
	devices: Vec<String>,
	active_device: Option<String>,

	session: u64,
	active: Option<ActiveStream>,
	prefetched: Option<OpenedItem>,
	upcoming: VecDeque<PlanItem>,
	cycle_template: Vec<PlanItem>,
	cycle: bool,
	start_events: VecDeque<StartEvent>,
	produced_frames: u64,
	flush_generation: u64,
}

impl AudioRuntime {
	fn new(sink: AudioSignalSink, shared: Arc<SharedControl>) -> Self {
		Self {
			sink,
			shared,
			stream: None,
			producer: None,
			output_rate: 48_000,
			devices: Vec::new(),
			active_device: None,
			session: 0,
			active: None,
			prefetched: None,
			upcoming: VecDeque::new(),
			cycle_template: Vec::new(),
			cycle: false,
			start_events: VecDeque::new(),
			produced_frames: 0,
			flush_generation: 0,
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

	fn handle_command(&mut self, command: AudioCommand) -> bool {
		match command {
			AudioCommand::Load(plan) => {
				if plan.session != self.session {
					self.hard_load(plan);
				} else {
					self.update_plan(plan);
				}
				false
			}
			AudioCommand::SetDevice(name) => {
				self.rebuild_stream(name.as_deref(), true);
				false
			}
			AudioCommand::Stop => {
				self.stop_playback();
				false
			}
			AudioCommand::Shutdown => true,
		}
	}

	fn clear_playback_state(&mut self) {
		self.active = None;
		self.prefetched = None;
		self.upcoming.clear();
		self.cycle_template.clear();
		self.start_events.clear();
	}

	fn stop_playback(&mut self) {
		self.flush_ring();
		self.clear_playback_state();
	}

	fn update_plan(&mut self, plan: AudioPlan) {
		self.cycle = plan.cycle;
		self.cycle_template = plan.upcoming.clone();
		self.upcoming = plan.upcoming.into_iter().collect();
		let keep_prefetch = (
			self.prefetched
			. as_ref()
			. zip(self.upcoming.front())
			. is_some_and(|(prefetched, next)| next.same_source(&prefetched.plan))
		);
		if !keep_prefetch {
			self.prefetched = None;
		}
	}

	fn hard_load(&mut self, plan: AudioPlan) {
		self.session = plan.session;
		self.active = None;
		self.prefetched = None;
		self.start_events.clear();
		self.upcoming = plan.upcoming.iter().cloned().collect();
		self.cycle_template = plan.upcoming;
		self.cycle = plan.cycle;
		self.flush_ring();
		if self.producer.is_none() {
			let queue_id = plan.current.queue_id;
			self.cycle = false;
			self.upcoming.clear();
			self.cycle_template.clear();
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
		match TrackStream::open(&plan.current, self.output_rate, plan.start_ms) {
			Ok(stream) => {
				let start_frame = self.produced_frames;
				self.start_events.push_back(StartEvent {
					start_frame,
					queue_id: plan.current.queue_id,
					start_ms: plan.start_ms,
					duration_ms: stream.duration_ms,
				});
				self.active = Some(ActiveStream {
					plan: plan.current,
					stream,
					pushed_done: false,
					end_frame: None,
				});
			}
			Err(message) => {
				let queue_id = plan.current.queue_id;
				self.fail_without_active(queue_id, message);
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
		let Some(producer) = self.producer.as_ref() else {
			self.produced_frames = self.shared.played_frames();
			return;
		};
		self.flush_generation += 1;
		self.shared.flush_generation.store(self.flush_generation, Ordering::Release);
		let deadline = Instant::now() + FLUSH_TIMEOUT;
		while self.shared.flush_acknowledged.load(Ordering::Acquire) != self.flush_generation {
			if Instant::now() >= deadline {
				log::warn!("audio callback did not acknowledge a flush in time");
				break;
			}
			thread::sleep(Duration::from_millis(1));
		}
		let _ = producer;
		self.produced_frames = self.shared.played_frames();
	}

	fn emit_finished_events(&mut self) {
		let played = self.shared.played_frames();
		while let Some(event) = self.start_events.front() {
			if played < event.start_frame {
				break;
			}
			let event = self.start_events.pop_front().unwrap_or_else(|| unreachable!());
			(
				self.sink
			)(AudioSignal::TrackStarted {
				session: self.session,
				queue_id: event.queue_id,
				start_frame: event.start_frame,
				start_ms: event.start_ms,
				duration_ms: event.duration_ms,
			});
		}
		let ended = (
			self.active
			. as_ref()
			. is_some_and(|active| {
				let reached_end = active.end_frame.is_some_and(|end| played >= end);
				active.pushed_done && reached_end && !self.has_future_audio()
			})
		);
		if ended {
			self.active = None;
			(self.sink)(AudioSignal::Ended { session: self.session });
		}
	}

	fn has_future_audio(&self) -> bool {
		self.prefetched.is_some()
		|| !self.upcoming.is_empty()
		|| (self.cycle && !self.cycle_template.is_empty())
	}

	fn service_playback(&mut self) {
		self.emit_finished_events();
		if self.active.is_none() {
			return;
		}
		if let Err(message) = self.fill_active() {
			let queue_id = self.active.as_ref().map(|active| active.plan.queue_id).unwrap_or(0);
			self.fail_active(queue_id, message);
			return;
		}
		self.ensure_prefetch();
		let ready_to_promote = (
			self.active.as_ref().is_some_and(|active| active.pushed_done)
			&& self.prefetched.is_some()
		);
		if ready_to_promote {
			self.promote_prefetched();
			if let Err(message) = self.fill_active() {
				let queue_id = self.active.as_ref().map(|active| active.plan.queue_id).unwrap_or(0);
				self.fail_active(queue_id, message);
				return;
			}
		}
		self.emit_finished_events();
	}

	fn fill_active(&mut self) -> Result<(), String> {
		let Self {
			producer,
			active,
			produced_frames,
			..
		} = self;
		let Some(producer) = producer.as_mut() else {
			return Ok(());
		};
		let Some(active) = active.as_mut() else {
			return Ok(());
		};
		if active.pushed_done {
			return Ok(());
		}
		loop {
			active.stream.fill_pending(DECODE_TARGET_FRAMES)?;
			let vacant_frames = producer.vacant_len() / 2;
			let pushed = active.stream.push_pending(producer, vacant_frames);
			*produced_frames += pushed as u64;
			if active.stream.is_finished() {
				active.pushed_done = true;
				active.end_frame = Some(*produced_frames);
				break;
			}
			if pushed == 0 || producer.vacant_len() < 2 {
				break;
			}
		}
		Ok(())
	}

	fn ensure_prefetch(&mut self) {
		if self.prefetched.is_some() || self.active.is_none() {
			return;
		}
		if self.upcoming.is_empty() && self.cycle && !self.cycle_template.is_empty() {
			self.upcoming = self.cycle_template.iter().cloned().collect();
		}
		let Some(next) = self.upcoming.front().cloned() else {
			return;
		};
		match TrackStream::open(&next, self.output_rate, 0) {
			Ok(stream) => {
				self.prefetched = Some(OpenedItem { plan: next, stream });
			}
			Err(message) => {
				self.upcoming.pop_front();
				if self.cycle {
					// Do not spin retrying a broken item in a looping queue.
					self.cycle = false;
					self.upcoming.clear();
					self.cycle_template.clear();
				}
				(
					self.sink
				)(AudioSignal::TrackError {
					session: self.session,
					queue_id: next.queue_id,
					message,
					active: false,
				});
			}
		}
	}

	fn promote_prefetched(&mut self) {
		let Some(opened) = self.prefetched.take() else {
			return;
		};
		self.upcoming.pop_front();
		let start_frame = self.produced_frames;
		self.start_events.push_back(StartEvent {
			start_frame,
			queue_id: opened.plan.queue_id,
			start_ms: 0,
			duration_ms: opened.stream.duration_ms,
		});
		self.active = Some(ActiveStream {
			plan: opened.plan,
			stream: opened.stream,
			pushed_done: false,
			end_frame: None,
		});
	}

	fn rebuild_stream(&mut self, requested: Option<&str>, device_changed: bool) {
		self.stream = None;
		self.producer = None;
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
		match create_output_stream(&device, supported, self.shared.clone()) {
			Ok((stream, producer, rate)) => {
				self.output_rate = rate;
				self.shared.sample_rate.store(rate, Ordering::Release);
				self.active_device = Some(device_name_value);
				self.stream = Some(stream);
				self.producer = Some(producer);
				self.emit_device_signal(device_changed, None);
			}
			Err(error) => {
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

fn create_output_stream(
	device: &Device,
	supported: SupportedStreamConfig,
	shared: Arc<SharedControl>,
) -> Result<(Stream, HeapProd<f32>, u32), String> {
	let sample_rate = supported.sample_rate().0;
	let channels = supported.channels().max(1) as usize;
	let _ = channels;
	let format = supported.sample_format();
	let config: StreamConfig = supported.config();
	let capacity = ((sample_rate as usize * 2).max(16_384) + 1) & !1;
	let ring = HeapRb::<f32>::new(capacity);
	let (producer, consumer) = ring.split();
	let stream = match format {
		SampleFormat::I8 => build_stream::<i8>(device, &config, consumer, shared)?,
		SampleFormat::I16 => build_stream::<i16>(device, &config, consumer, shared)?,
		SampleFormat::I32 => build_stream::<i32>(device, &config, consumer, shared)?,
		SampleFormat::I64 => build_stream::<i64>(device, &config, consumer, shared)?,
		SampleFormat::U8 => build_stream::<u8>(device, &config, consumer, shared)?,
		SampleFormat::U16 => build_stream::<u16>(device, &config, consumer, shared)?,
		SampleFormat::U32 => build_stream::<u32>(device, &config, consumer, shared)?,
		SampleFormat::U64 => build_stream::<u64>(device, &config, consumer, shared)?,
		SampleFormat::F32 => build_stream::<f32>(device, &config, consumer, shared)?,
		SampleFormat::F64 => build_stream::<f64>(device, &config, consumer, shared)?,
		other => return Err(format!("unsupported output sample format: {other:?}")),
	};
	stream.play().map_err(|error| format!("could not start audio output: {error}"))?;
	Ok((stream, producer, sample_rate))
}

fn build_stream<T>(
	device: &Device,
	config: &StreamConfig,
	mut consumer: HeapCons<f32>,
	shared: Arc<SharedControl>,
) -> Result<Stream, String>
where T: SizedSample + FromSample<f32>,
{
	let channels = (config.channels as usize).max(1);
	let mut consumer_generation = shared.flush_generation.load(Ordering::Acquire);
	let callback = move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
		let zero = T::from_sample(0.0_f32);
		let target_generation = shared.flush_generation.load(Ordering::Acquire);
		if target_generation != consumer_generation {
			consumer.clear();
			consumer_generation = target_generation;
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
		let volume = shared.volume();
		let frames = data.len() / channels;
		let mut filled_samples = 0_usize;
		let mut played_frames = 0_u64;
		for _ in 0..frames {
			let mut frame = [0.0_f32; 2];
			if consumer.pop_slice(&mut frame) < 2 {
				break;
			}
			let left = frame[0] * volume;
			let right = frame[1] * volume;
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
	use std::sync::mpsc::{Receiver as StdReceiver, channel as std_channel};

	fn plan_item(queue_id: u64, path: &std::path::Path) -> PlanItem {
		PlanItem {
			queue_id,
			track: Track::local(path),
			source: StreamSource::Local { path: path.to_path_buf() },
			duration_ms: None,
		}
	}

	fn ack_next_flush(shared: &Arc<SharedControl>) -> thread::JoinHandle<()> {
		let shared = shared.clone();
		thread::spawn(move || {
			let deadline = Instant::now() + Duration::from_secs(2);
			while Instant::now() < deadline {
				let generation = shared.flush_generation.load(Ordering::Acquire);
				if generation > 0 {
					shared.flush_acknowledged.store(generation, Ordering::Release);
					return;
				}
				thread::sleep(Duration::from_millis(1));
			}
		})
	}

	fn setup_test_runtime(
		capacity: usize,
	) -> (AudioRuntime, StdReceiver<AudioSignal>, HeapCons<f32>) {
		let (signal_tx, signal_rx) = std_channel();
		let sink: AudioSignalSink = Arc::new(move |signal| {
			let _ = signal_tx.send(signal);
		});
		let mut runtime = AudioRuntime::new(sink, Arc::new(SharedControl::new()));
		let ring = HeapRb::<f32>::new(capacity);
		let (producer, consumer) = ring.split();
		runtime.producer = Some(producer);
		runtime.output_rate = 48_000;
		(runtime, signal_rx, consumer)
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
				AudioSignal::TrackError { message, .. } => panic!("unexpected audio error: {message}"),
				_ => {}
			}
		}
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

		let (mut runtime, signals, mut consumer) = setup_test_runtime(1_000_000);
		let ack = ack_next_flush(&runtime.shared);
		let plan = AudioPlan {
			session: 1,
			current: plan_item(11, &path_a),
			upcoming: vec![plan_item(22, &path_b), plan_item(33, &path_c)],
			cycle: false,
			start_ms: 0,
		};
		assert!(!runtime.handle_command(AudioCommand::Load(plan)));
		ack.join().unwrap();

		let mut output: Vec<[f32; 2]> = Vec::new();
		let mut started = Vec::new();
		let mut ended = false;
		for _ in 0..30 {
			runtime.service_playback();
			output.extend(drain(&mut consumer, &runtime));
			collect_signals(&signals, &mut started, &mut ended);
			if ended {
				break;
			}
		}
		runtime.service_playback();
		collect_signals(&signals, &mut started, &mut ended);

		assert!(ended, "playback should end after the last track");
		assert_eq!(started, vec![(11, 0), (22, 4800), (33, 9600)]);
		assert_eq!(output.len(), 12_000);
		for frame in &output[..4800] {
			assert!((frame[0] - 0.25).abs() < 0.001);
		}
		// The second track begins on the exact frame after the first ends: no
		// silence, no overlap, and no resampling tail from the previous track.
		for frame in &output[4800..9600] {
			assert!((frame[0] + 0.25).abs() < 0.001);
		}
		for frame in &output[9600..12_000] {
			assert!((frame[0] - 0.5).abs() < 0.001);
		}
		assert!((output[4799][0] - 0.25).abs() < 0.001);
		assert!((output[4800][0] + 0.25).abs() < 0.001);
		assert!((output[9599][0] + 0.25).abs() < 0.001);
		assert!((output[9600][0] - 0.5).abs() < 0.001);
	}

	#[test]
	fn updating_upcoming_without_restart_replaces_the_prefetched_track() {
		let directory = tempfile::tempdir().unwrap();
		let path_a = directory.path().join("a.wav");
		let path_b = directory.path().join("b.wav");
		let path_c = directory.path().join("c.wav");
		write_test_wav(&path_a, 48_000, &vec![0.25_f32; 480], &vec![0.25_f32; 480]);
		write_test_wav(&path_b, 48_000, &vec![-0.25_f32; 480], &vec![-0.25_f32; 480]);
		write_test_wav(&path_c, 48_000, &vec![0.5_f32; 480], &vec![0.5_f32; 480]);

		let (mut runtime, signals, mut consumer) = setup_test_runtime(1_000_000);
		let ack = ack_next_flush(&runtime.shared);
		let initial = AudioPlan {
			session: 7,
			current: plan_item(1, &path_a),
			upcoming: vec![plan_item(2, &path_b)],
			cycle: false,
			start_ms: 0,
		};
		runtime.handle_command(AudioCommand::Load(initial));
		ack.join().unwrap();
		let updated = AudioPlan {
			session: 7,
			current: plan_item(1, &path_a),
			upcoming: vec![plan_item(3, &path_c)],
			cycle: false,
			start_ms: 0,
		};
		runtime.handle_command(AudioCommand::Load(updated));

		let mut output = Vec::new();
		let mut started = Vec::new();
		let mut ended = false;
		for _ in 0..20 {
			runtime.service_playback();
			output.extend(drain(&mut consumer, &runtime));
			collect_signals(&signals, &mut started, &mut ended);
			if ended {
				break;
			}
		}
		assert!(ended);
		assert_eq!(started.iter().map(|(queue_id, _)| *queue_id).collect::<Vec<_>>(), vec![1, 3]);
		assert_eq!(output.len(), 960);
		for frame in &output[480..] {
			assert!((frame[0] - 0.5).abs() < 0.001);
		}
	}

	#[test]
	fn repeat_all_loops_without_a_gap() {
		let directory = tempfile::tempdir().unwrap();
		let path_a = directory.path().join("a.wav");
		let path_b = directory.path().join("b.wav");
		write_test_wav(&path_a, 48_000, &vec![0.25_f32; 240], &vec![0.25_f32; 240]);
		write_test_wav(&path_b, 48_000, &vec![-0.25_f32; 240], &vec![-0.25_f32; 240]);

		let (mut runtime, signals, mut consumer) = setup_test_runtime(200_000);
		let ack = ack_next_flush(&runtime.shared);
		let plan = AudioPlan {
			session: 3,
			current: plan_item(1, &path_a),
			upcoming: vec![plan_item(2, &path_b), plan_item(1, &path_a)],
			cycle: true,
			start_ms: 0,
		};
		runtime.handle_command(AudioCommand::Load(plan));
		ack.join().unwrap();

		for _ in 0..60 {
			runtime.service_playback();
			drain(&mut consumer, &runtime);
		}
		let mut started = Vec::new();
		while let Ok(signal) = signals.try_recv() {
			if let AudioSignal::TrackStarted { queue_id, start_frame, .. } = signal {
				started.push((queue_id, start_frame));
			}
		}
		// The ring fills more than one cycle, so the loop must have wrapped.
		assert!(started.len() >= 4, "started events: {started:?}");
		assert_eq!(started[0], (1, 0));
		assert_eq!(started[1], (2, 240));
		assert_eq!(started[2], (1, 480));
		assert_eq!(started[3], (2, 720));
	}

	#[test]
	fn missing_active_file_reports_an_error_instead_of_panicking() {
		let (mut runtime, signals, _consumer) = setup_test_runtime(10_000);
		let ack = ack_next_flush(&runtime.shared);
		let plan = AudioPlan {
			session: 9,
			current: plan_item(5, &std::path::PathBuf::from("Z:/missing/legato-file.wav")),
			upcoming: Vec::new(),
			cycle: false,
			start_ms: 0,
		};
		runtime.handle_command(AudioCommand::Load(plan));
		ack.join().unwrap();
		let signal = signals.recv_timeout(Duration::from_secs(1)).unwrap();
		match signal {
			AudioSignal::TrackError { session, queue_id, active, .. } => {
				assert_eq!(session, 9);
				assert_eq!(queue_id, 5);
				assert!(active);
			}
			other => panic!("expected track error, got {other:?}"),
		}
	}
}
