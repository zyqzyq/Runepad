fn main() {
    #[cfg(windows)]
    {
        let root = if std::path::Path::new("packaging").is_dir() {
            "packaging"
        } else {
            "../packaging"
        };
        let icon = format!("{root}/icons/icon.ico");
        println!("cargo:rerun-if-changed={icon}");
        winresource::WindowsResource::new()
            .set_icon(&icon)
            .set("ProductName", "Runepad")
            .set("FileDescription", "Runepad")
            .set("OriginalFilename", "Runepad.exe")
            .compile()
            .expect("Windows resource compiler");
    }
}
