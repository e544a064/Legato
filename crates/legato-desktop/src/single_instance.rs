use std::fs;
use std::path::Path;

use windows_sys::Win32::Foundation::{
	CloseHandle,
	ERROR_ALREADY_EXISTS,
	GetLastError,
	HANDLE,
	WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Threading::{
	CreateEventW,
	CreateMutexW,
	EVENT_MODIFY_STATE,
	INFINITE,
	OpenEventW,
	SetEvent,
	WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
	ASFW_ANY,
	AllowSetForegroundWindow,
};

pub(crate) enum InstanceLock {
	Acquired(SingleInstance),
	AlreadyRunning,
}

pub(crate) struct SingleInstance {
	mutex: Option<HANDLE>,
	activation_event: Option<HANDLE>,
}

pub(crate) struct ActivationEvent(HANDLE);

unsafe impl Send for ActivationEvent {}

impl ActivationEvent {
	pub(crate) fn wait(&self) -> bool {
		unsafe { WaitForSingleObject(self.0, INFINITE) == WAIT_OBJECT_0 }
	}
}

impl SingleInstance {
	pub(crate) fn activation_event(&self) -> Option<ActivationEvent> {
		self.activation_event.map(ActivationEvent)
	}
}

impl Drop for SingleInstance {
	fn drop(&mut self) {
		if let Some(mutex) = self.mutex.take() {
			unsafe {
				CloseHandle(mutex);
			}
		}
		if let Some(event) = self.activation_event.take() {
			unsafe {
				CloseHandle(event);
			}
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

fn data_folder_key(data_dir: &Path) -> u64 {
	let _ = fs::create_dir_all(data_dir);
	let canonical = (fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf()));
	let normalized = (
		canonical
		. to_string_lossy()
		. replace('/', "\\")
		. to_lowercase()
	);
	fnv1a64(normalized.as_bytes())
}

fn wide(text: &str) -> Vec<u16> {
	text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn instance_object_names(data_dir: &Path) -> (String, String) {
	let key = data_folder_key(data_dir);
	(
		format!("Local\\Legato.Instance.{key:016x}"),
		format!("Local\\Legato.Show.{key:016x}"),
	)
}

pub(crate) fn acquire(data_dir: &Path) -> InstanceLock {
	let (mutex_name, event_name) = instance_object_names(data_dir);
	let mutex_name = wide(&mutex_name);
	let event_name = wide(&event_name);
	let mutex = unsafe {
		CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr())
	};
	if mutex.is_null() {
		log::warn!("could not create single-instance mutex");
		return InstanceLock::Acquired(SingleInstance {
			mutex: None,
			activation_event: None,
		});
	}
	let already_running = unsafe { GetLastError() == ERROR_ALREADY_EXISTS };
	if already_running {
		unsafe {
			CloseHandle(mutex);
		}
		return InstanceLock::AlreadyRunning;
	}
	let activation_event = unsafe {
		CreateEventW(std::ptr::null(), 0, 0, event_name.as_ptr())
	};
	let activation_event = if activation_event.is_null() {
		log::warn!("could not create single-instance activation event");
		None
	} else {
		Some(activation_event)
	};
	InstanceLock::Acquired(SingleInstance {
		mutex: Some(mutex),
		activation_event,
	})
}

pub(crate) fn activate_existing(data_dir: &Path) {
	let (_, event_name) = instance_object_names(data_dir);
	let event_name = wide(&event_name);
	unsafe {
		AllowSetForegroundWindow(ASFW_ANY);
	}
	let event = unsafe {
		OpenEventW(EVENT_MODIFY_STATE, 0, event_name.as_ptr())
	};
	if event.is_null() {
		return;
	}
	unsafe {
		SetEvent(event);
		CloseHandle(event);
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::time::{SystemTime, UNIX_EPOCH};

	fn temp_dir(label: &str) -> std::path::PathBuf {
		let unique = (
			SystemTime::now()
			. duration_since(UNIX_EPOCH)
			. unwrap()
			. as_nanos()
		);
		let path = std::env::temp_dir().join(format!(
			"legato-instance-test-{label}-{}-{unique}",
			std::process::id(),
		));
		fs::create_dir_all(&path).unwrap();
		path
	}

	#[test]
	fn instance_lock_is_per_data_folder() {
		let root = temp_dir("lock");
		let first_dir = root.join("first");
		let second_dir = root.join("second");
		fs::create_dir_all(&first_dir).unwrap();
		fs::create_dir_all(&second_dir).unwrap();

		let first = acquire(&first_dir);
		assert!(matches!(first, InstanceLock::Acquired(_)));
		let duplicate = acquire(&first_dir);
		assert!(matches!(duplicate, InstanceLock::AlreadyRunning));
		let other = acquire(&second_dir);
		assert!(matches!(other, InstanceLock::Acquired(_)));

		drop(first);
		drop(other);
		let _ = fs::remove_dir_all(root);
	}
}
