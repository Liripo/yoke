---
name: verify
description: Verify Yoke's real Rust CLI from an isolated home against a local Responses endpoint. Use when changing yoke exec, provider or credential resolution, stdout or stderr, or the TUI entry point.
---

# Verify Yoke

## Launch

From the Yoke repository root, build the CLI once. Use the Rust toolchain and native build dependencies in the root README. The helper requires Python 3 and only uses the standard library.

```sh
cargo build --locked --bin yoke
.agents/skills/verify/drive.py doctor
```

`PASS doctor` means the built binary reports its version and exposes the expected `exec` flags. Each drive launches short-lived CLI processes. Keep the same binary for all drives of the same source revision. Build again after changing Rust source. `cargo check --locked` is useful for type checks during editing.

Use `python3 .agents/skills/verify/drive.py doctor` if invoking the script through its shebang is unavailable. For a custom Cargo target directory or executable, pass `--bin /absolute/path/to/yoke` to each invocation. The default is `target/debug/yoke`, or `target/debug/yoke.exe` on Windows.

## Doctor

Run `.agents/skills/verify/drive.py doctor` when a drive fails or the binary path is unclear. The read-only check runs `yoke --version` and `yoke exec --help` with an empty temporary home. Check the recorded exit codes and help text before driving. Select the binary built from the source under verification.

## Drive

Read the [feature map](features/README.md) and the matching recipe. Run one feature or the full map with the already-built binary.

```sh
.agents/skills/verify/drive.py exec
.agents/skills/verify/drive.py providers
.agents/skills/verify/drive.py output
.agents/skills/verify/drive.py entrypoints
.agents/skills/verify/drive.py permissions
.agents/skills/verify/drive.py all
```

The helper creates a fresh home, config file, and workspace per run. Runs with inference start a streaming Responses fixture on a new `127.0.0.1` port and use only fixture credentials. Runs can share a built binary and execute in parallel. If the sandbox blocks loopback, run the helper with permission to bind and connect on the local interface. `doctor` and `entrypoints` work without a listening socket.

For offline inference tests, set `OPENHUMAN_BUNDLED_MODULES` to the local release bundle directory containing the pinned TinySecurity and TinyBox modules. The helper passes that path into the temporary home so OpenHuman can load the native modules.

## Evidence

Each run prints the path to `yoke-verify-evidence-*/evidence.json` in the system temp directory. Read that file before reporting a result. It records the feature, commands, stdin, stdout, stderr, exit codes, and the requests seen by the local endpoint. For the workspace read, it records whether the fixture was unchanged. Check the route, model, and credential source against the recipe. The evidence records a credential label, never the HTTP Authorization header.

Drive the real executable through its published CLI. The Responses fixture replaces the external model service at the HTTP boundary. It allows claims about Yoke's request shape, configuration, and behavior. Live provider access and model quality are outside the fixture's coverage. Report failures or unexercised entry points with the recorded command and result.

## Cleanup

The helper closes the listener it started and removes its own temporary home, workspace, and config on exit. It retains `evidence.json` on success and failure. Check that `scratch_removed` is `true` and the evidence remains readable. Keep the built binary for repeated drives.

## Helpers

Run the executable helper from the repository root. `.agents/skills/verify/drive.py --help` lists all available journeys and the `--bin` option.
