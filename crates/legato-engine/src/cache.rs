use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use futures_util::StreamExt;
use tokio::io::AsyncWriteExt;
use tokio::sync::oneshot;

use crate::model::{RemoteConfig, Track, TrackLocator};

pub const MIN_CACHE_LIMIT_MB: u64 = 64;
pub const MAX_CACHE_LIMIT_MB: u64 = 65_536;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheDownloadOutcome {
	Cached,
	Skipped,
	Cancelled,
}

#[derive(Clone, Debug)]
pub struct CacheManager {
	dir: PathBuf,
	limit_bytes: u64,
}

impl CacheManager {
	pub fn new(dir: PathBuf, limit_mb: u64) -> Self {
		Self {
			dir,
			limit_bytes: limit_mb.saturating_mul(1024 * 1024),
		}
	}

	pub fn dir(&self) -> &Path {
		&self.dir
	}

	pub fn set_limit_mb(&mut self, limit_mb: u64) {
		self.limit_bytes = limit_mb.saturating_mul(1024 * 1024);
	}

	pub fn limit_bytes(&self) -> u64 {
		self.limit_bytes
	}

	pub fn set_dir(&mut self, dir: PathBuf) {
		self.dir = dir;
	}

	pub fn ensure_dir(&self) -> Result<(), String> {
		std::fs::create_dir_all(&self.dir)
		. map_err(|error| format!("could not create the cache folder {}: {error}", self.dir.display()))
	}

	pub fn path_for(&self, server_id: &str, url: &str, name: &str) -> PathBuf {
		let extension = (
			Path::new(name)
			. extension()
			. and_then(|value| value.to_str())
			. map(|value| value.to_ascii_lowercase())
			. filter(|value| matches!(value.as_str(), "flac" | "mp3" | "oga" | "ogg" | "wav"))
			. unwrap_or_else(|| "bin".to_string())
		);
		let key = format!("{server_id}|{url}");
		self.dir.join(format!("{:016x}.{extension}", fnv1a64(key.as_bytes())))
	}

	pub fn cached_path(&self, track: &Track) -> Option<PathBuf> {
		let TrackLocator::WebDav { server_id, url } = &track.locator else {
			return None;
		};
		let path = self.path_for(server_id, url, &track.name);
		if path.is_file() { Some(path) } else { None }
	}

	pub fn stats(&self) -> (u64, usize) {
		let Ok(entries) = std::fs::read_dir(&self.dir) else {
			return (0, 0);
		};
		let mut used = 0_u64;
		let mut count = 0_usize;
		for entry in entries.flatten() {
			let Ok(metadata) = entry.metadata() else {
				continue;
			};
			if !metadata.is_file() {
				continue;
			}
			let name = entry.file_name();
			if name.to_string_lossy().contains(".part") {
				continue;
			}
			used = used.saturating_add(metadata.len());
			count += 1;
		}
		(used, count)
	}

	pub fn cleanup_partials(&self) {
		let Ok(entries) = std::fs::read_dir(&self.dir) else {
			return;
		};
		for entry in entries.flatten() {
			if entry.file_name().to_string_lossy().contains(".part") {
				let _ = std::fs::remove_file(entry.path());
			}
		}
	}

	/// Removes least recently modified cached files until the cache fits its
	/// limit. Protected paths (the playing track and prefetched lookahead) are
	/// never removed.
	pub fn prune(&self, keep: &HashSet<PathBuf>) -> Result<(), String> {
		let entries = (
			std::fs::read_dir(&self.dir)
			. map_err(|error| format!("could not read the cache folder: {error}"))?
		);
		let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
		for entry in entries.flatten() {
			let Ok(metadata) = entry.metadata() else {
				continue;
			};
			if !metadata.is_file() || entry.file_name().to_string_lossy().contains(".part") {
				continue;
			}
			let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
			files.push((entry.path(), metadata.len(), modified));
		}
		let mut used: u64 = files.iter().map(|(_, len, _)| *len).sum();
		if used <= self.limit_bytes {
			return Ok(());
		}
		files.sort_by_key(|(_, _, modified)| *modified);
		for (path, len, _) in files {
			if used <= self.limit_bytes {
				break;
			}
			if keep.contains(&path) {
				continue;
			}
			if std::fs::remove_file(&path).is_ok() {
				used = used.saturating_sub(len);
			}
		}
		Ok(())
	}

	pub fn touch_cached(&self, path: &Path) {
		if let Ok(file) = std::fs::OpenOptions::new().write(true).open(path) {
			let _ = file.set_modified(SystemTime::now());
		}
	}
}

fn fnv1a64(bytes: &[u8]) -> u64 {
	let mut hash = 0xcbf2_9ce4_8422_2325_u64;
	for byte in bytes {
		hash ^= *byte as u64;
		hash = hash.wrapping_mul(0x0100_0000_01b3);
	}
	hash
}

pub async fn download_to_cache(
	remote: &RemoteConfig,
	password: &str,
	track: &Track,
	destination: &Path,
	max_bytes: Option<u64>,
	mut cancel: Option<oneshot::Receiver<()>>,
) -> Result<CacheDownloadOutcome, String> {
	let TrackLocator::WebDav { url, .. } = &track.locator else {
		return Err("only WebDAV tracks can be cached".to_string());
	};
	let client = (
		reqwest::Client::builder()
		. connect_timeout(Duration::from_secs(15))
		. timeout(Duration::from_secs(600))
		. user_agent(format!("Legato/{}", crate::model::APP_VERSION))
		. build()
		. map_err(|error| format!("could not create HTTP client: {error}"))?
	);
	let mut request = client.get(url);
	if !remote.username.is_empty() {
		request = request.basic_auth(&remote.username, Some(password));
	}
	let response = request.send().await.map_err(|error| format!("cache download failed: {error}"))?;
	if !response.status().is_success() {
		return Err(format!("cache download failed with HTTP {}", response.status().as_u16()));
	}
	if (
		max_bytes
		. is_some_and(|max| response.content_length().is_some_and(|length| length > max))
	) {
		return Ok(CacheDownloadOutcome::Skipped);
	}
	if let Some(parent) = destination.parent() {
		tokio::fs::create_dir_all(parent)
		. await
		. map_err(|error| format!("could not create the cache folder: {error}"))?;
	}
	let extension = (
		destination
		. extension()
		. and_then(|value| value.to_str())
		. unwrap_or("part")
	);
	let temp_path = destination.with_extension(
		format!("{extension}.part-{}", uuid::Uuid::new_v4()),
	);
	let mut file = (
		tokio::fs::File::create(&temp_path)
		. await
		. map_err(|error| format!("could not create the cache file: {error}"))?
	);
	let mut stream = response.bytes_stream();
	let result: Result<CacheDownloadOutcome, String> = async {
		let mut written = 0_u64;
		loop {
			let next = match cancel.as_mut() {
				Some(receiver) => {
					tokio::select! {
						biased;
						_ = &mut *receiver => {
							drop(file);
							let _ = tokio::fs::remove_file(&temp_path).await;
							return Ok(CacheDownloadOutcome::Cancelled);
						}
						chunk = stream.next() => chunk,
					}
				}
				None => stream.next().await,
			};
			let Some(chunk) = next else {
				break;
			};
			let chunk = chunk.map_err(|error| format!("cache download failed: {error}"))?;
			let next_written = written.saturating_add(chunk.len() as u64);
			if max_bytes.is_some_and(|max| next_written > max) {
				drop(file);
				let _ = tokio::fs::remove_file(&temp_path).await;
				return Ok(CacheDownloadOutcome::Skipped);
			}
			written = next_written;
			file
			. write_all(&chunk)
			. await
			. map_err(|error| format!("could not write the cache file: {error}"))?;
		}
		file.flush().await.map_err(|error| format!("could not write the cache file: {error}"))?;
		drop(file);
		if tokio::fs::try_exists(destination).await.unwrap_or(false) {
			let _ = tokio::fs::remove_file(destination).await;
		}
		tokio::fs::rename(&temp_path, destination)
		. await
		. map_err(|error| format!("could not finalize the cache file: {error}"))?;
		Ok(CacheDownloadOutcome::Cached)
	}
	. await;
	if result.is_err() {
		let _ = tokio::fs::remove_file(&temp_path).await;
	}
	result
}
