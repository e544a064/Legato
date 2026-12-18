use std::collections::VecDeque;

/// Streaming Catmull-Rom sample-rate converter for stereo frames. Output count
/// is derived directly from the input frame count, so track duration does not
/// drift and the stream can switch tracks at an exact frame boundary.
pub struct CubicResampler {
	src_rate: u32,
	dst_rate: u32,
	buffer: VecDeque<[f32; 2]>,
	base: u64,
	total_in: u64,
	next_out: u64,
	eof: bool,
}

impl CubicResampler {
	pub fn new(src_rate: u32, dst_rate: u32) -> Self {
		Self {
			src_rate: src_rate.max(1),
			dst_rate: dst_rate.max(1),
			buffer: VecDeque::new(),
			base: 0,
			total_in: 0,
			next_out: 0,
			eof: false,
		}
	}

	pub fn output_frames_for(&self, input_frames: u64) -> u64 {
		let numerator = input_frames as u128 * self.dst_rate as u128 + self.src_rate as u128 / 2;
		(numerator / self.src_rate as u128) as u64
	}

	pub fn push(&mut self, frames: &[[f32; 2]], eof: bool, out: &mut Vec<[f32; 2]>) {
		self.buffer.extend(frames.iter().copied());
		self.total_in += frames.len() as u64;
		self.eof |= eof;

		let total_out = self.output_frames_for(self.total_in);
		loop {
			if self.eof {
				if self.next_out >= total_out {
					break;
				}
			} else {
				let needed = (
					(self.next_out as u128 * self.src_rate as u128) / self.dst_rate as u128
				) as u64;
				if needed + 2 >= self.total_in {
					break;
				}
			}
			out.push(self.interpolate(self.next_out));
			self.next_out += 1;

			let next_input = (
				(self.next_out as u128 * self.src_rate as u128) / self.dst_rate as u128
			) as u64;
			let keep_from = next_input.saturating_sub(1);
			while self.base < keep_from && !self.buffer.is_empty() {
				self.buffer.pop_front();
				self.base += 1;
			}
		}
	}

	fn interpolate(&self, output_index: u64) -> [f32; 2] {
		let numerator = output_index as u128 * self.src_rate as u128;
		let input_index = (numerator / self.dst_rate as u128) as i64;
		let fraction = (numerator % self.dst_rate as u128) as f32 / self.dst_rate as f32;
		let last = self.total_in.saturating_sub(1) as i64;
		let fetch = |offset: i64| -> [f32; 2] {
			let index = input_index.saturating_add(offset).clamp(0, last) as u64;
			if index < self.base {
				return self.buffer.front().copied().unwrap_or([0.0, 0.0]);
			}
			self.buffer
			. get((index - self.base) as usize)
			. copied()
			. or_else(|| self.buffer.back().copied())
			. unwrap_or([0.0, 0.0])
		};
		let p0 = fetch(-1);
		let p1 = fetch(0);
		let p2 = fetch(1);
		let p3 = fetch(2);
		[
			cubic(p0[0], p1[0], p2[0], p3[0], fraction),
			cubic(p0[1], p1[1], p2[1], p3[1], fraction),
		]
	}
}

fn cubic(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
	let a = -p0 + 3.0 * p1 - 3.0 * p2 + p3;
	let b = 2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3;
	let c = -p0 + p2;
	0.5 * ((2.0 * p1) + c * t + b * t * t + a * t * t * t)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn input(count: usize) -> Vec<[f32; 2]> {
		(0..count)
		. map(|index| {
			let value = (index as f32 * 0.05).sin();
			[value, -value * 0.5]
		})
		. collect()
	}

	#[test]
	fn produces_exact_output_frame_count() {
		for (src, dst) in [
			(44_100_u32, 48_000_u32),
			(48_000, 44_100),
			(96_000, 48_000),
			(22_050, 48_000),
		] {
			for count in [1_usize, 2, 3, 17, 441, 4096, 5000] {
				let mut resampler = CubicResampler::new(src, dst);
				let mut out = Vec::new();
				resampler.push(&input(count), true, &mut out);
				let expected = (
					(count as u128 * dst as u128 + src as u128 / 2) / src as u128
				) as usize;
				assert_eq!(out.len(), expected, "count={count} src={src} dst={dst}");
			}
		}
	}

	#[test]
	fn chunked_input_matches_single_shot() {
		let frames = input(2000);
		for chunk_size in [1_usize, 7, 64, 511] {
			let mut resampler = CubicResampler::new(44_100, 48_000);
			let mut chunked = Vec::new();
			let mut start = 0;
			while start < frames.len() {
				let end = (start + chunk_size).min(frames.len());
				resampler.push(&frames[start..end], end == frames.len(), &mut chunked);
				start = end;
			}
			let mut single = CubicResampler::new(44_100, 48_000);
			let mut expected = Vec::new();
			single.push(&frames, true, &mut expected);
			assert_eq!(chunked.len(), expected.len());
			for (left, right) in chunked.iter().zip(expected.iter()) {
				assert!((left[0] - right[0]).abs() < 1e-6, "chunk={chunk_size}");
				assert!((left[1] - right[1]).abs() < 1e-6, "chunk={chunk_size}");
			}
		}
	}

	#[test]
	fn constant_signal_stays_constant() {
		let frames = vec![[0.25_f32, -0.75_f32]; 1024];
		let mut resampler = CubicResampler::new(44_100, 48_000);
		let mut out = Vec::new();
		resampler.push(&frames, true, &mut out);
		for frame in &out {
			assert!((frame[0] - 0.25).abs() < 1e-5);
			assert!((frame[1] + 0.75).abs() < 1e-5);
		}
	}

	#[test]
	fn streaming_output_waits_for_lookahead() {
		let mut resampler = CubicResampler::new(44_100, 48_000);
		let mut out = Vec::new();
		resampler.push(&input(100), false, &mut out);
		assert!(out.len() < 110);
		assert!(!out.is_empty());
		let first_len = out.len();
		resampler.push(&input(100), true, &mut out);
		assert!(out.len() > first_len);
	}
}
