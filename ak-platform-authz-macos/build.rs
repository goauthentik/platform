use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

// Nothing may be written inside this crate on a no-op build: `tauri dev` watches it and
// rebuilds on any change, and cargo would rerun this script. So SwiftPM builds into
// OUT_DIR, and the generated bridge code is only copied into the Swift sources (where
// SwiftPM needs it) when it changed.
fn main() -> Result {
    println!("cargo:rerun-if-changed=src/bridge.rs");
    println!("cargo:rerun-if-changed=swift-library/Package.swift");
    println!("cargo:rerun-if-changed=swift-library/Sources");

    let out_dir = PathBuf::from(env::var("OUT_DIR")?);
    let swift_sources = manifest_dir()?.join("swift-library/Sources/TouchIDLibrary");

    let bridge_dir = out_dir.join("bridge");
    swift_bridge_build::parse_bridges(vec!["src/bridge.rs"])
        .write_all_concatenated(&bridge_dir, "touchid-lib");
    sync_dir(&bridge_dir, &swift_sources.join("generated"))?;

    let scratch = out_dir.join("swift");
    compile_swift(&scratch, &swift_sources)?;

    println!("cargo:rustc-link-lib=static=TouchIDLibrary");
    println!(
        "cargo:rustc-link-search={}",
        scratch
            .join(if is_release_build() {
                "release"
            } else {
                "debug"
            })
            .display()
    );

    // The Swift static libraries auto-link the Swift runtime's compatibility libraries
    // (swiftCompatibility51 etc.), which are only found with these search paths.
    let xcode_path = Command::new("xcode-select")
        .arg("--print-path")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map_or_else(
            || "/Applications/Xcode.app/Contents/Developer".to_owned(),
            |p| p.trim().to_owned(),
        );
    println!(
        "cargo:rustc-link-search={xcode_path}/Toolchains/XcodeDefault.xctoolchain/usr/lib/swift/\
         macosx/"
    );
    println!("cargo:rustc-link-search=/usr/lib/swift");
    Ok(())
}

fn compile_swift(scratch: &Path, swift_sources: &Path) -> Result {
    let mut cmd = Command::new("swift");
    cmd.current_dir(manifest_dir()?.join("swift-library"))
        .arg("build")
        .arg("--scratch-path")
        .arg(scratch)
        // Swift Build, the default since Xcode 27, makes the bridge's functions local in release
        // builds, so they can't be linked.
        .args(["--build-system", "native"])
        .args(["-Xswiftc", "-import-objc-header", "-Xswiftc"])
        .arg(swift_sources.join("bridging-header.h"));
    if is_release_build() {
        cmd.args(["-c", "release"]);
    }

    let output = cmd.output()?;
    if !output.status.success() {
        return Err(format!(
            "swift build failed\nStderr: {}\nStdout: {}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout),
        )
        .into());
    }
    Ok(())
}

/// Copies `from` into `to`, leaving files whose content didn't change untouched.
fn sync_dir(from: &Path, to: &Path) -> Result {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        if src.is_dir() {
            sync_dir(&src, &dst)?;
            continue;
        }
        let content = fs::read(&src)?;
        if fs::read(&dst).ok().as_ref() != Some(&content) {
            fs::write(&dst, content)?;
        }
    }
    Ok(())
}

fn manifest_dir() -> Result<PathBuf> {
    Ok(PathBuf::from(env::var("CARGO_MANIFEST_DIR")?))
}

fn is_release_build() -> bool {
    env::var("PROFILE").is_ok_and(|p| p == "release")
}
