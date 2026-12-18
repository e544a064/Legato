use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use reqwest::StatusCode;
use reqwest::blocking::Client;
use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, RANGE};
use symphonia::core::io::MediaSource;

const WINDOW_BYTES: u64 = 256 * 1024;

static BLOCKING_CLIENT: OnceLock<Client> = OnceLock::new();

pub fn blocking_client() -> Result<Client, String> {
	if let Some(client) = BLOCKING_CLIENT.get() {
		return Ok(client.clone());
	}
	let client = (
		Client::builder()
		. connect_timeout(Duration::from_secs(15))
		. timeout(Duration::from_secs(120))
		. user_agent(format!("Legato/{}", crate::model::APP_VERSION))
		. build()
		. map_err(|error| format!("could not create HTTP client: {error}"))?
	);
	let _ = BLOCKING_CLIENT.set(client.clone());
	Ok(client)
}

/// Seekable HTTP reader using range requests. Each miss fetches one window;
/// sequential decoding is read-ahead through that window.
pub struct HttpRangeSource {
	client: Client,
	url: String,
	username: Option<String>,
	password: Option<String>,
	len: u64,
	pos: u64,
	window_start: u64,
	window: Vec<u8>,
	local: Option<File>,
}

impl HttpRangeSource {
	pub fn new(url: &str, username: Option<&str>, password: Option<&str>) -> Result<Self, String> {
		let client = blocking_client()?;
		let username = username.filter(|value| !value.is_empty()).map(str::to_string);
		let password = password.map(str::to_string);
		let mut source = Self {
			client,
			url: url.to_string(),
			username,
			password,
			len: 0,
			pos: 0,
			window_start: 0,
			window: Vec::new(),
			local: None,
		};
		source.discover()?;
		Ok(source)
	}

	pub fn switch_to_file(&mut self, path: &Path) -> Result<(), String> {
		let mut file = (
			File::open(path)
			. map_err(|error| format!("could not open cached file {}: {error}", path.display()))?
		);
		let length = (
			file
			. metadata()
			. map_err(|error| {
				format!("could not inspect cached file {}: {error}", path.display())
			})?
			. len()
		);
		if length != self.len {
			return Err(format!(
				"cached file size {length} does not match remote size {}",
				self.len,
			));
		}
		file
		. seek(SeekFrom::Start(self.pos))
		. map_err(|error| format!("could not position cached file {}: {error}", path.display()))?;
		self.local = Some(file);
		self.window.clear();
		self.window_start = self.pos;
		Ok(())
	}

	fn authorized(
		&self,
		request: reqwest::blocking::RequestBuilder,
	) -> reqwest::blocking::RequestBuilder {
		match self.username.as_deref() {
			Some(username) => request.basic_auth(username, self.password.as_deref()),
			None => request,
		}
	}

	fn status_error(&self, status: StatusCode) -> String {
		match status {
			StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => format!("the server rejected the credentials (HTTP {})", status.as_u16()),
			StatusCode::NOT_FOUND => "the remote file was not found (HTTP 404)".to_string(),
			_ => format!("the server returned HTTP {}", status.as_u16()),
		}
	}

	fn discover(&mut self) -> Result<(), String> {
		let head = (
			self.authorized(self.client.head(&self.url))
			. send()
			. map_err(|error| format!("could not reach the server: {error}"))?
		);
		if head.status().is_success() {
			if let Some(length) = (
				head
				. headers()
				. get(CONTENT_LENGTH)
				. and_then(|value| value.to_str().ok())
				. and_then(|value| value.parse::<u64>().ok())
			) {
				self.len = length;
				return Ok(());
			}
		} else if (
			head.status() == StatusCode::UNAUTHORIZED
			|| head.status() == StatusCode::FORBIDDEN
		) {
			return Err(self.status_error(head.status()));
		}

		let probe = (
			self.authorized(self.client.get(&self.url))
			. header(RANGE, "bytes=0-0")
			. send()
			. map_err(|error| format!("could not reach the server: {error}"))?
		);
		match probe.status() {
			StatusCode::PARTIAL_CONTENT => {
				let total = (
					probe
					. headers()
					. get(CONTENT_RANGE)
					. and_then(|value| value.to_str().ok())
					. and_then(parse_content_range_total)
				);
				self.len = total.ok_or_else(
					|| "the server did not report the file size".to_string(),
				)?;
				Ok(())
			}
			StatusCode::OK => {
				let bytes = (
					probe
					. bytes()
					. map_err(|error| format!("could not download the remote file: {error}"))?
				);
				self.len = bytes.len() as u64;
				self.window_start = 0;
				self.window = bytes.to_vec();
				Ok(())
			}
			status => Err(self.status_error(status)),
		}
	}

	fn fill_window(&mut self, position: u64) -> io::Result<()> {
		if position >= self.len {
			self.window_start = position;
			self.window.clear();
			return Ok(());
		}
		let end = (position + WINDOW_BYTES - 1).min(self.len.saturating_sub(1));
		let response = (
			self.authorized(self.client.get(&self.url))
			. header(RANGE, format!("bytes={position}-{end}"))
			. send()
			. map_err(
				|error| io::Error::new(
					io::ErrorKind::Other,
					format!("remote read failed: {error}"),
				),
			)?
		);
		let status = response.status();
		if status == StatusCode::PARTIAL_CONTENT {
			let header_total = (
				response
				. headers()
				. get(CONTENT_RANGE)
				. and_then(|value| value.to_str().ok())
				. and_then(parse_content_range_total)
			);
			if let Some(total) = header_total {
				self.len = total;
			}
			let body = (
				response
				. bytes()
				. map_err(
					|error| io::Error::new(
						io::ErrorKind::Other,
						format!("remote read failed: {error}"),
					),
				)?
			);
			self.window_start = position;
			self.window = body.to_vec();
			if self.window.is_empty() {
				self.len = position;
			}
			return Ok(());
		}
		if status == StatusCode::OK {
			let body = (
				response
				. bytes()
				. map_err(
					|error| io::Error::new(
						io::ErrorKind::Other,
						format!("remote read failed: {error}"),
					),
				)?
			);
			self.len = body.len() as u64;
			self.window_start = 0;
			self.window = body.to_vec();
			return Ok(());
		}
		if status == StatusCode::RANGE_NOT_SATISFIABLE {
			self.len = position;
			self.window_start = position;
			self.window.clear();
			return Ok(());
		}
		Err(io::Error::new(io::ErrorKind::Other, self.status_error(status)))
	}

	fn cached_len(&self) -> usize {
		let window_end = self.window_start.saturating_add(self.window.len() as u64);
		if self.pos < self.window_start || self.pos >= window_end {
			0
		} else {
			(self.pos - self.window_start) as usize
		}
	}
}

impl Read for HttpRangeSource {
	fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
		if buf.is_empty() || self.pos >= self.len {
			return Ok(0);
		}
		if let Some(file) = self.local.as_mut() {
			let count = file.read(buf)?;
			self.pos = self.pos.saturating_add(count as u64);
			return Ok(count);
		}
		let window_end = self.window_start.saturating_add(self.window.len() as u64);
		if self.pos < self.window_start || self.pos >= window_end {
			self.fill_window(self.pos)?;
		}
		if self.pos >= self.len {
			return Ok(0);
		}
		let offset = self.cached_len();
		let available = self.window.len().saturating_sub(offset);
		if available == 0 {
			self.fill_window(self.pos)?;
			let offset = self.cached_len();
			let available = self.window.len().saturating_sub(offset);
			if available == 0 {
				return Ok(0);
			}
			let count = buf.len().min(available);
			buf[..count].copy_from_slice(&self.window[offset..offset + count]);
			self.pos += count as u64;
			return Ok(count);
		}
		let count = buf.len().min(available);
		buf[..count].copy_from_slice(&self.window[offset..offset + count]);
		self.pos += count as u64;
		Ok(count)
	}
}

impl Seek for HttpRangeSource {
	fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
		if let Some(file) = self.local.as_mut() {
			let pos = file.seek(from)?;
			self.pos = pos;
			return Ok(pos);
		}
		let target = match from {
			SeekFrom::Start(position) => position as i128,
			SeekFrom::End(offset) => self.len as i128 + offset as i128,
			SeekFrom::Current(offset) => self.pos as i128 + offset as i128,
		};
		if target < 0 {
			return Err(
				io::Error::new(io::ErrorKind::InvalidInput, "seek before start of remote file"),
			);
		}
		self.pos = (target.min(self.len as i128)) as u64;
		Ok(self.pos)
	}
}

impl MediaSource for HttpRangeSource {
	fn is_seekable(&self) -> bool {
		true
	}

	fn byte_len(&self) -> Option<u64> {
		Some(self.len)
	}
}

pub struct SharedHttpSource {
	inner: Arc<Mutex<HttpRangeSource>>,
}

impl SharedHttpSource {
	pub fn new(inner: Arc<Mutex<HttpRangeSource>>) -> Self {
		Self { inner }
	}

	fn lock(&self) -> std::sync::MutexGuard<'_, HttpRangeSource> {
		self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
	}
}

impl Read for SharedHttpSource {
	fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
		self.lock().read(buf)
	}
}

impl Seek for SharedHttpSource {
	fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
		self.lock().seek(from)
	}
}

impl MediaSource for SharedHttpSource {
	fn is_seekable(&self) -> bool {
		self.lock().is_seekable()
	}

	fn byte_len(&self) -> Option<u64> {
		self.lock().byte_len()
	}
}

fn parse_content_range_total(value: &str) -> Option<u64> {
	let (_, total) = value.rsplit_once('/')?;
	if total.trim() == "*" {
		return None;
	}
	total.trim().parse::<u64>().ok()
}
