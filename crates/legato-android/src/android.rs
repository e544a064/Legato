use std::ffi::CString;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::FromRawFd;
use std::os::raw::{c_char, c_int};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use jni::objects::{GlobalRef, JClass, JString, JValue};
use jni::sys::{jboolean, jfloat, jint, jlong, jstring};
use jni::{JNIEnv, JavaVM};
use legato_engine::documents::{
	DocumentEntry,
	DocumentInfo,
	DocumentProvider,
	ReadSeek,
};
use legato_engine::model::{Command, PlaybackStatus};
use legato_engine::{EngineConfig, EngineHandle};
use legato_ui::{
	KeyInput,
	PlatformRequest,
	TouchPhase,
	Ui,
	UiInput,
	UiInsets,
	UiLayout,
	UiScreen,
};
use serde_json::Value;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, KeyEvent, TouchPhase as WinitTouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::platform::android::activity::AndroidApp;
use winit::platform::android::EventLoopBuilderExtAndroid;
use winit::window::{Window, WindowId};

const CACHE_PREFIX: &str = "legato-cache";

static VM: OnceLock<JavaVM> = OnceLock::new();
static BRIDGE_CLASS_REF: OnceLock<GlobalRef> = OnceLock::new();
static ENGINE: OnceLock<EngineHandle> = OnceLock::new();
static BACK_PRESSED: AtomicBool = AtomicBool::new(false);
static DESTROY_REQUESTED: AtomicBool = AtomicBool::new(false);
static LAST_SCREEN: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static TEXT_EVENTS: Mutex<Vec<PendingTextEvent>> = Mutex::new(Vec::new());
static BACK_EVENTS: Mutex<Vec<PendingBackEvent>> = Mutex::new(Vec::new());
static WAKE_PROXY: Mutex<Option<EventLoopProxy<WakeEvent>>> = Mutex::new(None);

struct WakeEvent;

enum PendingBackEvent {
	Started {
		progress: f32,
		touch_x: f32,
		swipe_edge: i32,
	},
	Progressed(f32),
	Cancelled,
	Invoked,
}

fn push_back_event(event: PendingBackEvent) {
	if let Ok(mut events) = BACK_EVENTS.lock() {
		events.push(event);
	}
	if let Ok(guard) = WAKE_PROXY.lock() {
		if let Some(proxy) = guard.as_ref() {
			let _ = proxy.send_event(WakeEvent);
		}
	}
}

enum PendingTextEvent {
	Changed {
		key: String,
		text: String,
		selection_start: usize,
		selection_end: usize,
	},
	Submit {
		key: String,
	},
}

fn screen_code(screen: UiScreen) -> u8 {
	match screen {
		UiScreen::Queue => 0,
		UiScreen::Sources => 1,
		UiScreen::Explorer => 2,
		UiScreen::Settings => 3,
	}
}

fn screen_from_code(code: u8) -> UiScreen {
	match code {
		1 => UiScreen::Sources,
		2 => UiScreen::Explorer,
		3 => UiScreen::Settings,
		_ => UiScreen::Queue,
	}
}

#[link(name = "log")]
unsafe extern "C" {
	fn __android_log_write(priority: c_int, tag: *const c_char, text: *const c_char) -> c_int;
}

fn android_log(priority: c_int, message: &str) {
	let tag = CString::new("Legato").unwrap_or_default();
	let text = CString::new(message).unwrap_or_default();
	unsafe {
		__android_log_write(priority, tag.as_ptr(), text.as_ptr());
	}
}

fn log_error(message: impl AsRef<str>) {
	android_log(6, message.as_ref());
}

fn java_vm() -> Option<&'static JavaVM> {
	VM.get()
}

fn with_java_env<R>(
	callback: impl FnOnce(&mut JNIEnv) -> Result<R, jni::errors::Error>,
) -> Option<R> {
	let vm = java_vm()?;
	let mut guard = vm.attach_current_thread().ok()?;
	let result = callback(&mut guard);
	if matches!(guard.exception_check(), Ok(true)) {
		android_log(6, "cleared a Java exception from a JNI bridge call");
		let _ = guard.exception_describe();
		let _ = guard.exception_clear();
	}
	result.ok()
}

fn bridge_class<'local>(
	env: &mut JNIEnv<'local>,
) -> Result<JClass<'local>, jni::errors::Error> {
	let class = BRIDGE_CLASS_REF.get().ok_or(
		jni::errors::Error::JniCall(jni::errors::JniError::Unknown),
	)?;
	let local = env.new_local_ref(class.as_obj())?;
	Ok(JClass::from(local))
}

fn bridge_string_args<'local>(
	env: &mut JNIEnv<'local>,
	arguments: &[&str],
) -> Result<Vec<JString<'local>>, jni::errors::Error> {
	let mut strings = Vec::with_capacity(arguments.len());
	for argument in arguments {
		strings.push(env.new_string(*argument)?);
	}
	Ok(strings)
}

fn bridge_jvalues<'local, 'args>(
	strings: &'args [JString<'local>],
) -> Vec<JValue<'local, 'args>> {
	strings
	. iter()
	. map(|string| JValue::Object(string.as_ref()))
	. collect()
}

fn bridge_string(
	method: &str,
	signature: &str,
	arguments: &[&str],
) -> Option<String> {
	with_java_env(|env| {
		let strings = bridge_string_args(env, arguments)?;
		let values = bridge_jvalues(&strings);
		let class = bridge_class(env)?;
		let result = env.call_static_method(&class, method, signature, &values)?;
		let object = result.l()?;
		let string = JString::from(object);
		let text = env.get_string(&string)?;
		Ok(String::from(text))
	})
}

fn bridge_bool(method: &str, signature: &str, arguments: &[&str]) -> Option<bool> {
	with_java_env(|env| {
		let strings = bridge_string_args(env, arguments)?;
		let values = bridge_jvalues(&strings);
		let class = bridge_class(env)?;
		env
		. call_static_method(&class, method, signature, &values)?
		. z()
	})
}

fn bridge_void(method: &str, signature: &str, arguments: &[&str]) -> Option<()> {
	with_java_env(|env| {
		let strings = bridge_string_args(env, arguments)?;
		let values = bridge_jvalues(&strings);
		let class = bridge_class(env)?;
		env.call_static_method(&class, method, signature, &values)?;
		Ok(())
	})
}

fn bridge_open_document(uri: &str) -> i32 {
	with_java_env(|env| {
		let argument = env.new_string(uri)?;
		let class = bridge_class(env)?;
		env
		. call_static_method(
			&class,
			"openDocument",
			"(Ljava/lang/String;)I",
			&[JValue::Object(argument.as_ref())],
		)?
		. i()
	})
	. unwrap_or(-1)
}

fn jstring_value(env: &mut JNIEnv, value: &JString) -> Option<String> {
	env.get_string(value).ok().map(String::from)
}

fn return_jstring(env: &mut JNIEnv, value: String) -> jstring {
	env
	. new_string(value)
	. map(|text| text.into_raw())
	. unwrap_or(std::ptr::null_mut())
}

fn fnv1a64(bytes: &[u8]) -> u64 {
	let mut hash = 0xcbf2_9ce4_8422_2325_u64;
	for byte in bytes {
		hash ^= *byte as u64;
		hash = hash.wrapping_mul(0x0100_0000_01b3);
	}
	hash
}

struct AndroidDocuments {
	cache_dir: PathBuf,
}

impl AndroidDocuments {
	fn materialize(&self, uri: &str, mut file: File) -> Result<Box<dyn ReadSeek>, String> {
		if file.stream_position().is_ok() && file.seek(SeekFrom::Start(0)).is_ok() {
			return Ok(Box::new(file));
		}
		let mut bytes = Vec::new();
		file
		. read_to_end(&mut bytes)
		. map_err(|error| format!("could not read document: {error}"))?;
		std::fs::create_dir_all(&self.cache_dir)
		. map_err(|error| format!("could not create document cache: {error}"))?;
		let path = (
			self
			. cache_dir
			. join(format!("saf-{:016x}.bin", fnv1a64(uri.as_bytes())))
		);
		let mut cached = (
			File::create(&path)
			. map_err(|error| format!("could not create document cache file: {error}"))?
		);
		cached
		. write_all(&bytes)
		. map_err(|error| format!("could not cache document: {error}"))?;
		let reader = (
			File::open(&path)
			. map_err(|error| format!("could not open cached document: {error}"))?
		);
		Ok(Box::new(reader))
	}
}

impl DocumentProvider for AndroidDocuments {
	fn list_documents(
		&self,
		tree_uri: &str,
		parent_document_id: &str,
	) -> Result<Vec<DocumentEntry>, String> {
		let response = (
			bridge_string(
				"listDocuments",
				"(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
				&[tree_uri, parent_document_id],
			)
			. ok_or_else(|| "could not list document folder".to_string())?
		);
		let value: Value = (
			serde_json::from_str(&response)
			. map_err(|error| format!("invalid document list response: {error}"))?
		);
		if let Some(error) = value.get("error").and_then(Value::as_str) {
			return Err(error.to_string());
		}
		let array = (
			value
			. as_array()
			. ok_or_else(|| "invalid document list response".to_string())?
		);
		let mut entries = Vec::new();
		for item in array {
			let name = item.get("name").and_then(Value::as_str).unwrap_or("").to_string();
			let document_id = (
				item
				. get("document_id")
				. and_then(Value::as_str)
				. unwrap_or("")
				. to_string()
			);
			let uri = item.get("uri").and_then(Value::as_str).unwrap_or("").to_string();
			if name.is_empty() || document_id.is_empty() || uri.is_empty() {
				continue;
			}
			entries.push(DocumentEntry {
				name,
				document_id,
				uri,
				is_dir: item.get("is_dir").and_then(Value::as_bool).unwrap_or(false),
				size: item.get("size").and_then(Value::as_u64).unwrap_or(0),
				modified_ms: item.get("modified_ms").and_then(Value::as_u64),
			});
		}
		Ok(entries)
	}

	fn root_info(&self, tree_uri: &str) -> Result<DocumentInfo, String> {
		let response = (
			bridge_string(
				"rootInfo",
				"(Ljava/lang/String;)Ljava/lang/String;",
				&[tree_uri],
			)
			. ok_or_else(|| "could not read the selected folder".to_string())?
		);
		let value: Value = (
			serde_json::from_str(&response)
			. map_err(|error| format!("invalid folder response: {error}"))?
		);
		if let Some(error) = value.get("error").and_then(Value::as_str) {
			return Err(error.to_string());
		}
		let name = value.get("name").and_then(Value::as_str).unwrap_or("").to_string();
		let document_id = (
			value
			. get("document_id")
			. and_then(Value::as_str)
			. unwrap_or("")
			. to_string()
		);
		if name.is_empty() || document_id.is_empty() {
			return Err("The selected folder has no name.".to_string());
		}
		Ok(DocumentInfo {
			name,
			document_id,
			size: value.get("size").and_then(Value::as_u64).unwrap_or(0),
			modified_ms: value.get("modified_ms").and_then(Value::as_u64),
		})
	}

	fn fingerprint(&self, uri: &str) -> Result<String, String> {
		let value = (
			bridge_string(
				"documentFingerprint",
				"(Ljava/lang/String;)Ljava/lang/String;",
				&[uri],
			)
			. unwrap_or_default()
		);
		if value.is_empty() {
			Err("could not read document metadata".to_string())
		} else {
			Ok(value)
		}
	}

	fn open_document(&self, uri: &str) -> Result<Box<dyn ReadSeek>, String> {
		let descriptor = bridge_open_document(uri);
		if descriptor < 0 {
			return Err(format!("could not open document: {uri}"));
		}
		let file = unsafe { File::from_raw_fd(descriptor) };
		self.materialize(uri, file)
	}

	fn release_tree(&self, tree_uri: &str) {
		let _ = bridge_void(
			"releaseTree",
			"(Ljava/lang/String;)V",
			&[tree_uri],
		);
	}
}

struct AndroidSecretStore;

impl legato_engine::secrets::SecretStore for AndroidSecretStore {
	fn get(&self, key: &str) -> Result<Option<String>, String> {
		let value = (
			bridge_string(
				"secretGet",
				"(Ljava/lang/String;)Ljava/lang/String;",
				&[key],
			)
			. ok_or_else(|| "credential store unavailable".to_string())?
		);
		if let Some(stored) = value.strip_prefix('1') {
			Ok(Some(stored.to_string()))
		} else if value == "0" {
			Ok(None)
		} else if let Some(detail) = value.strip_prefix('2') {
			if detail.is_empty() {
				Err("could not read the credential store".to_string())
			} else {
				Err(format!("could not read the credential store: {detail}"))
			}
		} else {
			Err("could not read the credential store".to_string())
		}
	}

	fn set(&self, key: &str, value: &str) -> Result<(), String> {
		let success = (
			bridge_bool(
				"secretSet",
				"(Ljava/lang/String;Ljava/lang/String;)Z",
				&[key, value],
			)
			. unwrap_or(false)
		);
		if success {
			Ok(())
		} else {
			Err("could not save to the credential store".to_string())
		}
	}

	fn delete(&self, key: &str) -> Result<(), String> {
		let success = (
			bridge_bool(
				"secretDelete",
				"(Ljava/lang/String;)Z",
				&[key],
			)
			. unwrap_or(false)
		);
		if success {
			Ok(())
		} else {
			Err("could not remove the credential".to_string())
		}
	}
}

fn ensure_engine(app: &AndroidApp) -> EngineHandle {
	if let Some(handle) = ENGINE.get() {
		return handle.clone();
	}
	let base = (
		app
		. internal_data_path()
		. unwrap_or_else(|| PathBuf::from("/data/local/tmp/legato"))
	);
	let data_dir = base.join("legato");
	let cache_dir = base.join(CACHE_PREFIX);
	let _ = std::fs::create_dir_all(&data_dir);
	let _ = std::fs::create_dir_all(&cache_dir);
	let config = EngineConfig {
		data_dir,
		cache_dir: cache_dir.clone(),
		secret_store: Arc::new(AndroidSecretStore),
		documents: Arc::new(AndroidDocuments {
			cache_dir: cache_dir.clone(),
		}),
	};
	let handle = legato_engine::spawn(config, |snapshot| {
		let playing = snapshot.playback.status == PlaybackStatus::Playing;
		let _ = with_java_env(|env| {
			let class = bridge_class(env)?;
			env.call_static_method(
				&class,
				"onPlaybackUpdate",
				"(Z)V",
				&[JValue::Bool(playing as jboolean)],
			)?;
			Ok(())
		});
	});
	let _ = ENGINE.set(handle.clone());
	handle
}

fn playback_snapshot_json() -> String {
	let Some(engine) = ENGINE.get() else {
		return serde_json::json!({
			"status": "stopped",
			"position_ms": 0,
			"duration_ms": 0,
			"title": "Nothing playing",
			"subtitle": "Pick a track to begin",
			"next_title": "Queue is empty",
			"next_subtitle": "",
		})
		. to_string();
	};
	let snapshot = engine.latest();
	let current = snapshot.queue.current();
	let next = snapshot.queue.next();
	let status = match snapshot.playback.status {
		PlaybackStatus::Stopped => "stopped",
		PlaybackStatus::Playing => "playing",
		PlaybackStatus::Paused => "paused",
	};
	serde_json::json!({
		"status": status,
		"position_ms": snapshot.playback.position_ms,
		"duration_ms": snapshot.playback.duration_ms,
		"title": current.map(|entry| entry.track.display_title()).unwrap_or("Nothing playing"),
		"subtitle": current.map(|entry| entry.track.display_subtitle()).unwrap_or("Pick a track to begin"),
		"next_title": next.map(|entry| entry.track.display_title()).unwrap_or("Queue is empty"),
		"next_subtitle": next.map(|entry| entry.track.display_subtitle()).unwrap_or(""),
		"revision": snapshot.revision,
	})
	. to_string()
}

fn media_command(command: &str, value: i64) {
	let Some(engine) = ENGINE.get() else {
		return;
	};
	let status = engine.latest().playback.status;
	match command {
		"play" => {
			if status != PlaybackStatus::Playing {
				engine.send(Command::PlayPause);
			}
		}
		"pause" => {
			if status == PlaybackStatus::Playing {
				engine.send(Command::PlayPause);
			}
		}
		"toggle" => engine.send(Command::PlayPause),
		"next" => engine.send(Command::Next),
		"previous" => engine.send(Command::Previous),
		"seek" => engine.send(Command::Seek {
			position_ms: value.max(0) as u64,
		}),
		"stop" => {
			if status == PlaybackStatus::Playing {
				engine.send(Command::PlayPause);
			}
		}
		_ => {}
	}
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_e544a064_legato_LegatoBridge_nativeInit<'local>(
	env: JNIEnv<'local>,
	class: JClass<'local>,
) {
	if BRIDGE_CLASS_REF.get().is_some() {
		return;
	}
	if let Ok(reference) = env.new_global_ref(class) {
		let _ = BRIDGE_CLASS_REF.set(reference);
	}
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_e544a064_legato_LegatoBridge_nativePlaybackSnapshot<'local>(
	mut env: JNIEnv<'local>,
	_class: JClass<'local>,
) -> jstring {
	return_jstring(&mut env, playback_snapshot_json())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_e544a064_legato_LegatoBridge_nativeMediaCommand<'local>(
	mut env: JNIEnv<'local>,
	_class: JClass<'local>,
	command: JString<'local>,
	value: jlong,
) {
	if let Some(command) = jstring_value(&mut env, &command) {
		media_command(&command, value as i64);
	}
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_e544a064_legato_LegatoBridge_nativeBackPressed<'local>(
	_env: JNIEnv<'local>,
	_class: JClass<'local>,
) {
	BACK_PRESSED.store(true, Ordering::Release);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_e544a064_legato_LegatoBridge_nativeBackStarted<'local>(
	_env: JNIEnv<'local>,
	_class: JClass<'local>,
	progress: jfloat,
	touch_x: jfloat,
	swipe_edge: jint,
) {
	push_back_event(PendingBackEvent::Started {
		progress,
		touch_x,
		swipe_edge,
	});
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_e544a064_legato_LegatoBridge_nativeBackProgressed<'local>(
	_env: JNIEnv<'local>,
	_class: JClass<'local>,
	progress: jfloat,
) {
	push_back_event(PendingBackEvent::Progressed(progress));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_e544a064_legato_LegatoBridge_nativeBackCancelled<'local>(
	_env: JNIEnv<'local>,
	_class: JClass<'local>,
) {
	push_back_event(PendingBackEvent::Cancelled);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_e544a064_legato_LegatoBridge_nativeBackInvoked<'local>(
	_env: JNIEnv<'local>,
	_class: JClass<'local>,
) {
	push_back_event(PendingBackEvent::Invoked);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_e544a064_legato_LegatoBridge_nativeActivityDestroyed<'local>(
	_env: JNIEnv<'local>,
	_class: JClass<'local>,
) {
	DESTROY_REQUESTED.store(true, Ordering::Release);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_e544a064_legato_LegatoBridge_nativeTextChanged<'local>(
	mut env: JNIEnv<'local>,
	_class: JClass<'local>,
	key: JString<'local>,
	text: JString<'local>,
	selection_start: jint,
	selection_end: jint,
) {
	let Some(key) = jstring_value(&mut env, &key) else {
		return;
	};
	let Some(text) = jstring_value(&mut env, &text) else {
		return;
	};
	if let Ok(mut events) = TEXT_EVENTS.lock() {
		events.push(PendingTextEvent::Changed {
			key,
			text,
			selection_start: selection_start.max(0) as usize,
			selection_end: selection_end.max(0) as usize,
		});
	}
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_e544a064_legato_LegatoBridge_nativeTextSubmit<'local>(
	mut env: JNIEnv<'local>,
	_class: JClass<'local>,
	key: JString<'local>,
) {
	let Some(key) = jstring_value(&mut env, &key) else {
		return;
	};
	if let Ok(mut events) = TEXT_EVENTS.lock() {
		events.push(PendingTextEvent::Submit { key });
	}
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_e544a064_legato_LegatoBridge_nativeSafTreePicked<'local>(
	mut env: JNIEnv<'local>,
	_class: JClass<'local>,
	uri: JString<'local>,
) {
	let Some(uri) = jstring_value(&mut env, &uri) else {
		return;
	};
	if let Some(engine) = ENGINE.get() {
		engine.send(Command::AddSafRoot { uri });
	}
}

struct Gpu {
	surface: wgpu::Surface<'static>,
	device: wgpu::Device,
	queue: wgpu::Queue,
	config: wgpu::SurfaceConfiguration,
}

struct AndroidUi {
	engine: EngineHandle,
	window: Option<Arc<Window>>,
	gpu: Option<Gpu>,
	ui: Option<Ui>,
	last_revision: u64,
	last_text_field: String,
	last_text_field_key: String,
	last_text_field_text: String,
	text_field_from_native: bool,
	last_screen: UiScreen,
	last_back_enabled: Option<bool>,
	last_keep_awake: Option<bool>,
}

impl AndroidUi {
	fn new(engine: EngineHandle) -> Self {
		Self {
			engine,
			window: None,
			gpu: None,
			ui: None,
			last_revision: 0,
			last_text_field: "{\"active\":false}".to_string(),
			last_text_field_key: String::new(),
			last_text_field_text: String::new(),
			text_field_from_native: false,
			last_screen: screen_from_code(LAST_SCREEN.load(Ordering::Acquire)),
			last_back_enabled: None,
			last_keep_awake: None,
		}
	}

	fn request_redraw(&self) {
		if let Some(window) = &self.window {
			window.request_redraw();
		}
	}

	fn finish_activity(&self) {
		let _ = bridge_void("finishActivity", "()V", &[]);
	}

	fn create_gpu(window: Arc<Window>) -> Result<Gpu, String> {
		let size = window.inner_size();
		let width = size.width.max(1);
		let height = size.height.max(1);
		let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
			backends: wgpu::Backends::VULKAN | wgpu::Backends::GL,
			..Default::default()
		});
		let surface = (
			instance
			. create_surface(window)
			. map_err(|error| format!("could not create the rendering surface: {error}"))?
		);
		let adapter = (
			pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
				power_preference: wgpu::PowerPreference::LowPower,
				compatible_surface: Some(&surface),
				force_fallback_adapter: false,
			}))
			. ok_or_else(|| "no suitable GPU adapter was found".to_string())?
		);
		let (device, queue) = (
			pollster::block_on(adapter.request_device(
				&wgpu::DeviceDescriptor {
					label: Some("legato device"),
					required_features: wgpu::Features::empty(),
					required_limits: adapter.limits(),
					memory_hints: wgpu::MemoryHints::default(),
				},
				None,
			))
			. map_err(|error| format!("could not create the GPU device: {error}"))?
		);
		let capabilities = surface.get_capabilities(&adapter);
		let format = (
			capabilities
			. formats
			. iter()
			. copied()
			. find(
				|format| matches!(
					format,
					wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm,
				),
			)
			. or_else(|| capabilities.formats.first().copied())
			. ok_or_else(|| "the rendering surface has no supported formats".to_string())?
		);
		let alpha_mode = (
			capabilities
			. alpha_modes
			. iter()
			. copied()
			. find(|mode| *mode == wgpu::CompositeAlphaMode::Opaque)
			. unwrap_or(capabilities.alpha_modes[0])
		);
		let config = wgpu::SurfaceConfiguration {
			usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
			format,
			width,
			height,
			present_mode: wgpu::PresentMode::Fifo,
			desired_maximum_frame_latency: 1,
			alpha_mode,
			view_formats: vec![],
		};
		surface.configure(&device, &config);
		Ok(Gpu {
			surface,
			device,
			queue,
			config,
		})
	}

	fn resume(&mut self, event_loop: &ActiveEventLoop) {
		if self.window.is_some() {
			return;
		}
		let attributes = Window::default_attributes().with_title("Legato");
		let window = match event_loop.create_window(attributes) {
			Ok(window) => Arc::new(window),
			Err(error) => {
				log_error(format!("could not create window: {error}"));
				return;
			}
		};
		let gpu = match Self::create_gpu(window.clone()) {
			Ok(gpu) => gpu,
			Err(error) => {
				log_error(error);
				return;
			}
		};
		let scale = window.scale_factor();
		let snapshot = self.engine.latest();
		let revision = snapshot.revision;
		let format = gpu.config.format;
		if let Some(mut ui) = self.ui.take() {
			ui.recreate_painter(&gpu.device, &gpu.queue, format);
			ui.set_scale_factor(scale);
			ui.set_layout(UiLayout::Mobile);
			ui.set_snapshot(snapshot);
			self.ui = Some(ui);
		} else {
			let mut ui = Ui::new(
				self.engine.clone(),
				snapshot.clone(),
				&gpu.device,
				&gpu.queue,
				format,
				scale,
			);
			ui.set_layout(UiLayout::Mobile);
			ui.restore_screen(self.last_screen);
			ui.set_snapshot(snapshot);
			self.ui = Some(ui);
		}
		if let Some(ui) = self.ui.as_mut() {
			ui.set_keep_awake_supported(true);
		}
		self.last_revision = revision;
		self.window = Some(window.clone());
		self.gpu = Some(gpu);
		self.last_back_enabled = None;
		self.last_keep_awake = None;
		self.update_insets();
		self.sync_text_field();
		self.sync_back_state();
		self.sync_keep_awake();
		window.request_redraw();
	}

	fn suspended(&mut self) {
		if let Some(ui) = self.ui.as_ref() {
			self.last_screen = ui.current_screen();
			LAST_SCREEN.store(screen_code(self.last_screen), Ordering::Release);
		}
		self.gpu = None;
		self.window = None;
		self.last_text_field = "{\"active\":false}".to_string();
		self.last_text_field_key.clear();
		self.last_text_field_text.clear();
		self.last_back_enabled = None;
		self.last_keep_awake = None;
		self.text_field_from_native = false;
		let _ = bridge_void("clearTextField", "()V", &[]);
	}

	fn update_insets(&mut self) {
		let Some(window) = self.window.as_ref() else {
			return;
		};
		let Some(ui) = self.ui.as_mut() else {
			return;
		};
		let raw = (
			bridge_string("safeInsets", "()Ljava/lang/String;", &[])
			. unwrap_or_else(|| "0,0,0,0".to_string())
		);
		let values: Vec<i32> = (
			raw
			. split(',')
			. filter_map(|value| value.trim().parse::<i32>().ok())
			. collect()
		);
		let insets = if values.len() != 4 {
			UiInsets::default()
		} else {
			let scale = window.scale_factor().max(0.25) as f32;
			UiInsets {
				left: values[0].max(0) as f32 / scale,
				top: values[1].max(0) as f32 / scale,
				right: values[2].max(0) as f32 / scale,
				bottom: values[3].max(0) as f32 / scale,
			}
		};
		if ui.set_insets(insets) {
			window.request_redraw();
		}
	}

	fn resize(&mut self, width: u32, height: u32) {
		if width == 0 || height == 0 {
			return;
		}
		let Some(gpu) = self.gpu.as_mut() else {
			return;
		};
		if gpu.config.width != width || gpu.config.height != height {
			gpu.config.width = width;
			gpu.config.height = height;
			gpu.surface.configure(&gpu.device, &gpu.config);
		}
	}

	fn send_input(&mut self, input: UiInput) {
		self.text_field_from_native = matches!(&input, UiInput::TextFieldChanged { .. });
		let mut request_redraw = false;
		if let Some(ui) = self.ui.as_mut() {
			ui.handle_input(input);
			request_redraw = true;
		}
		self.process_platform_requests();
		self.drain_text_events();
		self.sync_text_field();
		self.sync_back_state();
		self.sync_keep_awake();
		if request_redraw {
			self.request_redraw();
		}
	}

	fn sync_back_state(&mut self) {
		let enabled = self.ui.as_ref().is_some_and(Ui::has_back_action);
		if self.last_back_enabled == Some(enabled) {
			return;
		}
		self.last_back_enabled = Some(enabled);
		let flag: jboolean = if enabled { 1 } else { 0 };
		let _ = with_java_env(|env| {
			let class = bridge_class(env)?;
			env.call_static_method(
				&class,
				"setBackCallbackEnabled",
				"(Z)V",
				&[JValue::Bool(flag)],
			)?;
			Ok(())
		});
	}

	fn sync_keep_awake(&mut self) {
		let Some(ui) = self.ui.as_ref() else {
			return;
		};
		let enabled = ui.keep_awake_enabled();
		if self.last_keep_awake == Some(enabled) {
			return;
		}
		self.last_keep_awake = Some(enabled);
		let flag: jboolean = if enabled { 1 } else { 0 };
		let _ = with_java_env(|env| {
			let class = bridge_class(env)?;
			env.call_static_method(
				&class,
				"setKeepScreenOn",
				"(Z)V",
				&[JValue::Bool(flag)],
			)?;
			Ok(())
		});
	}

	fn process_back_events(&mut self) {
		let events = (
			BACK_EVENTS
			. lock()
			. map(|mut events| std::mem::take(&mut *events))
			. unwrap_or_default()
		);
		for event in events {
			match event {
				PendingBackEvent::Started {
					progress,
					touch_x,
					swipe_edge,
				} => {
					let scale = (
						self
						. window
						. as_ref()
						. map(|window| window.scale_factor())
						. unwrap_or(1.0)
						. max(0.25)
					) as f32;
					let touch_x = if touch_x.is_finite() && scale > 0.0 {
						Some(touch_x / scale)
					} else {
						None
					};
					if let Some(ui) = self.ui.as_mut() {
						ui.back_gesture_started(progress, touch_x, swipe_edge);
					}
					self.request_redraw();
				}
				PendingBackEvent::Progressed(progress) => {
					if let Some(ui) = self.ui.as_mut() {
						ui.back_gesture_progressed(progress);
					}
					self.request_redraw();
				}
				PendingBackEvent::Cancelled => {
					if let Some(ui) = self.ui.as_mut() {
						ui.back_gesture_cancelled();
					}
					self.request_redraw();
				}
				PendingBackEvent::Invoked => {
					self.trigger_back();
				}
			}
		}
		self.sync_back_state();
	}

	fn trigger_back(&mut self) {
		let animated = (
			self
			. ui
			. as_mut()
			. is_some_and(|ui| ui.commit_back_gesture() || ui.begin_back_commit())
		);
		if animated {
			self.request_redraw();
		} else {
			let _ = self.handle_back();
		}
	}

	fn process_platform_requests(&mut self) {
		let requests = (
			self
			. ui
			. as_mut()
			. map(Ui::take_platform_requests)
			. unwrap_or_default()
		);
		let mut pasted = None;
		for request in requests {
			match request {
				PlatformRequest::PickSafFolder => {
					let _ = bridge_void("requestSafFolderPicker", "()V", &[]);
				}
				PlatformRequest::PickLocalFolder => {}
				PlatformRequest::ReadClipboard => {
					pasted = bridge_string("readClipboard", "()Ljava/lang/String;", &[]);
				}
				PlatformRequest::WriteClipboard(text) => {
					let _ = bridge_void("writeClipboard", "(Ljava/lang/String;)V", &[&text]);
				}
			}
		}
		if let Some(text) = pasted {
			if !text.is_empty() {
				self.send_input(UiInput::Paste(text));
			}
		}
	}

	fn drain_text_events(&mut self) {
		let events = (
			TEXT_EVENTS
			. lock()
			. map(|mut events| std::mem::take(&mut *events))
			. unwrap_or_default()
		);
		for event in events {
			match event {
				PendingTextEvent::Changed { key, text, selection_start, selection_end } => {
					self.send_input(UiInput::TextFieldChanged {
						key,
						text,
						selection_start,
						selection_end,
					});
				}
				PendingTextEvent::Submit { key } => {
					self.send_input(UiInput::TextFieldSubmit { key });
				}
			}
		}
	}

	fn sync_text_field(&mut self) {
		if self.window.is_none() {
			return;
		}
		let info = self.ui.as_ref().and_then(Ui::focused_text_field);
		let active = info.is_some();
		let key = (
			info
			. as_ref()
			. map(|field| field.key.to_string())
			. unwrap_or_default()
		);
		let text = (
			info
			. as_ref()
			. map(|field| field.text.clone())
			. unwrap_or_default()
		);
		let from_native = self.text_field_from_native;
		self.text_field_from_native = false;
		let activation = (
			self
			. ui
			. as_ref()
			. map(Ui::text_activation)
			. unwrap_or(0)
		);
		let json = match info {
			Some(info) => serde_json::json!({
				"active": true,
				"key": info.key,
				"x": info.x,
				"y": info.y,
				"width": info.width,
				"height": info.height,
				"text": info.text,
				"placeholder": info.placeholder,
				"selection_start": info.selection_start,
				"selection_end": info.selection_end,
				"secret": info.secret,
				"url": info.url,
				"activation": activation,
			})
			. to_string(),
			None => "{\"active\":false}".to_string(),
		};
		if json == self.last_text_field {
			return;
		}
		let native_only = (
			from_native
			&& key == self.last_text_field_key
			&& text == self.last_text_field_text
		);
		self.last_text_field = json.clone();
		self.last_text_field_key = key;
		self.last_text_field_text = text;
		if native_only {
			return;
		}
		if active {
			let _ = bridge_void("setTextFieldInfo", "(Ljava/lang/String;)V", &[&json]);
		} else {
			let _ = bridge_void("clearTextField", "()V", &[]);
		}
	}

	fn sync_engine(&mut self) {
		let snapshot = self.engine.latest();
		if snapshot.revision == self.last_revision {
			return;
		}
		self.last_revision = snapshot.revision;
		if let Some(ui) = self.ui.as_mut() {
			ui.set_snapshot(snapshot);
			if let Some(window) = &self.window {
				window.request_redraw();
			}
		}
	}

	fn render(&mut self) {
		let Some(window) = self.window.clone() else {
			return;
		};
		let Some(gpu) = self.gpu.as_mut() else {
			return;
		};
		let Some(ui) = self.ui.as_mut() else {
			return;
		};
		let frame = match gpu.surface.get_current_texture() {
			Ok(frame) => frame,
			Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
				gpu.surface.configure(&gpu.device, &gpu.config);
				window.request_redraw();
				return;
			}
			Err(wgpu::SurfaceError::Timeout) => {
				window.request_redraw();
				return;
			}
			Err(wgpu::SurfaceError::OutOfMemory) => {
				log_error("the GPU ran out of memory while presenting a frame");
				return;
			}
		};
		let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
		let mut encoder = (
			gpu
			. device
			. create_command_encoder(
				&wgpu::CommandEncoderDescriptor { label: Some("legato frame") },
			)
		);
		ui.paint(
			&gpu.device,
			&gpu.queue,
			&mut encoder,
			&view,
			gpu.config.width,
			gpu.config.height,
		);
		let exit_requested = ui.take_back_exit_requested();
		gpu.queue.submit(Some(encoder.finish()));
		frame.present();
		self.sync_text_field();
		self.sync_back_state();
		self.sync_keep_awake();
		if exit_requested {
			self.finish_activity();
		}
	}

	fn handle_back(&mut self) -> bool {
		let handled = self.ui.as_mut().is_some_and(Ui::handle_back);
		if handled {
			self.request_redraw();
		} else {
			self.finish_activity();
		}
		handled
	}

	fn handle_key(&mut self, event: &KeyEvent) {
		if event.state != ElementState::Pressed {
			return;
		}
		if matches!(&event.logical_key, Key::Named(NamedKey::BrowserBack)) {
			self.trigger_back();
			return;
		}
		let key = match &event.logical_key {
			Key::Named(NamedKey::Backspace) => Some(KeyInput::Backspace),
			Key::Named(NamedKey::Delete) => Some(KeyInput::Delete),
			Key::Named(NamedKey::Enter) => Some(KeyInput::Enter),
			Key::Named(NamedKey::Escape) => Some(KeyInput::Escape),
			Key::Named(NamedKey::Tab) => Some(KeyInput::Tab),
			Key::Named(NamedKey::Space) => Some(KeyInput::Space),
			Key::Named(NamedKey::ArrowUp) => Some(KeyInput::Up),
			Key::Named(NamedKey::ArrowDown) => Some(KeyInput::Down),
			Key::Named(NamedKey::ArrowLeft) => Some(KeyInput::Left),
			Key::Named(NamedKey::ArrowRight) => Some(KeyInput::Right),
			Key::Named(NamedKey::Home) => Some(KeyInput::Home),
			Key::Named(NamedKey::End) => Some(KeyInput::End),
			Key::Character(value) if value == " " => Some(KeyInput::Space),
			Key::Character(value) => Some(KeyInput::Character(value.to_string())),
			_ => None,
		};
		if let Some(key) = key {
			self.send_input(UiInput::Key {
				key,
				ctrl: false,
				shift: false,
				alt: false,
				repeat: false,
			});
		}
	}
}

impl ApplicationHandler<WakeEvent> for AndroidUi {
	fn resumed(&mut self, event_loop: &ActiveEventLoop) {
		self.resume(event_loop);
	}

	fn suspended(&mut self, _event_loop: &ActiveEventLoop) {
		self.suspended();
	}

	fn user_event(&mut self, _event_loop: &ActiveEventLoop, _event: WakeEvent) {
		self.process_back_events();
		self.request_redraw();
	}

	fn window_event(
		&mut self,
		_event_loop: &ActiveEventLoop,
		_window_id: WindowId,
		event: WindowEvent,
	) {
		match event {
			WindowEvent::Resized(size) => {
				self.resize(size.width, size.height);
				self.update_insets();
				if let Some(window) = &self.window {
					window.request_redraw();
				}
			}
			WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
				if let Some(ui) = self.ui.as_mut() {
					ui.set_scale_factor(scale_factor);
				}
				if let Some(window) = self.window.clone() {
					let size = window.inner_size();
					self.resize(size.width, size.height);
					self.update_insets();
					window.request_redraw();
				}
			}
			WindowEvent::RedrawRequested => {
				self.sync_engine();
				self.render();
			}
			WindowEvent::Touch(touch) => {
				let scale = (
					self
					. window
					. as_ref()
					. map(|window| window.scale_factor())
					. unwrap_or(1.0)
					. max(0.25)
				);
				let logical = touch.location.to_logical::<f32>(scale);
				let phase = match touch.phase {
					WinitTouchPhase::Started => TouchPhase::Started,
					WinitTouchPhase::Moved => TouchPhase::Moved,
					WinitTouchPhase::Ended => TouchPhase::Ended,
					WinitTouchPhase::Cancelled => TouchPhase::Cancelled,
				};
				self.send_input(UiInput::Touch {
					phase,
					x: logical.x,
					y: logical.y,
				});
			}
			WindowEvent::KeyboardInput { event, .. } => {
				self.handle_key(&event);
			}
			WindowEvent::Focused(focused) => {
				let message = format!("window focus {focused}");
				let _ = bridge_void("debugLog", "(Ljava/lang/String;)V", &[&message]);
			}
			_ => {}
		}
	}

	fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
		if DESTROY_REQUESTED.swap(false, Ordering::AcqRel) {
			event_loop.exit();
			return;
		}
		if BACK_PRESSED.swap(false, Ordering::AcqRel) {
			self.trigger_back();
		}
		self.sync_engine();
		self.process_platform_requests();
		self.drain_text_events();
		self.process_back_events();
		self.sync_text_field();
		self.sync_back_state();
		self.sync_keep_awake();
		self.update_insets();
		let continuous = (
			self
			. ui
			. as_ref()
			. is_some_and(Ui::needs_continuous_redraw)
		);
		let fast = (
			self
			. ui
			. as_ref()
			. is_some_and(Ui::fast_animation_active)
		);
		if continuous {
			if let Some(window) = &self.window {
				window.request_redraw();
			}
			let frame_ms = if fast { 16 } else { 33 };
			event_loop.set_control_flow(
				ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(frame_ms)),
			);
		} else {
			event_loop.set_control_flow(
				ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(60)),
			);
		}
	}
}

#[unsafe(no_mangle)]
pub fn android_main(app: AndroidApp) {
	let Ok(vm) = (unsafe {
		JavaVM::from_raw(app.vm_as_ptr() as *mut jni::sys::JavaVM)
	}) else {
		return;
	};
	let _ = VM.set(vm);
	DESTROY_REQUESTED.store(false, Ordering::Release);
	BACK_PRESSED.store(false, Ordering::Release);
	if let Ok(mut events) = TEXT_EVENTS.lock() {
		events.clear();
	}
	if let Ok(mut events) = BACK_EVENTS.lock() {
		events.clear();
	}
	let engine = ensure_engine(&app);
	let event_loop = match (
		EventLoop::<WakeEvent>::with_user_event()
		. with_android_app(app)
		. build()
	) {
		Ok(event_loop) => event_loop,
		Err(error) => {
			log_error(format!("could not create the Android event loop: {error}"));
			return;
		}
	};
	if let Ok(mut guard) = WAKE_PROXY.lock() {
		*guard = Some(event_loop.create_proxy());
	}
	event_loop.set_control_flow(ControlFlow::Wait);
	let mut state = AndroidUi::new(engine);
	let _ = event_loop.run_app(&mut state);
}
