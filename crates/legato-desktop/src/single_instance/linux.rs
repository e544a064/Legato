use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::fnv1a64;

const ACTIVATION_TOKEN: &[u8] = b"show\n";
const SOCKET_POLL_INTERVAL: Duration = Duration::from_millis(20);
const ACTIVATION_IO_TIMEOUT: Duration = Duration::from_millis(250);

pub(super) struct SingleInstance {
	_lock_file: File,
	activation_rx: Mutex<Option<Receiver<()>>>,
	stop: Arc<AtomicBool>,
	worker: Option<JoinHandle<()>>,
	socket_path: PathBuf,
}

pub(super) struct ActivationListener {
	receiver: Receiver<()>,
}

impl ActivationListener {
	pub(super) fn wait(&self) -> bool {
		self.receiver.recv().is_ok()
	}
}

impl SingleInstance {
	pub(super) fn activation_listener(&self) -> Option<ActivationListener> {
		let receiver = (
			self
			. activation_rx
			. lock()
			. ok()
			. and_then(|mut receiver| receiver.take())
		);
		receiver.map(|receiver| ActivationListener { receiver })
	}
}

impl Drop for SingleInstance {
	fn drop(&mut self) {
		self.stop.store(true, Ordering::Release);
		if let Some(worker) = self.worker.take() {
			let _ = worker.join();
		}
		if let Err(error) = fs::remove_file(&self.socket_path) {
			if error.kind() != ErrorKind::NotFound {
				log::warn!(
					"could not remove the single-instance socket {}: {error}",
					self.socket_path.display(),
				);
			}
		}
	}
}

fn data_folder_key(data_dir: &Path) -> u64 {
	fnv1a64(data_dir.as_os_str().as_bytes())
}

fn socket_path(app_dir: &Path, data_dir: &Path) -> PathBuf {
	let key = data_folder_key(data_dir);
	app_dir.join(format!("instance-{key:016x}.sock"))
}

fn lock_path(app_dir: &Path, data_dir: &Path) -> PathBuf {
	let key = data_folder_key(data_dir);
	app_dir.join(format!("instance-{key:016x}.lock"))
}

fn runtime_base() -> io::Result<PathBuf> {
	let xdg_runtime = (
		env::var_os("XDG_RUNTIME_DIR")
		. filter(|value| !value.is_empty())
		. map(PathBuf::from)
		. filter(|path| path.is_absolute())
	);
	if let Some(base) = xdg_runtime {
		match app_runtime_dir(&base) {
			Ok(_) => return Ok(base),
			Err(error) => {
				log::warn!(
					"could not use XDG_RUNTIME_DIR {} for single-instance state: {error}",
					base.display(),
				);
			}
		}
	}
	// Fall back to a per-user private directory when the session does not
	// provide a usable XDG_RUNTIME_DIR, for example when launched from a
	// minimal service manager. The directory is validated and restricted.
	let base = env::temp_dir().join(format!("legato-runtime-{}", unsafe {
		libc::geteuid()
	}));
	ensure_private_dir(&base)?;
	Ok(base)
}

fn ensure_private_dir(path: &Path) -> io::Result<()> {
	match fs::DirBuilder::new().mode(0o700).create(path) {
		Ok(()) => {}
		Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
		Err(error) => return Err(error),
	}
	let metadata = fs::symlink_metadata(path)?;
	if !metadata.file_type().is_dir() {
		return Err(io::Error::new(
			ErrorKind::InvalidInput,
			"single-instance runtime path is not a directory",
		));
	}
	let euid = unsafe { libc::geteuid() };
	if metadata.uid() != euid {
		return Err(io::Error::new(
			ErrorKind::PermissionDenied,
			"single-instance runtime directory belongs to another user",
		));
	}
	if metadata.mode() & 0o077 != 0 {
		fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
		let metadata = fs::symlink_metadata(path)?;
		if metadata.mode() & 0o077 != 0 {
			return Err(io::Error::new(
				ErrorKind::PermissionDenied,
				"single-instance runtime directory is accessible to other users",
			));
		}
	}
	Ok(())
}

fn app_runtime_dir(base: &Path) -> io::Result<PathBuf> {
	let dir = base.join("legato");
	ensure_private_dir(&dir)?;
	Ok(dir)
}

fn try_lock_exclusive(file: &File) -> io::Result<bool> {
	loop {
		let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
		if result == 0 {
			return Ok(true);
		}
		let error = io::Error::last_os_error();
		match error.kind() {
			ErrorKind::Interrupted => continue,
			ErrorKind::WouldBlock => return Ok(false),
			_ => return Err(error),
		}
	}
}

fn read_activation(mut stream: UnixStream) -> bool {
	if stream
	. set_read_timeout(Some(ACTIVATION_IO_TIMEOUT))
	. is_err()
	{
		return false;
	}
	let mut buffer = [0_u8; 32];
	let count = match stream.read(&mut buffer) {
		Ok(count) => count,
		Err(_) => return false,
	};
	count == ACTIVATION_TOKEN.len() && &buffer[..count] == ACTIVATION_TOKEN
}

fn accept_loop(
	listener: UnixListener,
	sender: SyncSender<()>,
	stop: Arc<AtomicBool>,
) {
	while !stop.load(Ordering::Acquire) {
		match listener.accept() {
			Ok((stream, _)) => {
				if read_activation(stream) {
					let _ = sender.try_send(());
				}
			}
			Err(error) if error.kind() == ErrorKind::WouldBlock => {
				thread::sleep(SOCKET_POLL_INTERVAL);
			}
			Err(error) if error.kind() == ErrorKind::Interrupted => {}
			Err(error) => {
				log::warn!("single-instance activation listener stopped: {error}");
				break;
			}
		}
	}
}

fn try_acquire_in(base: &Path, data_dir: &Path) -> io::Result<Option<SingleInstance>> {
	let app_dir = app_runtime_dir(base)?;
	let lock_path = lock_path(&app_dir, data_dir);
	let lock_file = (
		OpenOptions::new()
		. read(true)
		. write(true)
		. create(true)
		. open(&lock_path)?
	);
	if !try_lock_exclusive(&lock_file)? {
		return Ok(None);
	}

	let socket_path = socket_path(&app_dir, data_dir);
	match fs::remove_file(&socket_path) {
		Ok(()) => {}
		Err(error) if error.kind() == ErrorKind::NotFound => {}
		Err(error) => return Err(error),
	}
	let listener = UnixListener::bind(&socket_path)?;
	listener.set_nonblocking(true)?;
	let (sender, receiver) = mpsc::sync_channel(1);
	let stop = Arc::new(AtomicBool::new(false));
	let worker_stop = Arc::clone(&stop);
	let worker = (
		thread::Builder::new()
		. name("legato-activation".to_string())
		. spawn(move || accept_loop(listener, sender, worker_stop))
	);
	let worker = match worker {
		Ok(worker) => worker,
		Err(error) => {
			let _ = fs::remove_file(&socket_path);
			return Err(error);
		}
	};
	Ok(Some(SingleInstance {
		_lock_file: lock_file,
		activation_rx: Mutex::new(Some(receiver)),
		stop,
		worker: Some(worker),
		socket_path,
	}))
}

pub(super) fn try_acquire(data_dir: &Path) -> io::Result<Option<SingleInstance>> {
	let base = runtime_base()?;
	try_acquire_in(&base, data_dir)
}

fn activate_existing_in(base: &Path, data_dir: &Path) -> io::Result<()> {
	let app_dir = app_runtime_dir(base)?;
	let path = socket_path(&app_dir, data_dir);
	let mut stream = UnixStream::connect(path)?;
	stream.set_write_timeout(Some(ACTIVATION_IO_TIMEOUT))?;
	stream.write_all(ACTIVATION_TOKEN)?;
	stream.flush()?;
	let _ = stream.shutdown(Shutdown::Both);
	Ok(())
}

pub(super) fn activate_existing(data_dir: &Path) -> io::Result<()> {
	let base = runtime_base()?;
	activate_existing_in(&base, data_dir)
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::time::{SystemTime, UNIX_EPOCH};

	fn temp_dir(label: &str) -> PathBuf {
		let unique = (
			SystemTime::now()
			. duration_since(UNIX_EPOCH)
			. unwrap()
			. as_nanos()
		);
		let path = env::temp_dir().join(format!(
			"legato-instance-test-{label}-{}-{unique}",
			std::process::id(),
		));
		fs::create_dir_all(&path).unwrap();
		path
	}

	fn canonical(path: &Path) -> PathBuf {
		super::super::canonical_data_dir(path)
	}

	#[test]
	fn instance_lock_is_per_data_folder() {
		let runtime = temp_dir("lock");
		let root = temp_dir("data");
		let first_dir = root.join("first");
		let second_dir = root.join("second");
		fs::create_dir_all(&first_dir).unwrap();
		fs::create_dir_all(&second_dir).unwrap();
		let first_dir = canonical(&first_dir);
		let second_dir = canonical(&second_dir);

		let first = try_acquire_in(&runtime, &first_dir).unwrap();
		assert!(first.is_some());
		let duplicate = try_acquire_in(&runtime, &first_dir).unwrap();
		assert!(duplicate.is_none());
		let other = try_acquire_in(&runtime, &second_dir).unwrap();
		assert!(other.is_some());

		drop(first);
		drop(other);
		let reacquired = try_acquire_in(&runtime, &first_dir).unwrap();
		assert!(reacquired.is_some());
		drop(reacquired);

		let _ = fs::remove_dir_all(runtime);
		let _ = fs::remove_dir_all(root);
	}

	#[test]
	fn symlink_alias_uses_the_same_instance() {
		let runtime = temp_dir("symlink-runtime");
		let root = temp_dir("symlink-data");
		let data_dir = root.join("data");
		let alias = root.join("alias");
		fs::create_dir_all(&data_dir).unwrap();
		std::os::unix::fs::symlink(&data_dir, &alias).unwrap();
		let data_dir = canonical(&data_dir);
		let alias = canonical(&alias);
		assert_eq!(data_dir, alias);

		let first = try_acquire_in(&runtime, &data_dir).unwrap();
		assert!(first.is_some());
		let duplicate = try_acquire_in(&runtime, &alias).unwrap();
		assert!(duplicate.is_none());

		drop(first);
		let _ = fs::remove_dir_all(runtime);
		let _ = fs::remove_dir_all(root);
	}

	#[test]
	fn activation_is_delivered_to_the_listener() {
		let runtime = temp_dir("activation-runtime");
		let root = temp_dir("activation-data");
		let data_dir = root.join("data");
		fs::create_dir_all(&data_dir).unwrap();
		let data_dir = canonical(&data_dir);

		let owner = try_acquire_in(&runtime, &data_dir).unwrap().unwrap();
		let listener = owner.activation_listener().unwrap();
		let waiter = thread::spawn(move || listener.wait());
		activate_existing_in(&runtime, &data_dir).unwrap();
		assert!(waiter.join().unwrap());

		drop(owner);
		let _ = fs::remove_dir_all(runtime);
		let _ = fs::remove_dir_all(root);
	}

	#[test]
	fn stale_socket_is_replaced_after_the_previous_owner_drops() {
		let runtime = temp_dir("stale-runtime");
		let root = temp_dir("stale-data");
		let data_dir = root.join("data");
		fs::create_dir_all(&data_dir).unwrap();
		let data_dir = canonical(&data_dir);

		let first = try_acquire_in(&runtime, &data_dir).unwrap().unwrap();
		let app_dir = app_runtime_dir(&runtime).unwrap();
		let path = socket_path(&app_dir, &data_dir);
		drop(first);
		let stale = UnixListener::bind(&path).unwrap();
		drop(stale);
		assert!(path.exists());

		let replacement = try_acquire_in(&runtime, &data_dir).unwrap();
		assert!(replacement.is_some());
		drop(replacement);

		let _ = fs::remove_dir_all(runtime);
		let _ = fs::remove_dir_all(root);
	}
}
