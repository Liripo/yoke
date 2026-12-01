use std::{fs, path::Path};

use anyhow::Result;
use nsh_core::element::description::SetDescription;
use nsh_platform_tui::AppOptions;

fn main() -> Result<()> {
    let project = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut sets = AppOptions::default().ui_sets;
    sets.push(yoke::registry());
    let sets: Vec<_> = sets.iter().map(SetDescription::from).collect();
    let tokens = nsh_bundler::theme_tokens(project)?;
    let files = nsh_js::type_definitions(&sets)
        .into_iter()
        .chain(nsh_bundler::type_definitions())
        .chain([(
            "nsh/tokens.d.ts".into(),
            nsh_bundler::tokens_declaration(&tokens),
        )]);

    let output = project.join(".nsh");
    let types = output.join("types");
    for (name, contents) in files {
        let path = types.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, contents)?;
    }
    fs::write(output.join("tsconfig.json"), nsh_bundler::TSCONFIG_BASE)?;
    Ok(())
}
