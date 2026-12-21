use std::collections::HashMap;
use std::f64::consts::PI;

use serde::{Deserialize, Serialize};

use crate::audio::decoder::{MediaInput, TrackDecoder};

pub(crate) const LOUDNESS_TARGET_LUFS: f32 = -14.0;
pub(crate) const TRUE_PEAK_CEILING_DBTP: f32 = -1.0;
pub(crate) const MAX_BOOST_DB: f32 = 12.0;
pub(crate) const LOUDNESS_ANALYZER_VERSION: u32 = 1;

const ABSOLUTE_GATE_LUFS: f64 = -70.0;
const RELATIVE_GATE_LU: f64 = -10.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct LoudnessAnalysis {
	pub integrated_lufs: Option<f32>,
	pub true_peak_dbtp: Option<f32>,
	pub gain: f32,
	pub analyzer_version: u32,
}

impl Default for LoudnessAnalysis {
	fn default() -> Self {
		Self {
			integrated_lufs: None,
			true_peak_dbtp: None,
			gain: 1.0,
			analyzer_version: LOUDNESS_ANALYZER_VERSION,
		}
	}
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct LoudnessCacheEntry {
	pub fingerprint: String,
	pub analysis: LoudnessAnalysis,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct LoudnessCache {
	#[serde(default)]
	pub entries: HashMap<String, LoudnessCacheEntry>,
}

impl LoudnessCache {
	pub(crate) fn analysis_for(&self, key: &str, fingerprint: &str) -> Option<&LoudnessAnalysis> {
		self
		. entries
		. get(key)
		. filter(|entry| entry.fingerprint == fingerprint)
		. map(|entry| &entry.analysis)
		. filter(|analysis| analysis.analyzer_version == LOUDNESS_ANALYZER_VERSION)
	}

	pub(crate) fn store(&mut self, key: String, fingerprint: String, analysis: LoudnessAnalysis) {
		self.entries.insert(key, LoudnessCacheEntry { fingerprint, analysis });
	}
}

#[derive(Clone, Copy, Debug, Default)]
struct Biquad {
	b0: f64,
	b1: f64,
	b2: f64,
	a1: f64,
	a2: f64,
	z1: f64,
	z2: f64,
}

impl Biquad {
	fn new(b0: f64, b1: f64, b2: f64, a1: f64, a2: f64) -> Self {
		Self {
			b0,
			b1,
			b2,
			a1,
			a2,
			z1: 0.0,
			z2: 0.0,
		}
	}

	/// BS.1770 K-weighting stage 1: high-shelf pre-filter designed for the
	/// actual sample rate.
	fn k_weighting_high_shelf(sample_rate: f64) -> Self {
		let f0 = 1681.974_450_955_533;
		let gain_db = 3.999_843_853_973_347;
		let q = 0.707_175_236_955_419_6;
		let k = (PI * f0 / sample_rate).tan();
		let vh = 10.0_f64.powf(gain_db / 20.0);
		let vb = vh.powf(0.499_666_774_154_541_6);
		let a0 = 1.0 + k / q + k * k;
		Self::new(
			(vh + vb * k / q + k * k) / a0,
			2.0 * (k * k - vh) / a0,
			(vh - vb * k / q + k * k) / a0,
			2.0 * (k * k - 1.0) / a0,
			(1.0 - k / q + k * k) / a0,
		)
	}

	/// BS.1770 K-weighting stage 2: RLB high-pass filter.
	fn k_weighting_high_pass(sample_rate: f64) -> Self {
		let f0 = 38.135_470_876_024_44;
		let q = 0.500_327_037_323_877_3;
		let k = (PI * f0 / sample_rate).tan();
		let a0 = 1.0 + k / q + k * k;
		Self::new(
			1.0,
			-2.0,
			1.0,
			2.0 * (k * k - 1.0) / a0,
			(1.0 - k / q + k * k) / a0,
		)
	}

	fn process(&mut self, sample: f64) -> f64 {
		let x = sample;
		let y = self.b0 * x + self.z1;
		self.z1 = self.b1 * x - self.a1 * y + self.z2;
		self.z2 = self.b2 * x - self.a2 * y;
		y
	}
}

const TRUE_PEAK_TAPS: usize = 8;
const TRUE_PEAK_PHASES: usize = 3;

struct TruePeakMeter {
	history: [[f32; TRUE_PEAK_TAPS]; 2],
	kernels: [[f64; TRUE_PEAK_TAPS]; TRUE_PEAK_PHASES],
	peak: f64,
}

impl TruePeakMeter {
	fn new() -> Self {
		Self {
			history: [[0.0; TRUE_PEAK_TAPS]; 2],
			kernels: true_peak_kernels(),
			peak: 0.0,
		}
	}

	fn process_frame(&mut self, frame: [f32; 2]) {
		for (channel, sample) in frame.into_iter().enumerate() {
			let sample_f64 = sample as f64;
			self.peak = self.peak.max(sample_f64.abs());
			let history = &mut self.history[channel];
			history.copy_within(1.., 0);
			history[TRUE_PEAK_TAPS - 1] = sample;
			for kernel in &self.kernels {
				let mut interpolated = 0.0_f64;
				for (tap, value) in history.iter().enumerate() {
					interpolated += *value as f64 * kernel[tap];
				}
				self.peak = self.peak.max(interpolated.abs());
			}
		}
	}

	fn process(&mut self, frames: &[[f32; 2]]) {
		for frame in frames {
			self.process_frame(*frame);
		}
	}

	fn finish(&mut self) {
		for _ in 0..4 {
			self.process_frame([0.0, 0.0]);
		}
	}

	fn true_peak_dbtp(&self) -> Option<f64> {
		if self.peak > 0.0 {
			Some(20.0 * self.peak.log10())
		} else {
			None
		}
	}
}

fn true_peak_kernels() -> [[f64; TRUE_PEAK_TAPS]; TRUE_PEAK_PHASES] {
	let mut kernels = [[0.0_f64; TRUE_PEAK_TAPS]; TRUE_PEAK_PHASES];
	for (phase_index, kernel) in kernels.iter_mut().enumerate() {
		let fraction = (phase_index + 1) as f64 / (TRUE_PEAK_PHASES + 1) as f64;
		let mut sum = 0.0;
		for (tap, value) in kernel.iter_mut().enumerate() {
			let distance = 3.0 + fraction - tap as f64;
			let sinc = if distance.abs() < 1.0e-9 {
				1.0
			} else {
				(PI * distance).sin() / (PI * distance)
			};
			let window = if distance.abs() <= 4.0 {
				0.5 * (1.0 + (PI * distance / 4.0).cos())
			} else {
				0.0
			};
			*value = sinc * window;
			sum += *value;
		}
		if sum.abs() > 1.0e-9 {
			for value in kernel.iter_mut() {
				*value /= sum;
			}
		}
	}
	kernels
}

struct LoudnessMeter {
	hop_frames: u64,
	block_frames: u64,
	hop_fill: u64,
	hop_sums: f64,
	recent_hops: [f64; 4],
	recent_hop_count: usize,
	block_energies: Vec<f64>,
	total_frames: u64,
	total_sums: f64,
	filters: [[Biquad; 2]; 2],
	true_peak: TruePeakMeter,
}

impl LoudnessMeter {
	fn new(sample_rate: u32) -> Self {
		let rate = sample_rate.max(1) as f64;
		let hop_frames = (rate * 0.1).round().max(1.0) as u64;
		Self {
			hop_frames,
			block_frames: hop_frames * 4,
			hop_fill: 0,
			hop_sums: 0.0,
			recent_hops: [0.0; 4],
			recent_hop_count: 0,
			block_energies: Vec::new(),
			total_frames: 0,
			total_sums: 0.0,
			filters: [
				[
					Biquad::k_weighting_high_shelf(rate),
					Biquad::k_weighting_high_pass(rate),
				],
				[
					Biquad::k_weighting_high_shelf(rate),
					Biquad::k_weighting_high_pass(rate),
				],
			],
			true_peak: TruePeakMeter::new(),
		}
	}

	fn process(&mut self, frames: &[[f32; 2]]) {
		self.true_peak.process(frames);
		for frame in frames {
			let mut combined_square = 0.0_f64;
			for channel in 0..2 {
				let shelf = self.filters[channel][0].process(frame[channel] as f64);
				let filtered = self.filters[channel][1].process(shelf);
				combined_square += filtered * filtered;
			}
			self.hop_sums += combined_square;
			self.total_sums += combined_square;
			self.total_frames += 1;
			self.hop_fill += 1;
			if self.hop_fill == self.hop_frames {
				if self.recent_hop_count == 4 {
					self.recent_hops.copy_within(1.., 0);
					self.recent_hops[3] = self.hop_sums;
				} else {
					self.recent_hops[self.recent_hop_count] = self.hop_sums;
					self.recent_hop_count += 1;
				}
				if self.recent_hop_count == 4 {
					let energy = self.recent_hops.iter().sum::<f64>()
						/ self.block_frames as f64;
					self.block_energies.push(energy);
				}
				self.hop_sums = 0.0;
				self.hop_fill = 0;
			}
		}
	}

	fn finish(mut self) -> LoudnessMeasurement {
		self.true_peak.finish();
		let integrated_lufs = if self.total_frames < self.block_frames {
			if self.total_frames > 0 {
				loudness_from_energy(self.total_sums / self.total_frames as f64)
			} else {
				None
			}
		} else {
			integrated_loudness(&self.block_energies)
		};
		LoudnessMeasurement {
			integrated_lufs,
			true_peak_dbtp: self.true_peak.true_peak_dbtp(),
		}
	}
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct LoudnessMeasurement {
	integrated_lufs: Option<f64>,
	true_peak_dbtp: Option<f64>,
}

fn loudness_from_energy(energy: f64) -> Option<f64> {
	if energy > 0.0 {
		Some(-0.691 + 10.0 * energy.log10())
	} else {
		None
	}
}

fn integrated_loudness(block_energies: &[f64]) -> Option<f64> {
	let above_absolute: Vec<f64> = (
		block_energies
		. iter()
		. copied()
		. filter(|energy| {
			loudness_from_energy(*energy)
			. is_some_and(|loudness| loudness > ABSOLUTE_GATE_LUFS)
		})
		. collect()
	);
	if above_absolute.is_empty() {
		return None;
	}
	let absolute_mean = above_absolute.iter().sum::<f64>() / above_absolute.len() as f64;
	let relative_threshold = loudness_from_energy(absolute_mean)? + RELATIVE_GATE_LU;
	let above_relative: Vec<f64> = (
		above_absolute
		. into_iter()
		. filter(|energy| {
			loudness_from_energy(*energy)
			. is_some_and(|loudness| loudness > relative_threshold)
		})
		. collect()
	);
	if above_relative.is_empty() {
		return None;
	}
	let final_mean = above_relative.iter().sum::<f64>() / above_relative.len() as f64;
	loudness_from_energy(final_mean)
}

fn gain_for_measurement(measurement: LoudnessMeasurement) -> LoudnessAnalysis {
	let (Some(integrated_lufs), Some(true_peak_dbtp)) = (
		measurement.integrated_lufs,
		measurement.true_peak_dbtp,
	) else {
		return LoudnessAnalysis {
			integrated_lufs: measurement.integrated_lufs.map(|value| value as f32),
			true_peak_dbtp: measurement.true_peak_dbtp.map(|value| value as f32),
			..LoudnessAnalysis::default()
		};
	};
	let target_gain_db = LOUDNESS_TARGET_LUFS as f64 - integrated_lufs;
	let peak_limited_gain_db = TRUE_PEAK_CEILING_DBTP as f64 - true_peak_dbtp;
	let gain_db = (
		target_gain_db
		. min(peak_limited_gain_db)
		. min(MAX_BOOST_DB as f64)
	);
	LoudnessAnalysis {
		integrated_lufs: Some(integrated_lufs as f32),
		true_peak_dbtp: Some(true_peak_dbtp as f32),
		gain: 10.0_f64.powf(gain_db / 20.0) as f32,
		analyzer_version: LOUDNESS_ANALYZER_VERSION,
	}
}

#[cfg(test)]
pub(crate) fn analyze_file(path: &std::path::Path) -> Result<LoudnessAnalysis, String> {
	let name_hint = (
		path
		. file_name()
		. and_then(|value| value.to_str())
		. map(str::to_string)
		. unwrap_or_else(|| path.to_string_lossy().into_owned())
	);
	let input = MediaInput::File { path: path.to_path_buf() };
	analyze_media(&input, &name_hint)
}

pub(crate) fn analyze_media(
	input: &MediaInput,
	name_hint: &str,
) -> Result<LoudnessAnalysis, String> {
	let mut decoder = TrackDecoder::open(input, name_hint, 0)?;
	let mut meter = LoudnessMeter::new(decoder.sample_rate());
	let mut decoded = Vec::new();
	while decoder.next_chunk(&mut decoded)? {
		if !decoded.is_empty() {
			meter.process(&decoded);
		}
	}
	Ok(gain_for_measurement(meter.finish()))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::audio::decoder::write_test_wav;

	fn assert_close(actual: f64, expected: f64, tolerance: f64) {
		assert!(
			(actual - expected).abs() <= tolerance,
			"expected {expected} +/- {tolerance}, got {actual}",
		);
	}

	fn process_tone(meter: &mut LoudnessMeter, sample_rate: u32, amplitude: f32, seconds: f32) {
		let frames = (sample_rate as f32 * seconds).round() as usize;
		let chunks: Vec<[f32; 2]> = (0..frames)
		. map(|index| {
			let phase = 2.0 * PI * 997.0 * index as f64 / sample_rate as f64;
			let sample = (phase.sin() * amplitude as f64) as f32;
			[sample, sample]
		})
		. collect();
		meter.process(&chunks);
	}

	fn process_silence(meter: &mut LoudnessMeter, sample_rate: u32, seconds: f32) {
		let frames = (sample_rate as f32 * seconds).round() as usize;
		let chunks = vec![[0.0_f32; 2]; frames];
		meter.process(&chunks);
	}

	#[test]
	fn k_weighting_matches_reference_coefficients_at_48khz() {
		let shelf = Biquad::k_weighting_high_shelf(48_000.0);
		assert_close(shelf.b0, 1.535_124_859_586_97, 1.0e-6);
		assert_close(shelf.b1, -2.691_696_189_406_38, 1.0e-6);
		assert_close(shelf.b2, 1.198_392_810_852_85, 1.0e-6);
		assert_close(shelf.a1, -1.690_659_293_182_41, 1.0e-6);
		assert_close(shelf.a2, 0.732_480_774_215_85, 1.0e-6);
		let high_pass = Biquad::k_weighting_high_pass(48_000.0);
		assert_close(high_pass.b0, 1.0, 1.0e-5);
		assert_close(high_pass.b1, -2.0, 1.0e-5);
		assert_close(high_pass.b2, 1.0, 1.0e-5);
		assert_close(high_pass.a1, -1.990_047_454_833_98, 1.0e-5);
		assert_close(high_pass.a2, 0.990_072_250_366_21, 1.0e-5);
	}

	#[test]
	fn integrated_loudness_tracks_level_and_gates_silence() {
		let mut loud = LoudnessMeter::new(48_000);
		process_tone(&mut loud, 48_000, 0.2, 2.0);
		let loud_measurement = loud.finish();
		let loud_lufs = loud_measurement.integrated_lufs.unwrap();

		let mut quiet = LoudnessMeter::new(48_000);
		process_tone(&mut quiet, 48_000, 0.1, 2.0);
		let quiet_lufs = quiet.finish().integrated_lufs.unwrap();
		assert_close(loud_lufs - quiet_lufs, 20.0 * 2.0_f64.log10(), 0.05);

		let mut padded = LoudnessMeter::new(48_000);
		process_silence(&mut padded, 48_000, 4.0);
		process_tone(&mut padded, 48_000, 0.1, 2.0);
		process_silence(&mut padded, 48_000, 2.0);
		let padded_lufs = padded.finish().integrated_lufs.unwrap();
		assert_close(padded_lufs, quiet_lufs, 1.0);

		let mut silent = LoudnessMeter::new(48_000);
		process_silence(&mut silent, 48_000, 1.0);
		let measurement = silent.finish();
		assert!(measurement.integrated_lufs.is_none());
		assert!(measurement.true_peak_dbtp.is_none());
	}

	#[test]
	fn true_peak_detects_inter_sample_peaks() {
		let sample_rate = 48_000_u32;
		let amplitude = std::f32::consts::FRAC_1_SQRT_2;
		let frames: Vec<[f32; 2]> = (0..9600)
		. map(|index| {
			let phase = std::f64::consts::FRAC_PI_2 * index as f64 + PI / 4.0;
			let sample = (phase.sin() * amplitude as f64) as f32;
			[sample, sample]
		})
		. collect();
		let mut meter = LoudnessMeter::new(sample_rate);
		meter.process(&frames);
		let measurement = meter.finish();
		let true_peak = measurement.true_peak_dbtp.unwrap();
		assert_close(true_peak, 20.0 * (amplitude as f64).log10(), 0.4);
	}

	#[test]
	fn gain_respects_target_peak_ceiling_and_boost_cap() {
		let target_only = gain_for_measurement(LoudnessMeasurement {
			integrated_lufs: Some(-20.0),
			true_peak_dbtp: Some(-10.0),
		});
		assert_close(target_only.gain as f64, 10.0_f64.powf(6.0 / 20.0), 0.001);

		let peak_limited = gain_for_measurement(LoudnessMeasurement {
			integrated_lufs: Some(-20.0),
			true_peak_dbtp: Some(-2.0),
		});
		assert_close(peak_limited.gain as f64, 10.0_f64.powf(1.0 / 20.0), 0.001);

		let attenuated = gain_for_measurement(LoudnessMeasurement {
			integrated_lufs: Some(-5.0),
			true_peak_dbtp: Some(0.0),
		});
		assert_close(attenuated.gain as f64, 10.0_f64.powf(-9.0 / 20.0), 0.001);

		let capped = gain_for_measurement(LoudnessMeasurement {
			integrated_lufs: Some(-30.0),
			true_peak_dbtp: Some(-20.0),
		});
		assert_close(capped.gain as f64, 10.0_f64.powf(MAX_BOOST_DB as f64 / 20.0), 0.001);

		let silent = gain_for_measurement(LoudnessMeasurement {
			integrated_lufs: None,
			true_peak_dbtp: None,
		});
		assert_eq!(silent.gain, 1.0);
	}

	#[test]
	fn analyzes_wav_files_and_uses_cache_fingerprints() {
		let directory = tempfile::tempdir().unwrap();
		let path = directory.path().join("tone.wav");
		let sample_rate = 48_000_u32;
		let frames: Vec<f32> = (0..24_000)
		. map(|index| {
			let phase = 2.0 * PI * 997.0 * index as f64 / sample_rate as f64;
			(phase.sin() * 0.2) as f32
		})
		. collect();
		write_test_wav(&path, sample_rate, &frames, &frames);
		let analysis = analyze_file(&path).unwrap();
		assert!(analysis.integrated_lufs.is_some());
		assert!(analysis.true_peak_dbtp.is_some());
		assert!(analysis.gain > 0.0);
		let mut cache = LoudnessCache::default();
		cache.store("key".to_string(), "fingerprint".to_string(), analysis.clone());
		assert_eq!(cache.analysis_for("key", "fingerprint"), Some(&analysis));
		assert!(cache.analysis_for("key", "other").is_none());
	}
}
