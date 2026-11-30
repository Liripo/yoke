#!/usr/bin/env python3
"""Drive Yoke's terminal UI in a disposable tmux session and a local model fixture."""

import argparse
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile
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

    def key(self, key):
        self.run("send-keys", key)

    def submit(self, text):
        self.type(text)
        self.key("Enter")

    def expect(self, text, *, requests=0, timeout=12):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            self.screen = self.run("capture-pane", "-p")
            lines = "\n".join(line.rstrip(" │┃").strip() for line in self.screen.splitlines())
            if text in lines and len(self.cli.requests) >= requests:
                return self.screen
            time.sleep(0.1)
        raise RuntimeError(f"expected {text!r} in the terminal and {requests} model requests")


def write_skill(root, name, description, body="Use the fixture instructions."):
    skill = root / name / "SKILL.md"
    skill.parent.mkdir(parents=True, exist_ok=True)
    skill.write_text(f"---\nname: {name}\ndescription: {description}\n---\n\n{body}\n", encoding="utf-8")


def exercise(terminal, cli, endpoint):
    home = Path(cli.env["HOME"])
    yoke_skills = home / ".yoke/skills"
    user_skills = home / ".agents/skills"
    project_skills = cli.cwd / ".agents/skills"
    write_skill(user_skills, "global", "Shared user skill")
    write_skill(user_skills, "personal", "Overridden user skill")
    write_skill(yoke_skills, "personal", "Yoke user skill")
    write_skill(yoke_skills, "shared", "Overridden Yoke skill")
    write_skill(project_skills, "shared", "Project skill", VERIFY["FILE_TEXT"])
    cli.config.write_text('provider = "fixture-missing"\n', encoding="utf-8")

    terminal.start()
    terminal.expect("输入消息")
    terminal.type("/")
    terminal.expect("› /help")
    terminal.key("Down")
    terminal.expect("› /status")
    terminal.key("Up")
    terminal.expect("› /help")
    terminal.type("mo")
    terminal.expect("› /model")
    terminal.key("Tab")
    terminal.expect("\n/model\n")
    terminal.submit("fixture-ui-model")
    terminal.expect("模型：fixture-ui-model")
    terminal.submit("/__unknown")
    terminal.expect("未知命令 /__unknown")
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
    require(not (cli.cwd / "denied.txt").exists(), "default TUI permissions allowed a write")

    terminal.submit("/model fixture-next-model")
    terminal.expect("模型：fixture-next-model")
    terminal.type("/permissions w")
    terminal.expect("› /permissions workspace-write")
    terminal.key("Tab")
    terminal.expect("\n/permissions workspace-write\n")
    terminal.key("Enter")
    terminal.expect("权限：workspace-write")
    cli.tool_call = {"name": "file_write", "arguments": {"path": "allowed.txt", "content": "allowed"}}
    terminal.type("/skills sh")
    terminal.expect("› /skills shared")
    terminal.key("Tab")
    terminal.expect("\n/skills shared\n")
    terminal.submit("Write a fixture note")
    terminal.expect("你\n/skills shared Write a fixture note", requests=4, timeout=25)
    request = cli.requests[2]
    VERIFY["check_route"](cli.requests[2:], "/legacy", "fixture-next-model", "legacy")
    require(request["fixture_read"], "selected project skill did not reach the model")
    require(request["prompt_received"], "settings change lost the previous conversation")
    require((cli.cwd / "allowed.txt").read_text() == "allowed", "new permissions did not allow a workspace write")

    terminal.submit("Summarize the result")
    terminal.expect(f"你\nSummarize the result\n\nYoke\n{REPLY}", requests=5, timeout=25)
    require(cli.requests[4]["fixture_read"], "the next turn lost the skill turn's context")

    terminal.key("C-c")
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        if terminal.run("display-message", "-p", "#{pane_dead}:#{pane_dead_status}") == "1:0":
            return
        time.sleep(0.1)
    raise RuntimeError("Ctrl+C did not exit Yoke cleanly")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, default=ROOT / "target/debug/yoke")
    binary = parser.parse_args().bin.resolve()
    tmux = shutil.which("tmux")
    require(tmux is not None, "install tmux to run the TUI test")
    with tempfile.TemporaryDirectory(prefix="yoke-tui-", dir="/tmp") as scratch:
        root = Path(scratch)
        cli = VERIFY["Cli"](binary, root, [])
        cli.env.update(HTTP_PROXY="http://127.0.0.1:1", HTTPS_PROXY="http://127.0.0.1:1",
                       NO_PROXY="127.0.0.1,localhost")
        terminal = Terminal(tmux, cli, root / "tmux.sock")
        try:
            with VERIFY["responses_server"](cli.requests, cli) as endpoint:
                exercise(terminal, cli, endpoint)
        except Exception:
            print(terminal.screen)
            print(f"Model requests: {cli.requests}")
            raise
        finally:
            terminal.close()
    print("PASS TUI keyboard, skills, retry, permissions, model switching, and conversation history")


if __name__ == "__main__":
    main()
