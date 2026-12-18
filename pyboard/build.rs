#[path = "../src/module_files.rs"]
mod module_files;

use std::{env, fmt::Write, fs, path::PathBuf};

fn embed_modules() {
    println!("cargo:rerun-if-env-changed=MPY_MODULE_DIR");
    let mut generated = String::from("&[\n");
    if let Some(root) = env::var_os("MPY_MODULE_DIR") {
        let root = fs::canonicalize(root).expect("MPY_MODULE_DIR must point to a directory");
        println!("cargo:rerun-if-changed={}", root.display());
        let files = module_files::discover(&root).expect("cannot index bytecode module directory");
        for (name, file) in files {
            let path = file.path.to_str().expect("module path must be UTF-8");
            println!("cargo:rerun-if-changed={path}");
            writeln!(generated, "    mpy_run::ModuleImage {{ name: {name:?}, bytecode: include_bytes!({path:?}), package: {} }},", file.package).unwrap();
        }
    }
    generated.push_str("]\n");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("modules.rs"), generated).expect("cannot generate module registry");
}

fn main() {
    println!("cargo:rerun-if-env-changed=MPY_FILE");
    println!("cargo:rerun-if-env-changed=MPY_RAM_BASE");
    let bytecode =
        fs::canonicalize(env::var_os("MPY_FILE").expect("set MPY_FILE to a stock .mpy file"))
            .expect("MPY_FILE must point to an existing file");
    println!("cargo:rerun-if-changed={}", bytecode.display());
    println!("cargo:rustc-env=MPY_FILE={}", bytecode.display());
    embed_modules();

    let dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    match (cfg!(feature = "flash"), cfg!(feature = "ram-probe")) {
        (true, false) => {
            println!("cargo:rerun-if-changed=memory.x");
            println!("cargo:rustc-link-search={}", dir.display());
            println!("cargo:rustc-link-arg=-Tlink.x");
        }
        (false, true) => {
            let base = env::var("MPY_RAM_BASE")
                .expect("set MPY_RAM_BASE to the PyBoard RAM buffer address");
            let hex = base
                .strip_prefix("0x")
                .expect("MPY_RAM_BASE must be hexadecimal");
            let base = u32::from_str_radix(hex, 16).expect("invalid MPY_RAM_BASE");
            assert!(base & 7 == 0 && base >= 0x2000_0000);
            println!("cargo:rerun-if-changed=ram.x");
            println!("cargo:rustc-link-arg=--defsym=RAM_BASE={base:#x}");
            println!("cargo:rustc-link-arg=-T{}", dir.join("ram.x").display());
        }
        _ => panic!("enable exactly one of flash and ram-probe"),
    }
}
