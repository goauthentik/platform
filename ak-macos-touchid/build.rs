use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

// Nothing may be written inside this crate on a no-op build: `tauri dev` watches it and
// rebuilds on any change, and cargo would rerun this script. So SwiftPM builds into
// OUT_DIR, and the generated bridge code is only copied into the Swift sources (where
// SwiftPM needs it) when it changed.
fn main() {
    println!("cargo:rerun-if-changed=src/lib.rs");
    println!("cargo:rerun-if-changed=swift-library/Package.swift");
    println!("cargo:rerun-if-changed=swift-library/Sources");

    let bridge_dir = out_dir().join("bridge");
    swift_bridge_build::parse_bridges(vec!["src/lib.rs"])
        .write_all_concatenated(&bridge_dir, "touchid-lib");
    sync_dir(&bridge_dir, &swift_source_dir().join("generated"));

    let scratch = out_dir().join("swift");
    compile_swift(&scratch);

    println!("cargo:rustc-link-lib=static=TouchIDLibrary");
    println!(
        "cargo:rustc-link-search={}",
        scratch
            .join(if is_release_build() { "release" } else { "debug" })
            .display()
    );

    // The Swift static libraries auto-link the Swift runtime's compatibility libraries
    // (swiftCompatibility51 etc.), which are only found with these search paths.
    let xcode_path = Command::new("xcode-select")
        .arg("--print-path")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|p| p.trim().to_owned())
        .unwrap_or_else(|| "/Applications/Xcode.app/Contents/Developer".to_owned());
    println!(
        "cargo:rustc-link-search={xcode_path}/Toolchains/XcodeDefault.xctoolchain/usr/lib/swift/macosx/"
    );
    println!("cargo:rustc-link-search=/usr/lib/swift");
}

fn compile_swift(scratch: &Path) {
    let mut cmd = Command::new("swift");
    cmd.current_dir(manifest_dir().join("swift-library"))
        .arg("build")
        .arg("--scratch-path")
        .arg(scratch)
        .args(["-Xswiftc", "-import-objc-header", "-Xswiftc"])
        .arg(swift_source_dir().join("bridging-header.h"));
    if is_release_build() {
        cmd.args(["-c", "release"]);
    }

    let output = cmd.output().expect("failed to run swift build");
    if !output.status.success() {
        panic!(
            "swift build failed\nStderr: {}\nStdout: {}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout),
        );
    }
}

/// Copies `from` into `to`, leaving files whose content didn't change untouched.
fn sync_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("failed to create generated dir");
    for entry in fs::read_dir(from).expect("failed to read generated bridge code") {
        let entry = entry.expect("failed to read generated bridge code");
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        if src.is_dir() {
            sync_dir(&src, &dst);
            continue;
        }
        let content = fs::read(&src).expect("failed to read generated bridge code");
        if fs::read(&dst).ok().as_ref() != Some(&content) {
            fs::write(&dst, content).expect("failed to write generated bridge code");
        }
    }
}

fn out_dir() -> PathBuf {
    PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets OUT_DIR"))
}

fn manifest_dir() -> PathBuf {
    PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"))
}

fn is_release_build() -> bool {
    std::env::var("PROFILE").is_ok_and(|p| p == "release")
}

fn swift_source_dir() -> PathBuf {
    manifest_dir().join("swift-library/Sources/TouchIDLibrary")
}
