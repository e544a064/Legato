use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::documents::{DocumentProvider, ReadSeek};

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::{Hint, ProbeResult};
use symphonia::core::units::{Time, TimeBase};

use super::http_source::{HttpRangeSource, SharedHttpSource};

pub enum MediaInput {
	File { path: std::path::PathBuf },
	Document { uri: String, provider: Arc<dyn DocumentProvider> },
	Http { url: String, username: Option<String>, password: Option<String> },
}

struct DocumentSource {
	inner: Box<dyn ReadSeek>,
	seekable: bool,
	byte_len: Option<u64>,
}

impl Read for DocumentSource {
	fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
		self.inner.read(buf)
	}
}

impl Seek for DocumentSource {
	fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
		self.inner.seek(pos)
	}
}

impl MediaSource for DocumentSource {
	fn is_seekable(&self) -> bool {
		self.seekable
	}

	fn byte_len(&self) -> Option<u64> {
		self.byte_len
	}
}

pub struct TrackDecoder {
	format: Box<dyn FormatReader>,
	decoder: Box<dyn Decoder>,
	track_id: u32,
	sample_rate: u32,
	time_base: Option<TimeBase>,
	http_source: Option<Arc<Mutex<HttpRangeSource>>>,
	duration_ms: Option<u64>,
	total_frames: Option<u64>,
	remaining_frames: Option<u64>,
	skip_frames: u64,
	eof: bool,
}

impl TrackDecoder {
	pub fn open(input: &MediaInput, name_hint: &str, start_ms: u64) -> Result<Self, String> {
		let (source, extension, http_source): (
			Box<dyn MediaSource>,
			Option<String>,
			Option<Arc<Mutex<HttpRangeSource>>>,
		) = match input {
			MediaInput::File { path } => {
				let file = (
					File::open(path)
					. map_err(|error| format!("could not open {}: {error}", path.display()))?
				);
				(
					Box::new(file),
					extension_of(name_hint).or_else(|| extension_of(&path.to_string_lossy())),
					None,
				)
			}
			MediaInput::Document { uri, provider } => {
				let mut reader = provider.open_document(uri)?;
				let start = reader.stream_position().ok();
				let seekable = start.is_some();
				let byte_len = if seekable { reader.seek(SeekFrom::End(0)).ok() } else { None };
				if let Some(start) = start {
					let _ = reader.seek(SeekFrom::Start(start));
				}
				let source = DocumentSource {
					inner: reader,
					seekable,
					byte_len,
				};
				(
					Box::new(source),
					extension_of(name_hint),
					None,
				)
			}
			MediaInput::Http { url, username, password } => {
				let source = HttpRangeSource::new(url, username.as_deref(), password.as_deref())?;
				let source = Arc::new(Mutex::new(source));
				(
					Box::new(SharedHttpSource::new(source.clone())),
					extension_of(name_hint).or_else(|| extension_of(url)),
					Some(source),
				)
			}
		};

		let stream = (
			MediaSourceStream::new(source, MediaSourceStreamOptions { buffer_len: 128 * 1024 })
		);
		let mut hint = Hint::new();
		if let Some(extension) = extension.as_deref() {
			hint.with_extension(extension);
		}
		let format_options = FormatOptions {
			enable_gapless: true,
			..Default::default()
		};
		let ProbeResult { format, .. } = (
			symphonia::default::get_probe()
			. format(&hint, stream, &format_options, &MetadataOptions::default())
			. map_err(|error| format!("unsupported or damaged audio file: {error}"))?
		);
		let track = format.default_track().ok_or_else(
			|| "the file has no audio track".to_string(),
		)?;
		let track_id = track.id;
		let params = track.codec_params.clone();
		let time_base = params.time_base;
		let sample_rate = params.sample_rate.ok_or_else(
			|| "the audio track has no sample rate".to_string(),
		)?;
		let decoder = (
			symphonia::default::get_codecs()
			. make(&params, &DecoderOptions::default())
			. map_err(|error| format!("no decoder for this audio format: {error}"))?
		);
		let total_frames = params.n_frames.filter(|frames| *frames > 0);
		let duration_ms = (
			total_frames
			. map(|frames| frames.saturating_mul(1000) / sample_rate.max(1) as u64)
		);
		let mut result = Self {
			format,
			decoder,
			track_id,
			sample_rate,
			time_base,
			http_source,
			duration_ms,
			total_frames,
			remaining_frames: total_frames,
			skip_frames: 0,
			eof: false,
		};
		if start_ms > 0 {
			result.seek_ms(start_ms)?;
		}
		Ok(result)
	}

	fn seek_ms(&mut self, start_ms: u64) -> Result<(), String> {
		let time = Time::new(start_ms / 1000, (start_ms % 1000) as f64 / 1000.0);
		let seeked = (
			self.format
			. seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(self.track_id) })
			. map_err(|error| format!("could not seek in the audio stream: {error}"))?
		);
		self.decoder.reset();
		self.eof = false;
		let mut target_frame = start_ms.saturating_mul(self.sample_rate as u64) / 1000;
		if let Some(time_base) = self.time_base {
			let gap_units = seeked.required_ts.saturating_sub(seeked.actual_ts) as f64;
			let gap_seconds = (gap_units * time_base.numer as f64) / time_base.denom.max(1) as f64;
			self.skip_frames = (gap_seconds * self.sample_rate as f64).round().max(0.0) as u64;
			target_frame = (
				seeked.required_ts as u128 * time_base.numer as u128
				* self.sample_rate as u128
				/ time_base.denom as u128
			) as u64;
		}
		self.remaining_frames = (
			self
			. total_frames
			. map(|frames| frames.saturating_sub(target_frame))
		);
		Ok(())
	}

	pub fn sample_rate(&self) -> u32 {
		self.sample_rate
	}

	pub fn duration_ms(&self) -> Option<u64> {
		self.duration_ms
	}

	pub fn switch_to_file(&self, path: &Path) -> Result<(), String> {
		let Some(source) = &self.http_source else {
			return Ok(());
		};
		let mut source = source.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
		source.switch_to_file(path)
	}

	/// Decodes the next packet with audio. Returns false when the stream ends.
	/// Frames are stereo; mono is duplicated and extra channels are dropped.
	pub fn next_chunk(&mut self, out: &mut Vec<[f32; 2]>) -> Result<bool, String> {
		out.clear();
		loop {
			if self.eof {
				return Ok(false);
			}
			if self.remaining_frames == Some(0) {
				self.eof = true;
				return Ok(false);
			}
			let packet = match self.format.next_packet() {
				Ok(packet) => packet,
				Err(SymphoniaError::IoError(error)) if error.kind() == ErrorKind::UnexpectedEof => {
					self.eof = true;
					return Ok(false);
				}
				Err(SymphoniaError::ResetRequired) => {
					self.decoder.reset();
					continue;
				}
				Err(error) => return Err(format!("could not read the audio stream: {error}")),
			};
			if packet.track_id() != self.track_id {
				continue;
			}
			let decoded = match self.decoder.decode(&packet) {
				Ok(decoded) => decoded,
				Err(SymphoniaError::IoError(error)) if error.kind() == ErrorKind::UnexpectedEof => {
					self.eof = true;
					return Ok(false);
				}
				Err(SymphoniaError::IoError(error)) => return Err(format!("could not read audio data: {error}")),
				Err(SymphoniaError::DecodeError(_)) => continue,
				Err(error) => return Err(format!("could not decode audio data: {error}")),
			};
			let spec = *decoded.spec();
			let channels = spec.channels.count();
			if channels == 0 {
				continue;
			}
			let capacity = decoded.capacity() as u64;
			let mut buffer = SampleBuffer::<f32>::new(capacity, spec);
			buffer.copy_interleaved_ref(decoded);
			let samples = buffer.samples();
			let frames = samples.len() / channels;
			let mut start_frame = 0;
			if self.skip_frames > 0 {
				let drop = self.skip_frames.min(frames as u64) as usize;
				self.skip_frames -= drop as u64;
				start_frame = drop;
			}
			if start_frame >= frames {
				continue;
			}
			out.reserve(frames - start_frame);
			for frame in samples[start_frame * channels..].chunks_exact(channels) {
				let (left, right) = if channels == 1 {
					(frame[0], frame[0])
				} else {
					(frame[0], frame[1])
				};
				out.push([left, right]);
			}
			if let Some(remaining) = self.remaining_frames.as_mut() {
				let frames = out.len() as u64;
				if frames >= *remaining {
					out.truncate(*remaining as usize);
					*remaining = 0;
					self.eof = true;
				} else {
					*remaining -= frames;
				}
			}
			return Ok(true);
		}
	}
}

fn extension_of(value: &str) -> Option<String> {
	let trimmed = value.split(['?', '#']).next().unwrap_or(value);
	std::path::Path::new(trimmed)
	. extension()
	. and_then(|extension| extension.to_str())
	. map(|extension| extension.to_ascii_lowercase())
}

#[cfg(test)]
pub(crate) fn write_test_wav(
	path: &std::path::Path,
	sample_rate: u32,
	left: &[f32],
	right: &[f32],
) {
	let frames = left.len().min(right.len());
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
	for index in 0..frames {
		let l = (left[index].clamp(-1.0, 1.0) * 32767.0).round() as i16;
		let r = (right[index].clamp(-1.0, 1.0) * 32767.0).round() as i16;
		bytes.extend_from_slice(&l.to_le_bytes());
		bytes.extend_from_slice(&r.to_le_bytes());
	}
	std::fs::write(path, bytes).unwrap();
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn decodes_wav_and_seeks_accurately() {
		let directory = tempfile::tempdir().unwrap();
		let path = directory.path().join("ramp.wav");
		let frames = 48_000_usize;
		let samples: Vec<f32> = (0..frames).map(|index| index as f32 / frames as f32).collect();
		write_test_wav(&path, 48_000, &samples, &samples);

		let input = MediaInput::File { path: path.clone() };
		let mut decoder = TrackDecoder::open(&input, "ramp.wav", 0).unwrap();
		assert_eq!(decoder.sample_rate(), 48_000);
		assert_eq!(decoder.duration_ms(), Some(1000));
		let mut chunk = Vec::new();
		let mut total = 0_usize;
		while decoder.next_chunk(&mut chunk).unwrap() {
			total += chunk.len();
		}
		assert_eq!(total, frames);

		let mut sought = TrackDecoder::open(&input, "ramp.wav", 500).unwrap();
		let mut first = Vec::new();
		assert!(sought.next_chunk(&mut first).unwrap());
		assert!(!first.is_empty());
		let expected = 500.0 / 1000.0;
		assert!((first[0][0] - expected).abs() < 0.01, "first sample was {}", first[0][0]);
	}

	#[test]
	fn compressed_fixtures_decode_trimmed_frames_and_seek() {
		let cases: [(&str, &[u8]); 2] = [
			("tone.mp3", include_bytes!("../../tests/fixtures/gapless_a.mp3")),
			("tone.ogg", include_bytes!("../../tests/fixtures/gapless_a.ogg")),
		];
		for (name, bytes) in cases {
			let directory = tempfile::tempdir().unwrap();
			let path = directory.path().join(name);
			std::fs::write(&path, bytes).unwrap();
			let input = MediaInput::File { path };
			let mut decoder = TrackDecoder::open(&input, name, 0).unwrap();
			assert_eq!(decoder.sample_rate(), 44_100);
			let mut chunk = Vec::new();
			let mut total = 0_usize;
			while decoder.next_chunk(&mut chunk).unwrap() {
				total += chunk.len();
			}
			assert_eq!(total, 11_025, "{name} should drop encoder delay and padding");

			let mut sought = TrackDecoder::open(&input, name, 100).unwrap();
			let mut first = Vec::new();
			assert!(sought.next_chunk(&mut first).unwrap());
			assert!(first.first().is_some_and(|frame| frame[0].abs() > 0.1), "{name} seek");
			assert!(first.last().is_some_and(|frame| frame[0].abs() > 0.1), "{name} seek");
			let mut remaining = first.len();
			while sought.next_chunk(&mut chunk).unwrap() {
				remaining += chunk.len();
			}
			assert!(
				remaining.abs_diff(6_615) <= 1_152,
				"{name} seek remaining frames: {remaining}",
			);
		}
	}

	#[test]
	fn rejects_missing_file_and_unknown_extension() {
		let input = MediaInput::File { path: std::path::PathBuf::from("Z:/does/not/exist.wav") };
		assert!(TrackDecoder::open(&input, "exist.wav", 0).is_err());
	}
}
