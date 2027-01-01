fn main() {
	println!("cargo:rerun-if-changed=resources/icon.ico");
	let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
	#[cfg(windows)]
	if target_os == "windows" {
		compile_windows_resources();
	}
	let _ = target_os;
}

#[cfg(windows)]
fn compile_windows_resources() {
	let mut resource = winresource::WindowsResource::new();
	resource.set_icon("resources/icon.ico");
	resource.set("ProductName", "Legato");
	resource.set("FileDescription", "Legato");
	if let Err(error) = resource.compile() {
		panic!("could not compile Windows resources: {error}");
	}
}
