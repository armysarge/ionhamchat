//! The built-in modem's manifest and versions, compiled in as in the desktop
//! app (src-tauri/build.rs): from `MC_BUNDLE_MANIFEST`, or empty.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=MC_BUNDLE_MANIFEST");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let named = std::env::var("MC_BUNDLE_MANIFEST").ok().filter(|p| !p.is_empty()).map(PathBuf::from);
    let read = |file: PathBuf| {
        println!("cargo:rerun-if-changed={}", file.display());
        std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()))
    };
    let (manifest, build) = match named {
        Some(p) => (read(p.clone()), read(p.with_file_name("BUILD.txt"))),
        None => Default::default(),
    };
    std::fs::write(out.join("bundle-manifest.txt"), manifest).expect("write the manifest");
    std::fs::write(out.join("bundle-build.txt"), build).expect("write the versions");
}
