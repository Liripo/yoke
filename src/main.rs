mod gui;
mod tui;
#[cfg(any(feature = "tui-dev", all(target_os = "macos", feature = "gui-dev")))]
mod ui_dev;

use std::{
    env,
    io::{self, IsTerminal, Read, Write},
    path::PathBuf,
    process::ExitCode,
};

use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Parser, Subcommand};
use serde_json::json;
use url::Url;
use yoke::{
    agent::{Agent, AgentProgress},
    config::load_provider_config,
    permissions::Permissions,
};

#[derive(Parser)]
#[command(version, about, args_conflicts_with_subcommands = true)]
struct Cli {
    /// Hot-reload TUI TSX from the Yoke checkout. Requires the tui-dev feature.
    #[arg(long)]
    dev: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run one agent turn and print its reply.
    Exec(ExecArgs),
    /// Open the macOS desktop app. Requires a build with the gui feature.
    Gui {
        /// Hot-reload desktop TSX from the Yoke checkout. Requires the gui-dev feature.
        #[arg(long)]
        dev: bool,
    },
}

#[derive(Args)]
struct ExecArgs {
    /// Prompt to send. Reads stdin when omitted.
    prompt: Option<String>,

    /// Provider name from [providers] in ~/.yoke/config.toml.
    #[arg(long, value_name = "NAME")]
    provider: Option<String>,

    /// Override the configured model ID.
    #[arg(long)]
    model: Option<String>,

    /// Working directory. Defaults to the current directory.
    #[arg(long, value_name = "DIR")]
    cwd: Option<PathBuf>,

    /// Tool permissions. Use workspace-write to edit files in the working directory.
    #[arg(long, value_enum, default_value = "read-only")]
    permissions: Permissions,

    /// Print provider and turn progress to stderr.
    #[arg(short, long)]
    verbose: bool,

    /// Write the final result as one JSON object to stdout.
    #[arg(long)]
    json: bool,
}

fn main() -> ExitCode {
    #[cfg(windows)]
    if env::args_os().nth(1).as_deref() == Some(workbench_appcontainer::FLAG.as_ref()) {
        std::process::exit(workbench_appcontainer::launch());
    }

    let cli = Cli::parse();
    let result = match cli.command {
        Some(Command::Exec(args)) => exec(args),
        Some(Command::Gui { dev }) => gui::run(dev),
        None => tui::run(cli.dev),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("yoke: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn exec(args: ExecArgs) -> Result<()> {
    let prompt = match args.prompt {
        Some(prompt) => prompt,
        None if io::stdin().is_terminal() => bail!("pass a prompt or pipe text into yoke exec"),
        None => {
            let mut prompt = String::new();
            io::stdin()
                .read_to_string(&mut prompt)
                .context("read prompt from stdin")?;
            prompt
        }
    };
    ensure!(!prompt.trim().is_empty(), "prompt is empty");

    let work_dir = match args.cwd {
        Some(path) => path,
        None => env::current_dir().context("find current directory")?,
    };
    let work_dir = work_dir
        .canonicalize()
        .with_context(|| format!("open working directory {}", work_dir.display()))?;
    ensure!(
        work_dir.is_dir(),
        "{} is not a directory",
        work_dir.display()
    );

    let (config, provider) = load_provider_config(args.provider, args.model, work_dir)?;
    let model = config.model.clone();
    if args.verbose {
        let origin = Url::parse(&config.base_url)
            .map(|url| url.origin().ascii_serialization())
            .unwrap_or_else(|_| "<invalid URL>".into());
        eprintln!(
            "yoke: provider={:?} model={model:?} endpoint={origin} permissions={:?}",
            provider.as_deref().unwrap_or("default"),
            args.permissions,
        );
    }

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("start worker runtime")?;
    let on_progress = args.verbose.then_some(print_progress as fn(AgentProgress));
    let outcome = runtime.block_on(async move {
        let mut agent = Agent::start_with_permissions(config, args.permissions)
            .await
            .context("start yoke agent")?;
        agent.run_turn(&prompt, on_progress).await
    })?;
    let output = if args.json {
        let usage = outcome.usage.map(|usage| {
            json!({
                "input_tokens": usage.input_tokens,
                "output_tokens": usage.output_tokens,
                "cached_input_tokens": usage.cached_input_tokens,
            })
        });
        json!({"reply": outcome.reply, "provider": provider, "model": model, "usage": usage})
            .to_string()
    } else {
        outcome.reply
    };

    match writeln!(io::stdout().lock(), "{output}") {
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => result.context("write agent reply"),
    }
}

fn print_progress(progress: AgentProgress) {
    match progress {
        AgentProgress::IterationStarted {
            iteration,
            max_iterations,
        } => eprintln!("yoke: model iteration {iteration}/{max_iterations}"),
        AgentProgress::ToolCallStarted { tool_name, .. } => {
            eprintln!("yoke: running tool {tool_name:?}");
        }
        AgentProgress::ToolCallCompleted {
            tool_name, success, ..
        } => eprintln!("yoke: tool {tool_name:?} finished (success={success})"),
    }
}
