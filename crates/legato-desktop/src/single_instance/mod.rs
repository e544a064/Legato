use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "windows")]
use windows as platform;

const ACTIVATION_GRACE: Duration = Duration::from_secs(3);
const RETRY_INTERVAL: Duration = Duration::from_millis(25);

pub(crate) enum InstanceClaim {
	Owner(SingleInstance),
	Activated,
}

pub(crate) struct SingleInstance {
	inner: platform::SingleInstance,
}

pub(crate) struct ActivationListener(platform::ActivationListener);

impl SingleInstance {
	pub(crate) fn activation_listener(&self) -> Option<ActivationListener> {
		self
		. inner
		. activation_listener()
		. map(ActivationListener)
	}
}

impl ActivationListener {
	pub(crate) fn wait(&self) -> bool {
		self.0.wait()
	}
}

pub(crate) fn claim(data_dir: &Path) -> Result<InstanceClaim> {
	let canonical = canonical_data_dir(data_dir);
	let deadline = Instant::now() + ACTIVATION_GRACE;
	loop {
		let owner = (
			platform::try_acquire(&canonical)
			. with_context(|| format!(
				"could not check running Legato instances for {}",
				canonical.display(),
			))?
		);
		if let Some(inner) = owner {
			return Ok(InstanceClaim::Owner(SingleInstance { inner }));
		}
		match platform::activate_existing(&canonical) {
			Ok(()) => return Ok(InstanceClaim::Activated),
			Err(error) if Instant::now() < deadline => {
				log::debug!("waiting to hand off to the running Legato instance: {error}");
				std::thread::sleep(RETRY_INTERVAL);
			}
			Err(error) => {
				return Err(error).with_context(|| format!(
					"another Legato instance owns {} but could not be activated",
					canonical.display(),
				));
			}
		}
	}
}

fn canonical_data_dir(data_dir: &Path) -> PathBuf {
	if let Err(error) = fs::create_dir_all(data_dir) {
		log::warn!(
			"could not create the data folder {}: {error}",
			data_dir.display(),
		);
	}
	fs::canonicalize(data_dir).unwrap_or_else(|error| {
		log::warn!(
			"could not resolve the data folder {}: {error}",
			data_dir.display(),
		);
		std::path::absolute(data_dir).unwrap_or_else(|_| data_dir.to_path_buf())
	})
}

fn fnv1a64(bytes: &[u8]) -> u64 {
	let mut hash = 0xcbf2_9ce4_8422_2325_u64;
	for byte in bytes {
		hash ^= *byte as u64;
		hash = hash.wrapping_mul(0x0100_0000_01b3);
	}
	hash
}
