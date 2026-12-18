use std::collections::HashMap;
use std::sync::Mutex;

pub trait SecretStore: Send + Sync {
	fn get(&self, key: &str) -> Result<Option<String>, String>;
	fn set(&self, key: &str, value: &str) -> Result<(), String>;
	fn delete(&self, key: &str) -> Result<(), String>;
}

/// Stores WebDAV passwords in the operating system credential store.
pub struct KeyringStore {
	service: String,
}

impl KeyringStore {
	pub fn new(service: &str) -> Self {
		Self {
			service: service.to_string(),
		}
	}

	fn entry(&self, key: &str) -> Result<keyring::Entry, String> {
		keyring::Entry::new(&self.service, key)
		. map_err(|error| format!("credential store unavailable: {error}"))
	}
}

impl SecretStore for KeyringStore {
	fn get(&self, key: &str) -> Result<Option<String>, String> {
		match self.entry(key)?.get_password() {
			Ok(value) => Ok(Some(value)),
			Err(keyring::Error::NoEntry) => Ok(None),
			Err(error) => Err(format!("could not read the credential store: {error}")),
		}
	}

	fn set(&self, key: &str, value: &str) -> Result<(), String> {
		self
		. entry(key)?
		. set_password(value)
		. map_err(|error| format!("could not save to the credential store: {error}"))
	}

	fn delete(&self, key: &str) -> Result<(), String> {
		match self.entry(key)?.delete_credential() {
			Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
			Err(error) => Err(format!("could not remove the credential: {error}")),
		}
	}
}

/// In-memory credential store used by tests and headless sessions.
#[derive(Default)]
pub struct MemorySecretStore {
	values: Mutex<HashMap<String, String>>,
}

impl MemorySecretStore {
	pub fn new() -> Self {
		Self::default()
	}

	pub fn with_entry(key: &str, value: &str) -> Self {
		let mut values = HashMap::new();
		values.insert(key.to_string(), value.to_string());
		Self {
			values: Mutex::new(values),
		}
	}

	fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
		self.values.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
	}
}

impl SecretStore for MemorySecretStore {
	fn get(&self, key: &str) -> Result<Option<String>, String> {
		Ok(self.lock().get(key).cloned())
	}

	fn set(&self, key: &str, value: &str) -> Result<(), String> {
		self.lock().insert(key.to_string(), value.to_string());
		Ok(())
	}

	fn delete(&self, key: &str) -> Result<(), String> {
		self.lock().remove(key);
		Ok(())
	}
}

pub fn remote_secret_key(server_id: &str) -> String {
	format!("remote:{server_id}")
}
