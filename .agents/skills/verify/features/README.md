# Yoke verification map

Choose the feature that matches the user-visible entry point. See [the skill](../SKILL.md) for the build, doctor, evidence, and cleanup commands.

## Baseline

- Build `yoke` once with `cargo build --locked --bin yoke` and run `.agents/skills/verify/drive.py doctor`.
- Let the helper create a disposable user directory, workspace, and loopback endpoint. It uses a separate port for each run.
- Review the recorded command, stdout, stderr, and exit code. For an inference case, also check the endpoint's request record. A config error should produce no request at the fixture.

## Features

- [Send a prompt](exec.md) with a positional argument or piped stdin.
- [Select a Provider](providers.md) with config defaults, flags, and credentials.
- [Read output and progress](output.md) with `--json`, `--verbose`, and a read from `--cwd`.
- [Inspect the CLI and TUI entry point](entrypoints.md) with help, version, and no arguments.
- [Select tool permissions](permissions.md) with default read-only, bounded workspace writes, and explicit full access.
