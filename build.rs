use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=icon.ico");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let resource = out.join("icon.rc");
    let object = out.join("icon.o");
    fs::write(&resource, "1 ICON \"icon.ico\"\n").unwrap();
    assert!(
        Command::new("windres")
            .args(["-F", "pe-x86-64", "-i"])
            .arg(resource)
            .arg("-o")
            .arg(&object)
            .status()
            .expect("failed to start windres")
            .success(),
        "failed to compile BashTab icon"
    );
    println!("cargo:rustc-link-arg={}", object.display());
}
