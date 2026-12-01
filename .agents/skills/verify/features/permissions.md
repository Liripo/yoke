# Select tool permissions

`yoke exec --permissions` selects the tools a turn can use and the files its file tools can reach. The default is `read-only`.

## Sub-features

- `permissions-read-only` reads files under `--cwd` and rejects mutations.
- `permissions-workspace-write` writes and edits files under `--cwd`.
- `permissions-containment` rejects absolute paths and links that escape `--cwd`.
- `permissions-tool-scope` rejects shell and the `use_skill` gateway in restricted modes.
- `permissions-full-access` allows file and shell tools to use the process's permissions.

## How to get to it (user POV)

- Run `yoke exec '总结项目'` with the default read-only mode.
- Run `yoke exec --permissions workspace-write '修改 README'` for bounded writes.
- Run `yoke exec --permissions full-access '执行任务'` to explicitly allow unrestricted tool access.

## Driving it with drive.py

Build once and run doctor first. The helper creates its own files and scripted Responses calls.

- Run `.agents/skills/verify/drive.py permissions`. Check the default read result and the absence of the denied write target.
- Confirm that `file_write`, `edit`, and `apply_patch` change their intended in-root fixtures with `workspace-write`.
- Confirm the outside file remains unchanged after restricted reads, writes, shell, and gateway calls.
- On Unix, check outside symlinks, dangling directory links, and hard-linked write targets. The outside fixture must stay unchanged.
- The final explicit `full-access` call must change the outside fixture. The transcript records the tested calls and results. Inspect `verified_filesystem_effects` and `scratch_removed` before reporting success.

## Gotchas

- Interactive workspace-write shell calls require approval and an operating system sandbox. Exercise approval and cancellation with `python3 tests/tui.py`.
- Tools can return a denial to the model while the overall turn still exits successfully. Inspect tool results and the files themselves.
- The helper limits all writes, including the full-access case, to its temporary fixtures.
