use std::path::Path;

fn main() {
    assert_eq!(
        std::env::var("TARGET").unwrap(),
        "x86_64-pc-windows-msvc",
        "Gate 0 requires Windows x64 MSVC"
    );
    let native = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native-audio");
    let lib = native.join("mpv.lib");
    println!("cargo:rerun-if-changed={}", lib.display());
    assert!(lib.is_file(), "Run scripts/prepare-mpv.ps1 first");
    println!("cargo:rustc-link-search=native={}", native.display());
    // Let the process verify and preload the exact DLL before our first mpv call.
    // Resolve static imports only in the executable directory and System32.
    println!("cargo:rustc-link-arg=/DEPENDENTLOADFLAG:0xA00");
    println!("cargo:rustc-link-lib=delayimp");
    println!("cargo:rustc-link-arg=/DELAYLOAD:libmpv-2.dll");
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles);
    slint_build::compile_with_config("ui/app.slint", config)
        .expect("prepare Inter with scripts/prepare-ui.ps1");
}
