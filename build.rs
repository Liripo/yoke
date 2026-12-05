use std::{env, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let entry = "ui/App.tsx";
    println!("cargo:rerun-if-changed={entry}");
    let source = fs::read_to_string(entry)?;
    let code = nsh_bundler::compile_module(entry, &source, &[])?;
    fs::write(output.join("yoke-ui.js"), code)?;

    #[cfg(feature = "gui")]
    if matches!(
        env::var("CARGO_CFG_TARGET_OS").as_deref(),
        Ok("macos" | "linux" | "windows")
    ) {
        bundle_gui(&output)?;
    }
    Ok(())
}

#[cfg(feature = "gui")]
fn bundle_gui(output: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    use nsh_core::element::description::{ExportDescription, ExportKind, SetDescription};

    println!("cargo:rerun-if-changed=ui/desktop");
    println!("cargo:rerun-if-changed=nsh.json");
    let native = SetDescription {
        specifier: "yoke/native".into(),
        exports: vec![
            ExportDescription {
                name: "Conversation".into(),
                kind: ExportKind::Class,
            },
            ExportDescription {
                name: "setAppIcon".into(),
                kind: ExportKind::Function,
            },
            ExportDescription {
                name: "notifyTurnComplete".into(),
                kind: ExportKind::Function,
            },
            ExportDescription {
                name: "reportProgramStatus".into(),
                kind: ExportKind::Function,
            },
        ],
        declarations: String::new(),
        reexported_values: Vec::new(),
        reexported_types: Vec::new(),
        native_values: Vec::new(),
        assets: Vec::new(),
        undocumented: Vec::new(),
    };
    let bundle = nsh_bundler::bundle(&nsh_bundler::BundleOptions {
        entry: "ui/desktop/App.tsx".into(),
        ui_sets: vec![SetDescription::from(&nsh_base::registry()), native],
        ..Default::default()
    })?;
    fs::write(output.join("yoke-desktop.js"), bundle.code)?;
    Ok(())
}
