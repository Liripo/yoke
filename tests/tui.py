#!/usr/bin/env python3
"""Drive Yoke's terminal UI in a disposable tmux session and a local model fixture."""

import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import runpy
import shlex
import shutil
import subprocess
import sys
import tempfile
import threading
import time


ROOT = Path(__file__).resolve().parents[1]
VERIFY = runpy.run_path(str(ROOT / ".agents/skills/verify/drive.py"))
PROMPT = VERIFY["PROMPT"]
REPLY = VERIFY["REPLY"]
require = VERIFY["require"]


class Terminal:
    def __init__(self, tmux, cli, socket):
        self.command = [tmux, "-f", os.devnull, "-S", str(socket)]
        self.cli = cli
        self.screen = ""

    def run(self, *args):
        result = subprocess.run(self.command + list(args), capture_output=True, text=True, timeout=5)
        require(result.returncode == 0, result.stderr.strip() or f"tmux {args[0]} failed")
        return result.stdout.strip()

    def start(self):
        env = {**self.cli.env, "TERM": "tmux-256color"}
        self.run(
            "new-session", "-d", "-s", "verify", "-x", "108", "-y", "30", "-c", str(self.cli.cwd),
            "/usr/bin/env", "-i", *(f"{key}={value}" for key, value in env.items()), str(self.cli.binary),
        )
        self.run("set-option", "-w", "remain-on-exit", "on")

    def close(self):
        subprocess.run(self.command + ["kill-server"], capture_output=True, timeout=5)

    def type(self, text):
        self.run("send-keys", "-l", "--", text)

    def paste(self, text):
        self.run("set-buffer", "-b", "yoke-test-paste", "--", text)
        self.run("paste-buffer", "-d", "-p", "-b", "yoke-test-paste")

    def key(self, key):
        self.run("send-keys", key)

    def submit(self, text):
        self.type(text)
        self.key("Enter")

    def expect(self, text, *, absent=None, requests=0, timeout=12):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            self.screen = self.run("capture-pane", "-p")
            lines = "\n".join(line.rstrip(" │┃").strip() for line in self.screen.splitlines())
            if (
                text in lines
                and (absent is None or absent not in lines)
                and len(self.cli.requests) >= requests
            ):
                return self.screen
            time.sleep(0.1)
        raise RuntimeError(f"expected {text!r} in the terminal and {requests} model requests")


def write_skill(root, name, description, body="Use the fixture instructions."):
    skill = root / name / "SKILL.md"
    skill.parent.mkdir(parents=True, exist_ok=True)
    skill.write_text(f"---\nname: {name}\ndescription: {description}\n---\n\n{body}\n", encoding="utf-8")


def exit_terminal(terminal):
    terminal.key("C-c")
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        if terminal.run("display-message", "-p", "#{pane_dead}:#{pane_dead_status}") == "1:0":
            return
        time.sleep(0.1)
    raise RuntimeError("Ctrl+C did not exit Yoke cleanly")


def check_empty_composer(screen, height):
    lines = [line.strip() for line in screen.splitlines()]
    row = lines.index("› 输入消息")
    top = lines[row - 1]
    require(set(top) == {"─"}, "the composer is missing its top border")
    require(lines[row + 1 : row + height] == [""] * (height - 1), "unexpected composer height")
    require(lines[row + height] == top, "the composer is missing its bottom border")


def exercise_clipboard(terminal, cli, endpoint):
    cli.legacy_config(endpoint)
    terminal.start()
    terminal.expect("输入消息")
    before = len(cli.requests)
    terminal.paste("粘贴第一行\n粘贴第二行")
    terminal.expect("› 粘贴第一行\n粘贴第二行")
    # The Linux pane starts without a display, so the test uses Yoke's
    # in-process fallback without replacing the user's clipboard.
    if sys.platform.startswith("linux"):
        terminal.key("S-Left")
        terminal.key("C-c")
        terminal.key("Right")
        terminal.key("C-v")
        terminal.expect("› 粘贴第一行\n粘贴第二行行")
    require(len(cli.requests) == before, "pasting submitted the draft")
    exit_terminal(terminal)


def exercise_mouse_selection(terminal, cli, endpoint):
    cli.legacy_config(endpoint)
    # A disposable tmux server receives OSC 52 without touching the system clipboard.
    cli.env["SSH_CONNECTION"] = "127.0.0.1 12345 127.0.0.1 22"
    try:
        terminal.start()
        terminal.run("set-option", "-s", "set-clipboard", "on")
        terminal.expect("输入消息")
        before = len(cli.requests)
        terminal.submit("Select part of the reply")
        terminal.expect(f"Yoke\n{REPLY}", requests=before + 1, timeout=25)
        screen = terminal.run("capture-pane", "-p")
        require(not re.search(r"(?m)^\s*你\s*$", screen), "the prompt has a visible speaker label")
        row, line = next((row, line) for row, line in enumerate(screen.splitlines(), 1) if REPLY in line)
        start = line.index(REPLY) + 1
        end = start + 6
        drag = f"\x1b[<0;{start};{row}M\x1b[<32;{end};{row}M\x1b[<0;{end};{row}m"
        terminal.type(drag)
        deadline = time.monotonic() + 5
        while not terminal.run("list-buffers", "-F", "#{buffer_sample}") and time.monotonic() < deadline:
            time.sleep(0.05)
        copied = terminal.run("show-buffer")
        require(copied.startswith(REPLY[:3]) and copied != REPLY, f"unexpected drag selection: {copied!r}")

        terminal.type("中文x")
        terminal.expect("› 中文x")
        terminal.key("C-v")
        terminal.expect(f"› 中文x{copied}")
        terminal.type(drag)
        terminal.paste("后续")
        terminal.expect(f"› 中文x{copied}后续")
        require(len(cli.requests) == before + 1, "restoring focus submitted the draft")
        exit_terminal(terminal)
    finally:
        cli.env.pop("SSH_CONNECTION", None)


def exercise(terminal, cli, endpoint):
    home = Path(cli.env["HOME"])
    yoke_skills = home / ".yoke/skills"
    user_skills = home / ".agents/skills"
    project_skills = cli.cwd / ".agents/skills"
    write_skill(user_skills, "global", "Shared user skill")
    write_skill(user_skills, "personal", "Overridden user skill")
    write_skill(yoke_skills, "personal", "Yoke user skill")
    write_skill(yoke_skills, "shared", "Overridden Yoke skill")
    write_skill(project_skills / "group", "shared", "Project skill", VERIFY["FILE_TEXT"])
    cli.config.write_text('provider = "fixture-missing"\n', encoding="utf-8")

    terminal.start()
    terminal.expect("────────")
    screen = terminal.expect("Ask for approval")
    header = "\n".join(screen.splitlines()[:4])
    require("Yoke" in header and "模型未就绪" in header and str(cli.cwd) in header, "the header is missing session context")
    check_empty_composer(screen, 1)
    draft = "First draft line\nSecond draft line\nThird draft line"
    terminal.run("set-buffer", "--", draft)
    terminal.run("paste-buffer", "-p", "-d")
    terminal.expect("\n› " + draft + "\n")
    terminal.run("send-keys", "-N", str(len(draft)), "BSpace")
    check_empty_composer(terminal.expect("输入消息"), 1)
    terminal.submit("/resume")
    terminal.expect("当前目录没有可恢复的会话。")
    terminal.key("Escape")
    terminal.expect("Enter 发送")
    terminal.run("resize-window", "-x", "44", "-y", "15")
    terminal.submit("/permissions")
    screen = terminal.expect("› Ask for approval  当前")
    check_empty_composer(screen, 1)
    for mode in ("Approve for me", "Full Access", "Read Only"):
        require(mode in screen, f"{mode} is missing from the narrow permission menu")
    terminal.key("Up")
    terminal.expect("› Read Only")
    terminal.key("Enter")
    terminal.expect("权限：Read Only")
    terminal.run("resize-window", "-x", "108", "-y", "30")

    terminal.submit("/status")
    terminal.expect("模型：模型未就绪")
    terminal.key("Up")
    screen = terminal.expect("\n› /status\n", timeout=3)
    require("查看模型和权限" not in screen, "recalling a command reopened completion")
    terminal.key("Up")
    terminal.expect("\n› /permissions\n")
    terminal.key("Down")
    terminal.expect("\n› /status\n")
    terminal.key("Down")
    terminal.expect("输入消息")

    terminal.type("/")
    terminal.expect("› /help")
    terminal.key("Down")
    terminal.expect("› /status")
    terminal.key("Up")
    terminal.expect("› /help")
    terminal.type("mo")
    terminal.expect("› /models")
    terminal.key("Enter")
    terminal.expect("\n› /models\n")
    terminal.submit("fixture-ui-model")
    terminal.expect("模型：fixture-ui-model")
    terminal.submit("/status")
    terminal.expect("\n/status\n模型：fixture-ui-model\n")
    terminal.submit("/__unknown")
    terminal.expect("未知命令 /__unknown")
    terminal.submit("/help")
    terminal.expect("/models  [ID]  查看或切换模型")
    terminal.submit("/skills")
    screen = terminal.expect("shared  [.agents/skills]  Project skill")
    require("global  [~/.agents/skills]  Shared user skill" in screen, "shared user skill missing")
    require("personal  [~/.yoke/skills]  Yoke user skill" in screen, "Yoke user skill missing")
    require("Overridden" not in screen, "skill precedence is incorrect")
    require(not cli.requests, "a local command sent an inference request")

    terminal.submit(PROMPT)
    screen = terminal.expect('unknown provider "fixture-missing"')
    require(PROMPT in screen and not cli.requests, "configuration error lost the draft or sent inference")
    cli.legacy_config(endpoint)
    cli.tool_call = {"name": "file_write", "arguments": {"path": "denied.txt", "content": "denied"}}
    terminal.key("Enter")
    terminal.expect(REPLY, requests=2, timeout=25)
    require(len(cli.requests) == 2 and cli.requests[0]["prompt_received"], "retried draft did not reach the model")
    VERIFY["check_route"](cli.requests, "/legacy", "fixture-ui-model", "legacy")
    require(not (cli.cwd / "denied.txt").exists(), "Read Only allowed a write")

    terminal.submit("/models fixture-next-model")
    terminal.expect("模型：fixture-next-model")
    terminal.type("/permissions as")
    terminal.expect("› /permissions ask")
    terminal.key("Tab")
    terminal.expect("\n› /permissions ask\n")
    terminal.key("Enter")
    terminal.expect("权限：Ask for approval")
    cli.tool_call = {"name": "file_write", "arguments": {"path": "allowed.txt", "content": "allowed"}}
    terminal.type("/skills sh")
    terminal.expect("› /skills shared")
    terminal.key("Tab")
    terminal.expect("\n› /skills shared\n")
    terminal.submit("Write a fixture note")
    terminal.expect("• 已完成 · file_write · allowed.txt", requests=4, timeout=25)
    terminal.expect(f"Yoke\n{REPLY}")
    request = cli.requests[2]
    VERIFY["check_route"](cli.requests[2:], "/legacy", "fixture-next-model", "legacy")
    require(request["fixture_read"], "selected project skill did not reach the model")
    require(request["prompt_received"], "settings change lost the previous conversation")
    require((cli.cwd / "allowed.txt").read_text() == "allowed", "new permissions did not allow a workspace write")

    terminal.key("Up")
    terminal.expect("\n› /skills shared Write a fixture note\n")
    terminal.key("Down")
    terminal.expect("输入消息")
    terminal.type("Summarize")
    terminal.expect("\n› Summarize\n")
    terminal.key("Up")
    terminal.submit(" the result")
    terminal.expect(f"Summarize the result\n\nYoke\n{REPLY}", requests=5, timeout=25)
    require(cli.requests[4]["fixture_read"], "the next turn lost the skill turn's context")
    terminal.key("Up")
    terminal.expect("\n› Summarize the result\n")
    terminal.key("Down")
    terminal.expect("输入消息")

    outside = cli.cwd.parent / "outside-marker"
    outside.write_text("outside contents", encoding="utf-8")
    outside_path = shlex.quote(str(outside.resolve()))
    health_url = shlex.quote(f"{endpoint}/health")
    for decision, marker, prompt in (
        ("n", "declined-marker", "Create the first marker"),
        ("y", "approved-marker", "Create the second marker"),
    ):
        command = (
            f"touch {marker} && ! cat {outside_path} && ! touch {outside_path}.created "
            f"&& command -v curl >/dev/null "
            f"&& ! curl --noproxy '*' --silent --output /dev/null --max-time 2 {health_url}"
        )
        cli.tool_call = {"name": "shell", "arguments": {"command": command, "timeout_secs": 10}}
        before = len(cli.requests)
        terminal.submit(prompt)
        terminal.expect("需要批准 · shell", requests=before + 1, timeout=25)
        terminal.expect(f"• 调用中 · shell · touch {marker}")
        require(not (cli.cwd / marker).exists(), "command started before approval")
        terminal.key(decision)
        status = "已完成" if decision == "y" else "失败"
        terminal.expect(f"• {status} · shell · touch {marker}", requests=before + 2, timeout=25)
        terminal.expect(f"Yoke\n{REPLY}")
        result = (cli.requests[-1]["tool_results"] or "").lower()
        if decision == "n":
            require("refused" in result and not (cli.cwd / marker).exists(), "denial did not stop the command")
        else:
            require((cli.cwd / marker).exists(), f"the approved command did not reach execution: {result}")
            require("outside contents" not in result and "shell exited" not in result,
                    f"the approved command could read or write outside: {result}")
            require(not outside.with_suffix(".created").exists(), "the command wrote outside the sandbox")

    interrupted = "Create the cancelled marker"
    cli.tool_call = {"name": "shell", "arguments": {"command": "touch cancelled-marker", "timeout_secs": 3}}
    before = len(cli.requests)
    terminal.submit(interrupted)
    terminal.expect("需要批准 · shell", requests=before + 1, timeout=25)
    terminal.key("Escape")
    terminal.expect("已中断", timeout=8)
    terminal.expect(f"\n› {interrupted}\n")
    require(not (cli.cwd / "cancelled-marker").exists(), "Escape allowed a pending command to run")
    exit_terminal(terminal)

    before = len(cli.requests)
    terminal.close()
    terminal.start()
    terminal.expect("输入消息")
    terminal.submit("/permissions read-only")
    terminal.expect("权限：Read Only")
    terminal.submit("/resume")
    screen = terminal.expect(f"› {PROMPT}")
    match = re.search(r"\b[0-9a-f]{32}\b", screen)
    require(match is not None, "resume picker did not show the saved session ID")
    terminal.key("Enter")
    screen = terminal.expect(REPLY)
    require("Ask for approval" in screen, "resume did not reset permissions")
    require(interrupted not in screen and len(cli.requests) == before, "resume included an interrupted turn or called the model")
    terminal.submit("/permissions read-only")
    terminal.expect("权限：Read Only")
    terminal.submit(f"/resume {match[0]}")
    screen = terminal.expect("Ask for approval", absent="权限：Read Only")
    require("legacy-model" in screen.splitlines()[0], "resume did not show the current model in the header")
    terminal.submit("Continue the earlier conversation")
    terminal.expect(f"Continue the earlier conversation\n\nYoke\n{REPLY}", requests=before + 1, timeout=25)
    require(cli.requests[before]["prompt_received"], "the resumed conversation did not send its saved context")
    VERIFY["check_route"](cli.requests[before:], "/legacy", "legacy-model", "legacy")
    terminal.submit("/new")
    terminal.expect("输入消息", absent="Continue the earlier conversation")
    terminal.submit(f"/resume {match[0]}")
    terminal.expect("Continue the earlier conversation")
    require(len(cli.requests) == before + 1, "new or resume sent a model request")
    exit_terminal(terminal)


def select_model(terminal, cli, endpoint):
    cli.legacy_config(endpoint)
    model = "shared-fixture-model"
    keys = VERIFY["KEYS"]
    with cli.config.open("a", encoding="utf-8") as config:
        for provider, credential in (("alpha", "default"), ("beta", "selected")):
            config.write(
                f'\n[providers.{provider}]\n'
                f'base_url = "{endpoint}/{provider}"\n'
                f'models = ["{model}"]\n'
                f'api_key = "{keys[credential]}"\n'
            )

    terminal.start()
    terminal.expect("输入消息")
    terminal.submit("/models")
    terminal.expect("› 默认模型 · legacy-model  当前")
    terminal.key("Down")
    terminal.expect(f"› {model} · alpha")
    terminal.key("Down")
    terminal.expect(f"› {model} · beta")
    terminal.key("Enter")
    terminal.expect(f"模型：{model} · beta")

    before = len(cli.requests)
    terminal.submit("Use the selected model")
    terminal.expect(REPLY, requests=before + 1, timeout=25)
    VERIFY["check_route"](cli.requests[before:], "/beta", model, "selected")

    terminal.submit("/models")
    terminal.expect(f"› {model} · beta  当前")
    terminal.key("Up")
    terminal.key("Up")
    terminal.expect("› 默认模型 · legacy-model")
    terminal.key("Enter")
    terminal.expect("模型：legacy-model")
    exit_terminal(terminal)


def exercise_reasoning(terminal, cli, endpoint):
    cli.legacy_config(endpoint)
    text = VERIFY["REASONING_TEXT"]
    prompt = "Show the reasoning before the reply"
    gate = threading.Event()
    cli.reasoning = text
    cli.reasoning_gate = gate
    cli.reply_text = f"{REPLY} `fixture.rs`"
    try:
        terminal.start()
        terminal.expect("输入消息")
        terminal.submit(prompt)
        terminal.expect(text, absent=REPLY, timeout=8)
        gate.set()
        terminal.expect(f"Yoke\n{REPLY} fixture.rs", timeout=12)
        exit_terminal(terminal)
        terminal.close()

        root = cli.config.parent / "sessions"
        logs = list(root.glob("*/logs/yoke.jsonl"))
        records = [
            [json.loads(line) for line in log.read_text(encoding="utf-8").splitlines()]
            for log in logs
        ]
        require(any(
            row and row[0].get("format") == "rig-session/4"
            and text in json.dumps(row, ensure_ascii=False)
            for row in records
        ), "the reasoning was not written to a native Rig JSONL log")
        require(not (cli.config.parent / "sessions.sqlite3").exists(), "Yoke created a SQLite session database")

        terminal.start()
        terminal.expect("输入消息")
        terminal.submit("/resume")
        terminal.expect(f"› {prompt}")
        terminal.key("Enter")
        terminal.expect(f"思考\n{text}")
        terminal.expect(f"Yoke\n{REPLY} fixture.rs")
        exit_terminal(terminal)
    finally:
        gate.set()
        cli.reasoning = None
        cli.reasoning_gate = None
        cli.reply_text = REPLY


def cancel_waiting_response(terminal, cli):
    started = threading.Event()
    finish = threading.Event()

    class WaitingResponses(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            self.rfile.read(int(self.headers["Content-Length"]))
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            started.set()
            finish.wait(timeout=20)

    with ThreadingHTTPServer(("127.0.0.1", 0), WaitingResponses) as server:
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            cli.legacy_config(f"http://127.0.0.1:{server.server_port}")
            terminal.start()
            terminal.expect("输入消息")
            prompt = "Wait for the model response"
            terminal.submit(prompt)
            terminal.expect("Esc 中断")
            require(started.wait(timeout=15), "the model stream did not open")
            terminal.key("Escape")
            terminal.expect("已中断", timeout=8)
            terminal.expect(f"\n› {prompt}\n")
            exit_terminal(terminal)
        finally:
            finish.set()
            server.shutdown()
            worker.join()


def exercise_hot_reload(terminal, cli):
    entry = cli.cwd / "ui/App.tsx"
    entry.parent.mkdir()
    source = (ROOT / "ui/App.tsx").read_text(encoding="utf-8")
    entry.write_text(source, encoding="utf-8")

    terminal.start()
    terminal.expect("输入消息")
    terminal.submit("/status")
    terminal.expect("模型：模型未就绪")
    terminal.type("Draft during reload")
    terminal.expect("› Draft during reload")

    updated = source.replace('text-composer-prompt">›</Text>', 'text-composer-prompt">#</Text>')
    entry.write_text(updated, encoding="utf-8")
    screen = terminal.expect("# Draft during reload")
    require("模型：模型未就绪" in screen, "hot reload cleared the transcript")

    entry.write_text("const = ;", encoding="utf-8")
    terminal.expect("Development error")
    entry.write_text(updated, encoding="utf-8")
    screen = terminal.expect("# Draft during reload")
    require("Development error" not in screen, "the corrected source did not clear the diagnostics")
    exit_terminal(terminal)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, default=ROOT / "target/debug/yoke")
    parser.add_argument("--dev", action="store_true", help="verify hot reload with a tui-dev build")
    args = parser.parse_args()
    binary = args.bin.resolve()
    tmux = shutil.which("tmux")
    require(tmux is not None, "install tmux to run the TUI test")
    with tempfile.TemporaryDirectory(prefix="yoke-tui-", dir="/tmp") as scratch:
        root = Path(scratch)
        cli = VERIFY["Cli"](binary, root, [])
        cli.env.update(HTTP_PROXY="http://127.0.0.1:1", HTTPS_PROXY="http://127.0.0.1:1",
                       NO_PROXY="127.0.0.1,localhost")
        terminal = Terminal(tmux, cli, root / "tmux.sock")
        try:
            if args.dev:
                exercise_hot_reload(terminal, cli)
                print("PASS TUI hot reload preserves the draft and transcript and recovers from a build error")
                return
            with VERIFY["responses_server"](cli.requests, cli) as endpoint:
                exercise_clipboard(terminal, cli, endpoint)
                terminal.close()
                exercise(terminal, cli, endpoint)
                terminal.close()
                select_model(terminal, cli, endpoint)
                terminal.close()
                exercise_reasoning(terminal, cli, endpoint)
                terminal.close()
                exercise_mouse_selection(terminal, cli, endpoint)
            terminal.close()
            cancel_waiting_response(terminal, cli)
        except Exception:
            print(terminal.screen)
            print(f"Model requests: {cli.requests}")
            raise
        finally:
            terminal.close()
    print("PASS TUI clipboard, mouse selection, composer focus, tool status, completion, history, model routing, skills, permissions, interruption, reasoning, and JSONL resume")


if __name__ == "__main__":
    main()
