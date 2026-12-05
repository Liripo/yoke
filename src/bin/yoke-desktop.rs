#[path = "../gui.rs"]
mod gui;

use std::process::ExitCode;

use clap::Parser;

#[derive(Parser)]
#[command(name = "yoke-desktop", version, about = "Open the Yoke desktop app.")]
struct Cli {}

fn main() -> ExitCode {
    #[cfg(windows)]
    yoke::dispatch_windows_sandbox_helper();

    Cli::parse();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("yoke-desktop: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use anyhow::Context;
        use std::{env, path::Path};

        if env::current_dir()? == Path::new("/")
            && let Some(home) = env::var_os("HOME")
        {
            env::set_current_dir(home).context("open the home directory")?;
        }
    }
    gui::run()
}
