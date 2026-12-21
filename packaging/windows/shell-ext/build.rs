fn main() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // COM looks up these entry points by name. PRIVATE keeps them in
        // the DLL export table and out of the MSVC import library.
        let exports = concat!(env!("CARGO_MANIFEST_DIR"), "/runepad_context_menu.def");
        println!("cargo:rerun-if-changed={exports}");
        println!("cargo:rustc-link-arg-cdylib=/DEF:{exports}");
    }
}
