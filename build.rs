//! Puts the icon into GameHub.exe with Windows' own resource tool. Without that tool
//! the build still works, only the file has no icon in Explorer.
use std::{env, fs, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    let mut tools: Vec<PathBuf> = fs::read_dir("C:/Program Files (x86)/Windows Kits/10/bin").into_iter().flatten().flatten()
        .map(|e| e.path().join("x64/rc.exe")).filter(|p| p.is_file()).collect();
    tools.sort();
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let ico = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("assets/icon.ico");
    let (rc, res) = (out.join("icon.rc"), out.join("icon.res"));
    fs::write(&rc, format!("1 ICON \"{}\"\n", ico.display().to_string().replace('\\', "/"))).unwrap();
    let ok = tools.last().is_some_and(|t| Command::new(t).arg("/nologo").arg("/fo").arg(&res).arg(&rc).status().is_ok_and(|s| s.success()));
    if ok { println!("cargo:rustc-link-arg-bins={}", res.display()) } else { println!("cargo:warning=no rc.exe found, so GameHub.exe gets no icon") }
}
