mod tui;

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
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run one agent turn and print its reply.
    Exec(ExecArgs),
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
    yoke::dispatch_windows_sandbox_helper();

    let cli = Cli::parse();
    let result = match cli.command {
        Some(Command::Exec(args)) => {
            yoke::report_cli_program_status("working");
            let result = exec(args);
            yoke::report_cli_program_status(if result.is_ok() { "done" } else { "error" });
            result
        }
        None => tui::run(),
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
            let mut output = json!({
                "input_tokens": usage.input_tokens,
                "output_tokens": usage.output_tokens,
                "cached_input_tokens": usage.cached_input_tokens,
            });
            if let Some(tokens) = usage.reasoning_tokens {
                output["reasoning_tokens"] = json!(tokens);
            }
            output
        });
        let mut output =
            json!({"reply": outcome.reply, "provider": provider, "model": model, "usage": usage});
        if let Some(reasoning) = outcome.reasoning {
            output["reasoning"] = json!(reasoning);
        }
        output.to_string()
    } else {
        if args.verbose
            && let Some(reasoning) = outcome.reasoning
        {
            eprintln!("yoke: 思考\n{reasoning}");
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_help_lists_available_commands_and_options() {
        let help = Cli::try_parse_from(["yoke", "--help"])
            .err()
            .expect("--help should display the terminal usage");

        assert_eq!(help.kind(), clap::error::ErrorKind::DisplayHelp, "{help}");
        let help = help.to_string();
        assert!(help.contains("exec"), "{help}");
        assert!(!help.contains("gui"), "{help}");
        assert!(!help.contains("--dev"), "{help}");
    }

    #[test]
    fn exec_displays_its_help() {
        let help = Cli::try_parse_from(["yoke", "exec", "--help"])
            .err()
            .expect("--help should display the exec usage");

        assert_eq!(help.kind(), clap::error::ErrorKind::DisplayHelp, "{help}");
        assert!(help.to_string().contains("Usage: yoke exec"));
    }
}
