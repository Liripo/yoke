# Inspect the CLI and TUI entry point

Run `yoke` in a terminal to open the NSH conversation screen. Use `yoke exec` when piping input.

## Sub-features

- `entrypoints-help` exposes the `exec` command and its flags.
- `entrypoints-version` reports the binary version.
- `entrypoints-tui` reports how to proceed when no interactive terminal is available.

## How to get to it (user POV)

- Run `yoke --version`, `yoke --help`, or `yoke exec --help`.
- Run `yoke` without arguments.

## Driving it with drive.py

Run with the built binary. The helper supplies an empty temporary home. No endpoint is needed.

- Run `.agents/skills/verify/drive.py entrypoints`. Confirm that version and help exit successfully and that help lists `exec` with the expected flags.
- Confirm that invocation without a terminal returns nonzero and explains the terminal requirement on stderr.

## Gotchas

- The script checks the noninteractive path. For UI changes, also drive the binary in a terminal with a temporary home and local Responses endpoint. Send a message with Enter, check the displayed reply, then exit with Ctrl+C and verify that the terminal accepts input normally.
