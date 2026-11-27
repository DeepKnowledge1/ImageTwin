fn main() {
    println!("cargo:rerun-if-changed=assets/imagetwin.ico");
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("assets/imagetwin.ico")
        .compile()
        .expect("embed ImageTwin icon");
}
