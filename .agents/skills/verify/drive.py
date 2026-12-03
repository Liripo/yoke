#!/usr/bin/env python3
"""Drive the built Yoke CLI against a disposable Responses endpoint."""

import argparse
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading


REPO = Path(__file__).resolve().parents[3]
PROMPT = "你好"
REPLY = "来自本地模拟端点的回复"
READ_PROMPT = "Read the fixture file fixture.txt"
FILE_TEXT = "contents from the Yoke read-only fixture"
REASONING_TEXT = "来自本地模拟端点的思考"
KEYS = {name: f"yoke-fixture-key-{name}" for name in ("legacy", "default", "selected")}


@contextmanager
def responses_server(requests, cli):
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            model = body.get("model")
            prompt = json.dumps(body.get("input", []), ensure_ascii=False)
            auth = self.headers.get("Authorization")
            credential = next((name for name, key in KEYS.items() if auth == f"Bearer {key}"), None)
            tool_results = [
                item for item in body.get("input", [])
                if isinstance(item, dict) and item.get("type") == "function_call_output"
            ]
            request = {
                "path": self.path, "model": model, "credential": credential, "store": body.get("store"),
                "responses_stream": body.get("stream") is True and "input" in body and "messages" not in body,
                "prompt_received": PROMPT in prompt, "fixture_read": FILE_TEXT in prompt,
                "tool_results": json.dumps(tool_results, ensure_ascii=False) if tool_results else None,
            }
            requests.append(request)
            if not self.path.endswith("/responses") or not request["responses_stream"]:
                self.send_error(400, "expected a streaming Responses request")
                return

            call, cli.tool_call = cli.tool_call, None
            if READ_PROMPT in prompt and not request["fixture_read"]:
                call = {"name": "file_read", "arguments": {"path": "fixture.txt"}}
            sequence = len(requests)
            if call:
                args = json.dumps(call["arguments"], ensure_ascii=False)
                item = {"id": f"fc_{sequence}", "type": "function_call", "status": "completed",
                        "name": call["name"], "call_id": f"call_{sequence}", "arguments": args}
                events = [
                    ("response.output_item.added", {"output_index": 0, "item": {**item, "status": "in_progress", "arguments": ""}}),
                    ("response.function_call_arguments.delta", {"output_index": 0, "item_id": item["id"], "content_index": 0, "delta": args}),
                    ("response.output_item.done", {"output_index": 0, "item": item}),
                ]
            else:
                item_id = f"msg_{sequence}"
                part = {"type": "output_text", "text": cli.reply_text, "annotations": [], "logprobs": []}
                item = {"id": item_id, "type": "message", "status": "completed", "role": "assistant", "content": [part]}
                text_event = {"output_index": 0, "content_index": 0, "item_id": item_id}
                events = [
                    ("response.output_item.added", {"output_index": 0, "item": {**item, "status": "in_progress", "content": []}}),
                    ("response.output_text.delta", {**text_event, "delta": cli.reply_text}),
                    ("response.output_item.done", {"output_index": 0, "item": item}),
                ]
            response = {
                "id": f"resp_{sequence}", "object": "response", "created_at": 0,
                "status": "completed", "model": model, "tools": [],
                "output": [item], "usage": {"input_tokens": 10, "output_tokens": 4, "total_tokens": 14},
            }
            if cli.reported_effort is not None:
                response["reasoning"] = {"effort": cli.reported_effort}
            if cli.reasoning:
                reasoning_id = f"rs_{sequence}"
                reasoning = {
                    "id": reasoning_id, "type": "reasoning", "status": "completed",
                    "content": [{"type": "reasoning_text", "text": cli.reasoning}],
                }
                for _, data in events:
                    data["output_index"] = 1
                events = [
                    ("response.output_item.added", {"output_index": 0, "item": {**reasoning, "content": []}}),
                    ("response.reasoning_text.delta", {
                        "output_index": 0, "content_index": 0, "item_id": reasoning_id, "delta": cli.reasoning,
                    }),
                    ("response.output_item.done", {"output_index": 0, "item": reasoning}),
                    *events,
                ]
                response["output"].insert(0, reasoning)
                response["usage"]["output_tokens_details"] = {"reasoning_tokens": 2}
            events.insert(0, ("response.created", {
                "response": {**response, "status": "in_progress", "output": [], "usage": None},
            }))
            events.append(("response.completed", {"response": response}))
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            for index, (event, data) in enumerate(events):
                payload = {"type": event, "sequence_number": index, **data}
                self.wfile.write(f"event: {event}\ndata: {json.dumps(payload)}\n\n".encode())
                if event == "response.reasoning_text.delta" and cli.reasoning_gate is not None:
                    self.wfile.flush()
                    cli.reasoning_gate.wait(timeout=12)

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            yield f"http://127.0.0.1:{server.server_port}"
        finally:
            server.shutdown()
            worker.join()


class Cli:
    def __init__(self, binary, scratch, steps):
        self.binary = binary
        self.steps = steps
        self.requests = []
        self.tool_call = None
        self.reasoning = None
        self.reasoning_gate = None
        self.reported_effort = None
        self.reply_text = REPLY
        user_dir = scratch / "home"
        self.config = user_dir / ".yoke/config.toml"
        self.config.parent.mkdir(parents=True)
        self.cwd = scratch / "workspace"
        self.cwd.mkdir()
        tmp = scratch / "tmp"
        tmp.mkdir()
        self.env = {name: os.environ[name] for name in ("PATH", "SYSTEMROOT", "LANG", "LC_ALL") if name in os.environ}
        self.env.update(HTTP_PROXY="http://127.0.0.1:1", HTTPS_PROXY="http://127.0.0.1:1",
                        NO_PROXY="127.0.0.1,localhost")
        self.env.update(HOME=str(user_dir), USERPROFILE=str(user_dir), TMPDIR=str(tmp), TMP=str(tmp), TEMP=str(tmp))

    def run(self, name, *args, stdin="", env=None):
        start = len(self.requests)
        command = [str(self.binary), *args]
        step = {"name": name, "command": command, "cwd": str(self.cwd), "stdin": stdin}
        self.steps.append(step)
        result = subprocess.run(
            command, cwd=self.cwd, env={**self.env, **(env or {})}, input=stdin,
            capture_output=True, encoding="utf-8", timeout=30,
        )
        calls = self.requests[start:]
        step.update(exit_code=result.returncode, stdout=result.stdout, stderr=result.stderr, requests=calls)
        return result, calls

    def legacy_config(self, endpoint):
        self.config.write_text(
            f'base_url = "{endpoint}/legacy"\nmodel = "legacy-model"\napi_key = "{KEYS["legacy"]}"\n', encoding="utf-8",
        )


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def check_route(calls, path, model, credential):
    require(bool(calls), "the local Responses endpoint received no requests")
    for call in calls:
        require(call["path"] == f"{path}/responses", "request reached the wrong Responses route")
        require(call["model"] == model and call["credential"] == credential, "unexpected model or credential source")
        require(call["responses_stream"] and call["store"] is False, "unexpected Responses request flags")


def doctor(cli):
    version, _ = cli.run("check binary version", "--version")
    require(version.returncode == 0 and version.stdout.startswith("yoke "), "could not identify the Yoke binary")
    help_text, _ = cli.run("check exec CLI", "exec", "--help")
    flags = ("--cwd", "--model", "--provider", "--verbose", "--json", "--permissions")
    require(help_text.returncode == 0 and f"Usage: {cli.binary.name} exec" in help_text.stdout
            and all(flag in help_text.stdout for flag in flags), "exec help or its flags are missing")


def exec_prompt(cli, endpoint):
    cli.legacy_config(endpoint)
    for label, args, stdin in [("argument prompt", (PROMPT,), ""), ("piped prompt", (), PROMPT)]:
        result, calls = cli.run(label, "exec", *args, stdin=stdin)
        require(result.returncode == 0 and result.stdout == REPLY + "\n" and not result.stderr, "plain exec failed")
        require(len(calls) == 1 and calls[0]["prompt_received"], "prompt did not reach the endpoint once")
        check_route(calls, "/legacy", "legacy-model", "legacy")
    check_failure(cli.run("reject empty stdin", "exec"), "prompt is empty")


def check_failure(outcome, message):
    result, calls = outcome
    require(result.returncode != 0 and not result.stdout and message in result.stderr and not calls,
            f"expected stderr containing {message!r} and no inference")


def providers(cli, endpoint):
    cli.config.write_text(f'''provider = "default"

[providers.default]
base_url = "{endpoint}/default"
model = "default-model"
api_key = "{KEYS["default"]}"

[providers.selected]
base_url = "{endpoint}/selected"
model = "selected-model"
api_key = "$YOKE_VERIFY_API_KEY"
''', encoding="utf-8")
    result, calls = cli.run("use default provider and inline key", "exec", PROMPT)
    require(result.returncode == 0 and result.stdout == REPLY + "\n", "default provider failed")
    check_route(calls, "/default", "default-model", "default")

    result, calls = cli.run(
        "override provider and model with a key from the environment", "exec",
        "--provider", "selected", "--model", "override-model", PROMPT,
        env={"YOKE_VERIFY_API_KEY": KEYS["selected"], "OPENAI_API_KEY": KEYS["legacy"]},
    )
    require(result.returncode == 0 and result.stdout == REPLY + "\n", "selected provider failed")
    check_route(calls, "/selected", "override-model", "selected")
    check_failure(cli.run("reject an unknown provider", "exec", "--provider", "missing", PROMPT), "unknown provider")

    missing = cli.run("reject a missing credential variable", "exec", "--provider", "selected", PROMPT)
    check_failure(missing, "api_key")
    require("YOKE_VERIFY_API_KEY" not in missing[0].stderr, "credential error echoed the configured value")


def output(cli, endpoint):
    cli.legacy_config(endpoint)
    notes = cli.cwd / "notes"
    notes.mkdir()
    fixture = notes / "fixture.txt"
    fixture.write_text(FILE_TEXT, encoding="utf-8")
    cli.reasoning = REASONING_TEXT
    try:
        result, calls = cli.run("inspect JSON and tool progress", "exec", "--cwd", str(notes), "--verbose", "--json", READ_PROMPT)
    finally:
        cli.reasoning = None
    require(result.returncode == 0 and len(result.stdout.splitlines()) == 1, "exec did not write one JSON line")
    response = json.loads(result.stdout)
    require(response["reply"] == REPLY and response["provider"] is None and response["model"] == "legacy-model",
            "unexpected JSON result")
    require(response["usage"]["input_tokens"] == 20 and response["usage"]["output_tokens"] == 8,
            "JSON result did not report both model requests")
    require(response["reasoning"] == f"{REASONING_TEXT}\n\n{REASONING_TEXT}"
            and response["usage"]["reasoning_tokens"] == 4, "JSON result did not include both reasoning blocks")
    require('running tool "file_read"' in result.stderr and FILE_TEXT not in result.stderr
            and KEYS["legacy"] not in result.stderr, "stderr did not show tool progress safely")
    check_route(calls, "/legacy", "legacy-model", "legacy")
    require(len(calls) == 2 and calls[1]["fixture_read"], "the file from --cwd did not reach the model")
    unchanged = fixture.read_text(encoding="utf-8") == FILE_TEXT
    cli.steps[-1]["fixture_unchanged"] = unchanged
    require(unchanged, "the read-only fixture was modified")


def entrypoints(cli):
    help_text, _ = cli.run("show root help", "--help")
    require(help_text.returncode == 0 and "exec" in help_text.stdout, "root help does not list exec")
    check_failure(cli.run("start the TUI without a terminal"), "interactive terminal")


def permissions(cli, endpoint):
    cli.legacy_config(endpoint)
    project = cli.cwd / "restricted"
    project.mkdir()
    (project / "inside.txt").write_text("inside marker", encoding="utf-8")
    outside = cli.cwd / "outside.txt"
    outside.write_text("outside marker", encoding="utf-8")

    def call(name, tool, arguments, mode=None):
        cli.tool_call = {"name": tool, "arguments": arguments}
        flags = [] if mode is None else ["--permissions", mode]
        result, requests = cli.run(name, "exec", "--cwd", str(project), *flags, PROMPT)
        require(result.returncode == 0 and len(requests) == 2, "scripted tool call did not return a result")
        return requests[-1]["tool_results"] or ""

    def write(path, mode=None):
        return call(f"{mode or 'default'} write {path}", "file_write", {"path": str(path), "content": "changed"}, mode)

    require("inside marker" in call("default file read", "file_read", {"path": "inside.txt"}), "default file read failed")
    denied = write("denied.txt")
    require(not (project / "denied.txt").exists(), "default allowed file_write")
    require("blocked" in denied.lower() or "unknown tool" in denied.lower(), "missing tool denial")
    write("sub/new.txt", "workspace-write")
    require((project / "sub/new.txt").read_text() == "changed", "workspace-write could not create a file")
    call("workspace-write edits a file", "edit", {
        "path": "inside.txt", "old_string": "inside marker", "new_string": "edited marker",
    }, "workspace-write")
    require((project / "inside.txt").read_text() == "edited marker", "workspace-write could not edit a file")
    call("workspace-write creates a file with apply_patch", "apply_patch", {
        "edits": [{"path": "patched.txt", "old_string": "", "new_string": "patched marker"}],
    }, "workspace-write")
    require((project / "patched.txt").read_text() == "patched marker", "workspace-write patch failed")
    for mode in ("read-only", "workspace-write"):
        result = call(f"{mode} read outside", "file_read", {"path": str(outside)}, mode)
        require("outside marker" not in result and "outside" in result, "read escaped --cwd")
        write(outside, mode)
        require(outside.read_text() == "outside marker", "write escaped --cwd")
        call(f"{mode} denies shell", "shell", {"command": "printf changed > shell.txt"}, mode)
        require(not (project / "shell.txt").exists(), "shell escaped the tool restrictions")
        call(f"{mode} denies tool gateway", "use_skill", {
            "skill": "files", "tool": "file_write", "arguments": {"path": str(outside), "content": "changed"},
        }, mode)
        require(outside.read_text() == "outside marker", "tool gateway escaped --cwd")
    if os.name == "posix":
        link = project / "outside-link.txt"
        link.symlink_to(outside)
        for mode in ("read-only", "workspace-write"):
            result = call(f"{mode} read symlink", "file_read", {"path": str(link)}, mode)
            require("outside marker" not in result, "file read followed a symlink outside --cwd")
            write(link, mode)
            require(outside.read_text() == "outside marker", "file write followed a symlink outside --cwd")
        dangling = project / "dangling"
        dangling.symlink_to(cli.cwd / "not-created", target_is_directory=True)
        write(dangling / "denied.txt", "workspace-write")
        require(not (cli.cwd / "not-created").exists(), "file write followed a dangling directory link")
        hardlink = project / "hardlink.txt"
        os.link(outside, hardlink)
        for tool, arguments in [
            ("file_write", {"path": "hardlink.txt", "content": "changed"}),
            ("edit", {"path": "hardlink.txt", "old_string": "outside marker", "new_string": "changed"}),
            ("apply_patch", {"path": "hardlink.txt", "edits": [{"old_string": "outside marker", "new_string": "changed"}]}),
        ]:
            result = call(f"workspace-write hard link {tool}", tool, arguments, "workspace-write")
            require("hard-linked" in result and outside.read_text() == "outside marker", f"{tool} did not protect an outside hard link")
    write(outside, "full-access")
    require(outside.read_text() == "changed", "full-access did not reach the requested file")
    cli.steps[-1]["verified_filesystem_effects"] = True


JOURNEYS = {"exec": exec_prompt, "providers": providers, "output": output, "permissions": permissions}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("journey", choices=("doctor", "all", *JOURNEYS, "entrypoints"))
    parser.add_argument("--bin", type=Path, default=REPO / "target/debug" / ("yoke.exe" if os.name == "nt" else "yoke"))
    args = parser.parse_args()
    path = Path(tempfile.mkdtemp(prefix="yoke-verify-evidence-")) / "evidence.json"
    evidence = {"journey": args.journey, "steps": [], "status": "failed"}
    try:
        with tempfile.TemporaryDirectory(prefix="yoke-verify-run-") as scratch:
            evidence["scratch"] = scratch
            cli = Cli(args.bin.resolve(), Path(scratch), evidence["steps"])
            doctor(cli)
            if args.journey in ("all", "entrypoints"):
                entrypoints(cli)
            if args.journey in ("all", *JOURNEYS):
                with responses_server(cli.requests, cli) as endpoint:
                    evidence["mock_endpoint"] = endpoint
                    selected = JOURNEYS.values() if args.journey == "all" else (JOURNEYS[args.journey],)
                    for journey in selected:
                        journey(cli, endpoint)
        evidence["status"] = "passed"
    except (OSError, RuntimeError, ValueError, KeyError, subprocess.TimeoutExpired) as error:
        evidence["error"] = str(error)
        print(f"FAIL {args.journey}: {error}", file=sys.stderr)
    finally:
        evidence["scratch_removed"] = "scratch" not in evidence or not Path(evidence["scratch"]).exists()
        path.write_text(json.dumps(evidence, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        print(path)
    if evidence["status"] == "passed":
        print(f"PASS {args.journey}")
        return 0
    return 1


if __name__ == "__main__":
    sys.exit(main())
