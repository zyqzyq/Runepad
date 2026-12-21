fn main() {
    #[cfg(windows)]
    {
        // GPUI supplies the process manifest. A second RT_MANIFEST
        // resource makes MSVC fail with CVT1100.
        let icon = "packaging/icons/icon.ico";
        println!("cargo:rerun-if-changed={icon}");
        winresource::WindowsResource::new()
            .set_icon(icon)
            .set("ProductName", "Runepad")
            .set("FileDescription", "Runepad")
            .set("OriginalFilename", "Runepad.exe")
            .compile()
            .expect("Windows resource compiler");
    }
}
