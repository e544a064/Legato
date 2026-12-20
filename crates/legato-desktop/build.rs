fn main() {
	println!("cargo:rerun-if-changed=resources/icon.ico");
	#[cfg(windows)]
	compile_windows_resources();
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
