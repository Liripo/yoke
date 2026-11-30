use std::{env, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let entry = "ui/App.tsx";
    println!("cargo:rerun-if-changed={entry}");
    let source = fs::read_to_string(entry)?;
    let code = nsh_bundler::compile_module(entry, &source, &[])?;
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("yoke-ui.js"),
        code,
    )?;
    Ok(())
}
