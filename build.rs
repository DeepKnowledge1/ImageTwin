fn main() {
    println!("cargo:rustc-check-cfg=cfg(imagetwin_people_model)");
    println!("cargo:rerun-if-changed=assets/yolox_tiny.onnx");
    if std::path::Path::new("assets/yolox_tiny.onnx").is_file() {
        println!("cargo:rustc-cfg=imagetwin_people_model");
    }
    println!("cargo:rerun-if-changed=assets/imagetwin.ico");
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("assets/imagetwin.ico")
        .compile()
        .expect("embed ImageTwin icon");
}
