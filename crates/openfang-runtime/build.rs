//! Compiles the macOS screen helper, so it ships inside the one program file.
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=helper/screen.swift");
    let out = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("screen-helper");
    let mac = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos");
    // For the chip and the oldest macOS that the app supports, not for this computer.
    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        _ => "x86_64",
    };
    let built = mac
        && Command::new("swiftc")
            .args(["-O", "-suppress-warnings", "helper/screen.swift"])
            .args(["-target", &format!("{arch}-apple-macosx12.0"), "-o"])
            .arg(&out)
            .status()
            .is_ok_and(|s| s.success());
    if !built {
        if mac {
            println!("cargo:warning=swiftc failed: the screen tools will not work in this build");
        }
        std::fs::write(&out, b"").unwrap();
    }
}
