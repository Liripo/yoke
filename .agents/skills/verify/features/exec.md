# Send a prompt

`yoke exec` takes a prompt, runs one agent turn, and prints the final reply.

## Sub-features

- `exec-argument` sends a positional prompt to the configured Responses endpoint.
- `exec-stdin` reads a prompt from a pipe.
- `exec-empty` rejects an empty noninteractive stdin.

## How to get to it (user POV)

- Run `yoke exec '你好'`.
- Run `printf '%s' '你好' | yoke exec`.
- Run `yoke exec </dev/null` to check empty piped input.

## Driving it with drive.py

Run doctor first. The helper seeds a top-level config with a local endpoint and a fixture credential.

- Run `.agents/skills/verify/drive.py exec`. For `exec-argument` and `exec-stdin`, exit code `0` and one plain reply on stdout prove the responses arrived. Each command must make one streaming `/legacy/responses` request containing the prompt.
- In the same run, `exec-empty` must return nonzero, write `prompt is empty` to stderr, and make zero fixture requests.

## Gotchas

- The empty case uses a pipe at EOF. An interactive terminal without a prompt has a separate diagnostic and is outside this recipe.
- The fixture returns a fixed reply. Judge input forwarding and output, not model quality.
