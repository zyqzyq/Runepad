fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=../src-tauri/icons/icon.ico");
        winresource::WindowsResource::new()
            .set_icon("../src-tauri/icons/icon.ico")
            .set("ProductName", "Runepad")
            .set("FileDescription", "Runepad GPUI")
            .compile()
            .expect("Windows resource compiler");
    }
}
