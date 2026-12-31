use std::io;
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

use super::fnv1a64;

pub(super) struct SingleInstance {
	mutex: HANDLE,
	activation_event: HANDLE,
}

pub(super) struct ActivationListener(HANDLE);

unsafe impl Send for ActivationListener {}

impl ActivationListener {
	pub(super) fn wait(&self) -> bool {
		unsafe { WaitForSingleObject(self.0, INFINITE) == WAIT_OBJECT_0 }
	}
}

impl SingleInstance {
	pub(super) fn activation_listener(&self) -> Option<ActivationListener> {
		Some(ActivationListener(self.activation_event))
	}
}

impl Drop for SingleInstance {
	fn drop(&mut self) {
		unsafe {
			CloseHandle(self.mutex);
			CloseHandle(self.activation_event);
		}
	}
}

fn data_folder_key(data_dir: &Path) -> u64 {
	let normalized = (
		data_dir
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

pub(super) fn try_acquire(data_dir: &Path) -> io::Result<Option<SingleInstance>> {
	let (mutex_name, event_name) = instance_object_names(data_dir);
	let mutex_name = wide(&mutex_name);
	let event_name = wide(&event_name);
	let mutex = unsafe {
		CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr())
	};
	if mutex.is_null() {
		return Err(io::Error::last_os_error());
	}
	let already_running = unsafe { GetLastError() == ERROR_ALREADY_EXISTS };
	if already_running {
		unsafe {
			CloseHandle(mutex);
		}
		return Ok(None);
	}
	let activation_event = unsafe {
		CreateEventW(std::ptr::null(), 0, 0, event_name.as_ptr())
	};
	if activation_event.is_null() {
		let error = io::Error::last_os_error();
		unsafe {
			CloseHandle(mutex);
		}
		return Err(error);
	}
	Ok(Some(SingleInstance {
		mutex,
		activation_event,
	}))
}

pub(super) fn activate_existing(data_dir: &Path) -> io::Result<()> {
	let (_, event_name) = instance_object_names(data_dir);
	let event_name = wide(&event_name);
	unsafe {
		AllowSetForegroundWindow(ASFW_ANY);
	}
	let event = unsafe {
		OpenEventW(EVENT_MODIFY_STATE, 0, event_name.as_ptr())
	};
	if event.is_null() {
		return Err(io::Error::last_os_error());
	}
	let result = unsafe {
		if SetEvent(event) == 0 {
			Err(io::Error::last_os_error())
		} else {
			Ok(())
		}
	};
	unsafe {
		CloseHandle(event);
	}
	result
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::fs;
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

	fn canonical(path: &Path) -> std::path::PathBuf {
		fs::canonicalize(path).unwrap()
	}

	#[test]
	fn instance_lock_is_per_data_folder() {
		let root = temp_dir("lock");
		let first_dir = root.join("first");
		let second_dir = root.join("second");
		fs::create_dir_all(&first_dir).unwrap();
		fs::create_dir_all(&second_dir).unwrap();
		let first_dir = canonical(&first_dir);
		let second_dir = canonical(&second_dir);

		let first = try_acquire(&first_dir).unwrap();
		assert!(first.is_some());
		let duplicate = try_acquire(&first_dir).unwrap();
		assert!(duplicate.is_none());
		let other = try_acquire(&second_dir).unwrap();
		assert!(other.is_some());

		drop(first);
		drop(other);
		let reacquired = try_acquire(&first_dir).unwrap();
		assert!(reacquired.is_some());
		drop(reacquired);
		let _ = fs::remove_dir_all(root);
	}
}
