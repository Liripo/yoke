# Read output and progress

`--json` writes one structured reply to stdout. `--verbose` reports progress to stderr, including the tools used during the turn.

## Sub-features

- `output-json` emits `reply`, `provider`, `model`, and accumulated `usage` as one JSON line.
- `output-stderr` shows tool progress without the key or file content.
- `output-cwd` reads a file under the directory selected with `--cwd`.

## How to get to it (user POV)

- Run `yoke exec --cwd notes --verbose --json 'Read the fixture file fixture.txt'` from the workspace that contains `notes`.

## Driving it with drive.py

Run doctor first. The helper creates `notes/fixture.txt` inside the disposable workspace and makes the endpoint request a `file_read` tool call.

- Run `.agents/skills/verify/drive.py output`. Verify exit code `0`, one JSON line on stdout, and `running tool "file_read"` on stderr.
- Check the two Responses requests. The second must contain the seed file content, and both calls must count toward `usage`.
- Confirm `fixture_unchanged: true` and verify that stderr contains neither the fixture key nor file content.

## Gotchas

- The fixture is under `notes`, away from the child process's current directory. Keep that distinction when checking `--cwd`.
- This exercise proves a read of one fixture and its visible result. It does not exercise every permission boundary.
