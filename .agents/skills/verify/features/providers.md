# Select a Provider

Named Provider entries in `~/.yoke/config.toml` choose the model, endpoint, and credential for a turn.

## Sub-features

- `provider-default` uses top-level `provider` and the named entry's literal `api_key`.
- `provider-override` applies `--provider`, `--model`, and the selected entry's `$NAME` credential.
- `provider-error` rejects unknown providers and missing credential variables.

## How to get to it (user POV)

- Set `provider` and `[providers.<name>]` in `~/.yoke/config.toml`, then run `yoke exec '你好'`.
- Run `yoke exec --provider selected --model override-model '你好'` to override the provider and model.

## Driving it with drive.py

Run doctor first. The helper writes both Provider entries and supplies synthetic keys to the relevant child process.

- Run `.agents/skills/verify/drive.py providers`. Check that the default run reaches `/default/responses` with `default-model` and the `default` credential.
- In the same run, check that the explicit selection reaches `/selected/responses` with `override-model` and the `selected` credential, even with a different `OPENAI_API_KEY` in the child environment.
- Confirm that the unknown Provider and unset-variable runs return nonzero with empty stdout and zero fixture requests. The credential diagnostic must omit the configured variable reference.

## Gotchas

- `$NAME` looks up the variable in the child process. The helper supplies it explicitly.
- Use the local fixture for proof. Named routes and real provider credentials are configured independently.
