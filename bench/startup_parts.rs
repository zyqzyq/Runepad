// Run in a source copy in place of main. See docs/validation/footprint.md.
fn main() {
    use component::highlighter::LanguageRegistry;
    use std::hint::black_box;

    let start = Instant::now();
    #[cfg(added_tools)]
    desk::register();
    #[cfg(not(added_tools))]
    black_box(std::sync::LazyLock::force(LanguageRegistry::singleton()));
    let ns = start.elapsed().as_nanos();
    let registry = LanguageRegistry::singleton();
    let names = registry.languages();
    let bytes: usize = names
        .iter()
        .map(|k| registry.language(k).unwrap().highlights.len())
        .sum();
    print!("{} {} {}", ns, names.len(), bytes);

    #[cfg(added_tools)]
    {
        // Batch tiny operations. The timings include destruction, not event dispatch.
        fn sample<T>(create: impl Fn() -> T) -> (usize, u128) {
            let start = Instant::now();
            for _ in 0..4096 {
                drop(black_box(create()));
            }
            (std::mem::size_of::<T>(), start.elapsed().as_nanos())
        }
        let (size, ns) = sample(explore::Explore::default);
        let (psize, pns) = sample(previewer::Previewer::default);
        let (_, controls) = sample(|| {
            (
                KeyBinding::new("ctrl-shift-f", ui::CrossSearch, Some("Runepad")),
                MenuItem::action("Find in Files…", ui::CrossSearch),
            )
        });
        print!(" {size} {ns} {psize} {pns} {controls}");

        for (language, text) in [
            ("sql", "SELECT a FROM t WHERE a = 1;\n"),
            ("bash", "echo hello\n"),
            ("go", "package main\nfunc main() {}\n"),
            ("java", "class Test {}\n"),
            ("xml", "<root/>\n"),
            ("ini", "[a]\nb=c\n"),
            ("properties", "a=b\n"),
        ] {
            if !registry.language(language).unwrap().has_grammar() {
                // Keep column positions comparable with earlier grammar-enabled probes.
                print!(" NA NA");
                continue;
            }
            let rope = Rope::from(text);
            let start = Instant::now();
            let mut syntax = component::highlighter::SyntaxHighlighter::new(language);
            let created = start.elapsed().as_nanos();
            let valid = syntax.update(None, &rope, None);
            let total = start.elapsed().as_nanos();
            assert!(valid && syntax.tree().is_some());
            assert_eq!(syntax.language().as_ref(), language);
            print!(" {created} {total}");
        }
    }
    println!();
}
