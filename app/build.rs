// Windows: the app's icon and its version information in the executable.
fn main() {
	println!("cargo:rerun-if-changed=../assets/icon/StrisoLive.ico");
	if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
		return;
	}
	let version = std::env::var("CARGO_PKG_VERSION").expect("the version");
	let mut r = winresource::WindowsResource::new();
	r.set_icon("../assets/icon/StrisoLive.ico")
		.set("ProductName", "Striso Live")
		.set("FileDescription", "Striso Live")
		.set("CompanyName", "Striso")
		.set("ProductVersion", &version)
		.set("FileVersion", &version);
	r.compile().expect("the Windows resources");
}
