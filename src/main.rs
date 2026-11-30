mod tui;

use std::{
    env,
    io::{self, IsTerminal, Read, Write},
    path::PathBuf,
    process::ExitCode,
};

use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Parser, Subcommand};
use openhuman_embed::{AgentProgress, process};
use serde_json::json;
use url::Url;
use yoke::{
    agent::{Agent, turn_error},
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

    /// Print provider, security checks, and turn progress to stderr.
    #[arg(short, long)]
    verbose: bool,

    /// Write the final result as one JSON object to stdout.
    #[arg(long)]
    json: bool,
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Some(Command::Exec(args)) => exec(args),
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
        enable_security_diagnostics()?;
        let origin = Url::parse(&config.base_url)
            .map(|url| url.origin().ascii_serialization())
            .unwrap_or_else(|_| "<invalid URL>".into());
        eprintln!(
            "yoke: provider={:?} model={model:?} endpoint={origin} permissions={:?}",
            provider.as_deref().unwrap_or("default"),
            args.permissions,
        );
    }

    let runtime = process::tokio_runtime().context("start worker runtime")?;
    let on_progress = args.verbose.then_some(print_progress as fn(AgentProgress));
    let run = runtime.spawn(async move {
        let agent = Agent::start_with_permissions(config, args.permissions)
            .await
            .context("start yoke agent")?;
        let hint = if args.verbose {
            ""
        } else {
            " 加上 --verbose 可查看筛查原因。"
        };
        agent
            .run_turn(&prompt, on_progress)
            .await
            .map_err(|err| turn_error(err, hint))
    });
    let outcome = runtime.block_on(run).context("join agent worker")??;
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

fn enable_security_diagnostics() -> Result<()> {
    use tracing_subscriber::{filter::filter_fn, fmt, prelude::*};

    let security = fmt::layer()
        .without_time()
        .with_level(false)
        .with_target(false)
        .with_writer(io::stderr)
        .fmt_fields(fmt::format::debug_fn(|out, field, value| {
            match field.name() {
                "verdict" => write!(out, "yoke: prompt security check={value:?}"),
                "reasons" => {
                    let reasons = format!("{value:?}");
                    match reasons.as_str() {
                        "screen.unavailable" => write!(out, " [screen.unavailable] 安全扫描模块不可用。请检查 TinySecurity 模块能否加载，然后重试。"),
                        "screen.timeout" => write!(out, " [screen.timeout] 安全扫描超时，请重试。"),
                        "input.oversized" => write!(out, " [input.oversized] 输入超过安全扫描的长度限制，请分段发送。"),
                        "" => Ok(()),
                        _ => write!(out, " reasons=[{reasons}]"),
                    }
                }
                _ => Ok(()),
            }
        }))
        .with_filter(filter_fn(|event| {
            event.target() == "openhuman_core::security::prompt_injection::detector"
                && event.fields().field("reasons").is_some()
        }));
    tracing_subscriber::registry()
        .with(security)
        .try_init()
        .context("enable verbose security diagnostics")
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
        _ => {}
    }
}
