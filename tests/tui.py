#!/usr/bin/env python3
"""Drive Yoke's terminal UI in a disposable tmux session and a local model fixture."""

import argparse
from collections import deque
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

    def start(self, *args):
        env = {**self.cli.env, "TERM": "tmux-256color"}
        self.run(
            "new-session", "-d", "-s", "verify", "-x", "108", "-y", "30", "-c", str(self.cli.cwd),
            "/usr/bin/env", "-i", *(f"{key}={value}" for key, value in env.items()), str(self.cli.binary), *args,
        )
        self.run("set-option", "-w", "remain-on-exit", "on")

    def close(self):
        subprocess.run(self.command + ["kill-server"], capture_output=True, timeout=5)

    def type(self, text):
        self.run("send-keys", "-l", "--", text)

    def paste(self, text):
        self.run("set-buffer", "-b", "yoke-test-paste", "--", text)
        self.run("paste-buffer", "-d", "-p", "-b", "yoke-test-paste")

    def drag(self, row, start, end):
        self.type(f"\x1b[<0;{start};{row}M\x1b[<32;{end};{row}M\x1b[<0;{end};{row}m")

    def click_text(self, text):
        screen = self.expect(text)
        row, line = next((row, line) for row, line in enumerate(screen.splitlines(), 1) if text in line)
        column = line.index(text) + 1
        self.type(f"\x1b[<0;{column};{row}M\x1b[<0;{column};{row}m")

    def key(self, key):
        self.run("send-keys", key)

    def submit(self, text):
        self.type(text)
        self.key("Enter")

    def expect(self, text, *, absent=None, requests=0, timeout=12):
        excluded = (absent,) if isinstance(absent, str) else absent or ()
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            self.screen = self.run("capture-pane", "-p")
            lines = "\n".join(line.rstrip(" │┃").strip() for line in self.screen.splitlines())
            if (
                text in lines
                and all(value not in lines for value in excluded)
                and len(self.cli.requests) >= requests
            ):
                return self.screen
            if self.run("display-message", "-p", "#{pane_dead}") == "1":
                break
            time.sleep(0.1)
        raise RuntimeError(f"expected {text!r} in the terminal and {requests} model requests")

    def expect_clipboard(self, text):
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            copied = self.run("show-buffer")
            if copied == text:
                return
            time.sleep(0.05)
        raise RuntimeError(f"expected {text!r} on the clipboard, found {copied!r}")

    def expect_ready(self, *, requests=0):
        return self.expect("› 输入消息", absent=("Esc 中断", "需要批准", "正在中断"), requests=requests)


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


def configure_project_trust(cli, directory, trust):
    with cli.config.open("a", encoding="utf-8") as config:
        config.write(f"\n[projects.{json.dumps(str(directory.resolve()), ensure_ascii=False)}]\n"
                     f'trust_level = "{trust}"\n')


def exercise_terminal_defaults(tmux, binary, root):
    root.mkdir()
    cli = VERIFY["Cli"](binary, root, [])
    terminal = Terminal(tmux, cli, root / "tmux.sock")
    repository = cli.cwd
    try:
        with VERIFY["responses_server"](cli.requests, cli) as endpoint:
            cli.legacy_config(endpoint)
            terminal.start()
            terminal.expect("legacy-model", absent="目录访问")
            terminal.expect("Workspace", absent="Ask for approval")
            cli.tool_call = {"name": "shell", "arguments": {
                "command": "touch ../outside-default.txt", "sandbox_permissions": "require_escalated",
                "justification": "Try a broad escalation from the default workspace mode.",
            }}
            terminal.submit("Try to create a file outside the standalone folder")
            terminal.expect_ready(requests=2)
            require("escalation is unavailable" in cli.requests[-1]["tool_results"] and
                    not (root / "outside-default.txt").exists(), "standalone defaults allowed shell escalation")
            exit_terminal(terminal)
            terminal.close()

            (repository / ".git").mkdir()
            nested = repository / "subproject"
            nested.mkdir()
            cli.cwd = nested
            terminal.start()
            terminal.expect("目录访问")
            terminal.expect(str(repository.resolve()))
            terminal.expect("› 信任并继续")
            terminal.expect("Read Only")
            terminal.key("Down")
            terminal.expect("› 退出")
            terminal.key("Enter")
            terminal.expect("Pane is dead")
            require(terminal.run("display-message", "-p", "#{pane_dead_status}") == "0",
                    "declining directory trust did not exit cleanly")
            require("trust_level" not in cli.config.read_text(encoding="utf-8") and len(cli.requests) == 2,
                    "declining directory trust saved settings or sent inference")
            terminal.close()

            terminal.start()
            terminal.expect("› 信任并继续")
            terminal.key("Enter")
            terminal.expect("Ask for approval", absent="目录访问")
            terminal.expect("legacy-model")
            config = cli.config.read_text(encoding="utf-8")
            require(f'[projects."{repository.resolve()}"]' in config and 'trust_level = "trusted"' in config,
                    "trust confirmation did not persist the repository root")
            exit_terminal(terminal)
            terminal.close()

            terminal.start()
            terminal.expect("Ask for approval", absent="目录访问")
            exit_terminal(terminal)
            terminal.close()

            cli.config.write_text(config.replace('trust_level = "trusted"', 'trust_level = "untrusted"'), encoding="utf-8")
            terminal.start()
            terminal.expect("› 以受限设置打开")
            terminal.key("Enter")
            terminal.expect("Workspace · 不受信任", absent="目录访问")
            marker = nested / "restricted.txt"
            cli.tool_call = {"name": "shell", "arguments": {"command": "printf ok > restricted.txt"}}
            terminal.submit("Create restricted.txt")
            terminal.expect("需要批准 · shell", requests=3)
            require(not marker.exists(), "an untrusted project's command executed before approval")
            terminal.key("y")
            terminal.expect_ready(requests=4)
            require(marker.read_text(encoding="utf-8") == "ok", "the approved command did not run")
            require('trust_level = "untrusted"' in cli.config.read_text(encoding="utf-8"),
                    "opening the restricted project changed saved trust")
            exit_terminal(terminal)
    except Exception:
        print(terminal.screen)
        raise
    finally:
        terminal.close()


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
        prompt = "Select part of the reply"
        terminal.submit(prompt)
        terminal.expect(f"Yoke\n{REPLY}", requests=before + 1, timeout=25)
        screen = terminal.run("capture-pane", "-p")
        lines = screen.splitlines()
        index = next(i for i, line in enumerate(lines) if f"› {prompt}" in line)
        require(not lines[index - 1].strip() and not lines[index + 1].strip(),
                "the user message is missing its vertical padding")
        column = lines[index].index(prompt) + 1
        before_copy = terminal.run("capture-pane", "-ep").splitlines()[index - 1]
        terminal.run("set-buffer", "--", "before selection")
        terminal.drag(index + 1, column, column + len(prompt))
        terminal.expect_clipboard(prompt)
        flash = terminal.run("capture-pane", "-ep").splitlines()[index - 1]
        require(flash != before_copy, "copy did not extend the selection background into the padding")
        deadline = time.monotonic() + 2
        while terminal.run("capture-pane", "-ep").splitlines()[index - 1] != before_copy:
            require(time.monotonic() < deadline, "the copy highlight did not return to its original size")
            time.sleep(0.025)
        require(not re.search(r"(?m)^\s*你\s*$", screen), "the prompt has a visible speaker label")
        row, line = next((row, line) for row, line in enumerate(screen.splitlines(), 1) if REPLY in line)
        start = line.index(REPLY) + 1
        end = start + 6
        terminal.drag(row, start, end)
        deadline = time.monotonic() + 5
        while terminal.run("show-buffer") == prompt and time.monotonic() < deadline:
            time.sleep(0.05)
        copied = terminal.run("show-buffer")
        require(copied.startswith(REPLY[:3]) and copied != REPLY, f"unexpected drag selection: {copied!r}")

        terminal.type("中文x")
        terminal.expect("› 中文x")
        terminal.key("C-v")
        terminal.expect(f"› 中文x{copied}")
        terminal.drag(row, start, end)
        terminal.paste("后续")
        terminal.expect(f"› 中文x{copied}后续")

        model_id = "legacy-model"
        lines = terminal.expect(f"{model_id}").splitlines()
        column = lines[-1].index(model_id) + 1
        terminal.drag(len(lines), column, column + len(model_id))
        terminal.expect_clipboard(model_id)
        terminal.paste("!")
        terminal.expect(f"› 中文x{copied}后续!")

        terminal.key("C-u")
        terminal.expect_ready()
        terminal.type("Draft for copying")
        lines = terminal.expect("› Draft for copying").splitlines()
        row, line = next((row, line) for row, line in enumerate(lines, 1) if "Draft for copying" in line)
        column = line.index("Draft") + 1
        terminal.drag(row, column, column + len("Draft"))
        terminal.expect_clipboard("Draft")
        terminal.key("End")
        require(len(cli.requests) == before + 1, "restoring focus submitted the draft")
        exit_terminal(terminal)
    finally:
        cli.env.pop("SSH_CONNECTION", None)


def exercise_approval_modes(tmux, binary, root):
    root.mkdir()
    cli = VERIFY["Cli"](binary, root, [])
    terminal = Terminal(tmux, cli, root / "tmux.sock")
    outside = cli.cwd.parent / "ask-outside.txt"
    try:
        with VERIFY["responses_server"](cli.requests, cli) as endpoint:
            cli.legacy_config(endpoint)
            configure_project_trust(cli, cli.cwd, "trusted")
            terminal.start()
            terminal.expect("试试：梳理这个项目")
            terminal.expect("legacy-model", absent="思考 中")

            marker = "session-approved.txt"
            build = cli.cwd / "target"
            build.mkdir()
            (build / "artifact").write_text("build output", encoding="utf-8")
            os.link(build / "artifact", build / "artifact-copy")
            outside_source = cli.cwd.parent / "outside-source.txt"
            outside_source.write_text("outside value", encoding="utf-8")
            os.link(outside_source, cli.cwd / "outside-link.txt")
            protected = cli.cwd / ".aws" / "config"
            protected.parent.mkdir()
            protected.write_text("protected value", encoding="utf-8")
            outside_path = shlex.quote(str(outside.resolve()))
            health_url = shlex.quote(f"{endpoint}/health")
            command = (
                f"ls target >/dev/null && printf x >> {marker} && ! touch {outside_path} "
                f"&& ! (printf changed > .aws/config) "
                f"&& command -v curl >/dev/null "
                f"&& ! curl --noproxy '*' --silent --output /dev/null --max-time 2 {health_url}"
            )
            before = len(cli.requests)
            cli.tool_call = {"name": "shell", "arguments": {"command": command, "timeout_secs": 10}}
            terminal.submit("Run a command with default sandbox permissions")
            terminal.expect_ready(requests=before + 2)
            require((cli.cwd / marker).is_file() and (cli.cwd / marker).read_text() == "x" and not outside.exists(),
                    f"unrelated hard links blocked a sandboxed command: {cli.requests[-1]['tool_results']}")
            require(protected.read_text(encoding="utf-8") == "protected value", "the sandbox allowed a protected write")
            require("exited" not in cli.requests[-1]["tool_results"], "the shell did not enforce the configured restrictions")

            terminal.submit("/effort")
            terminal.expect("当前模型没有可选的思考档位。", absent="legacy-model ·")
            terminal.submit("/models gpt-5.4")
            terminal.expect("gpt-5.4 · Default")
            terminal.submit("/models gpt-6.2-sol")
            terminal.expect("gpt-6.2-sol · medium")
            terminal.submit("/effort")
            terminal.expect("› medium  当前")
            terminal.expect("xhigh")
            terminal.expect("max")
            terminal.key("Down")
            terminal.expect("› high")
            terminal.key("Enter")
            terminal.expect("Reasoning effort: high")
            terminal.expect("gpt-6.2-sol · high")

            for decision, prompt, content in (
                ("deny", "Reject an outside write", "refused"),
                ("approve", "Approve an outside write", "approved"),
                ("interrupt", "Cancel another outside write", "cancelled"),
            ):
                before = len(cli.requests)
                cli.tool_call = {"name": "file_write", "arguments": {"path": "../ask-outside.txt", "content": content}}
                terminal.submit(prompt)
                terminal.expect("需要批准 · file_write", requests=before + 1)
                terminal.expect("等待你批准 · Esc 收起")
                terminal.expect(str(outside.resolve()))
                terminal.expect("› [Y] 批准一次", absent="[A] 以后允许")
                if decision == "interrupt":
                    require(outside.read_text() == "approved", "an earlier approval was reused")
                    terminal.key("Escape")
                    terminal.expect("审批待确认 · Enter 返回", absent=("› [Y] 批准一次", "已中断"))
                    require(len(cli.requests) == before + 1, "closing the menu resolved the approval")
                    terminal.key("Enter")
                    terminal.expect("› [Y] 批准一次", absent="审批待确认")
                    terminal.key("Escape")
                    terminal.expect("审批待确认 · Enter 返回")
                    terminal.key("Escape")
                    terminal.expect("已中断", absent="需要批准 · file_write")
                    require(outside.read_text() == "approved", "cancelling replaced the approved file")
                else:
                    require(not outside.exists(), "outside file was written before approval")
                    if decision == "deny":
                        terminal.key("Escape")
                        terminal.expect("审批待确认 · Enter 返回")
                        terminal.submit("/permissions")
                        terminal.expect("› Ask for approval", absent="选择工具权限")
                        terminal.key("Up")
                        terminal.expect("› Read Only")
                        terminal.key("Enter")
                        terminal.expect("权限：Read Only · 下一轮生效")
                        require(len(cli.requests) == before + 1 and not outside.exists(),
                                "setting the next permission resolved the current approval")
                        terminal.type("Follow up with a read-only turn")
                        terminal.expect("› Follow up with a read-only turn")
                        terminal.key("Enter")
                        terminal.expect("› [Y] 批准一次")
                        terminal.key("Down")
                        terminal.expect("› [N] 不同意")
                        terminal.key("Enter")
                    else:
                        terminal.key("y")
                    terminal.expect(REPLY, requests=before + 2)
                    if decision == "deny":
                        require(not outside.exists(), "rejecting did not stop the outside write")
                        terminal.expect("› Follow up with a read-only turn", absent="需要批准 · file_write", requests=before + 2)
                        cli.tool_call = {"name": "file_write", "arguments": {"path": "read-only-marker", "content": "fixture"}}
                        terminal.key("Enter")
                        terminal.expect("需要批准 · file_write", requests=before + 3)
                        require(not (cli.cwd / "read-only-marker").exists(), "the next turn ignored Read Only")
                        terminal.key("n")
                        terminal.expect_ready(requests=before + 4)
                        terminal.submit("/effort auto")
                        terminal.expect("用法：/effort [default|low|medium|high|xhigh|max]")
                        terminal.expect("gpt-6.2-sol · high")
                    else:
                        terminal.expect_ready()
                        require(outside.read_text() == "approved", "approving did not write the outside file")

            terminal.run("send-keys", "-N", str(len("Cancel another outside write")), "BSpace")
            terminal.expect("› 输入消息")
            terminal.submit("/new")
            terminal.expect("试试：梳理这个项目", absent="会话 ")
            terminal.expect("legacy-model")
            exercise_escalation(terminal, cli)
            exit_terminal(terminal)
    finally:
        terminal.close()


def exercise_escalation(terminal, cli):
    outside = cli.cwd.parent / "shell-escalation.txt"
    (cli.cwd / "seed.txt").write_text("x", encoding="utf-8")
    command = "cp seed.txt ../shell-escalation.txt"
    before = len(cli.requests)
    cli.tool_call = {"name": "shell", "arguments": {"command": command}}
    terminal.submit("Try a write that the workspace sandbox blocks")
    terminal.expect_ready(requests=before + 2)
    require(not outside.exists(), "a default command wrote outside the workspace")
    require("require_escalated" in cli.requests[-1]["tool_results"], "sandbox failure did not describe how to request access")

    arguments = {
        "command": command,
        "sandbox_permissions": "require_escalated",
        "justification": "The fixture writes one marker next to the workspace.",
        "prefix_rule": ["cp", "seed.txt"],
    }
    rules_path = cli.config.parent / "rules" / "commands.toml"
    project_key = json.dumps(str(cli.cwd.resolve()), ensure_ascii=False)
    with cli.config.open("a", encoding="utf-8") as config:
        config.write(f"\n[[projects.{project_key}.command_approvals]]\n"
                     'scope = "full-access"\nprefix = ["touch", "../legacy-approval.txt"]\n')
    original_config = cli.config.read_text(encoding="utf-8")
    project_rule_header = f"[[projects.{project_key}.command_approvals]]"
    legacy_global_rule = ('[[command_approvals]]\n'
                          'scope = "full-access"\nprefix = ["touch", "../legacy-global-rule.txt"]\n')
    original_rules = (legacy_global_rule + f"\n{project_rule_header}\n"
                      'scope = "full-access"\nprefix = ["touch", "../legacy-rules-file.txt"]\n')
    rules_path.parent.mkdir()
    rules_path.write_text(original_rules, encoding="utf-8")
    legacy_files = ("legacy-approval.txt", "legacy-rules-file.txt")
    for name in legacy_files:
        before = len(cli.requests)
        cli.tool_call = {"name": "shell", "arguments": {**arguments, "command": f"touch ../{name}"}}
        terminal.submit(f"Use the project approval previously saved for {name}")
        terminal.expect_ready(requests=before + 2)
        require((cli.cwd.parent / name).is_file(), f"the existing approval stopped working for {name}")

    before = len(cli.requests)
    cli.tool_call = {"name": "shell", "arguments": {**arguments, "command": "touch ../legacy-global-rule.txt"}}
    terminal.submit("Require approval despite a legacy global rule")
    terminal.expect("› [Y] 批准一次", requests=before + 1)
    terminal.key("n")
    terminal.expect_ready(requests=before + 2)
    require(not (cli.cwd.parent / "legacy-global-rule.txt").exists(), "the old global rule still granted approval")

    expected = None
    for prompt, choice, value in (
        ("Decline the escalated shell command", "n", None),
        ("Allow the escalated shell command once", "Enter", "x"),
        ("Approve future copies with this command prefix", "A", "x"),
        ("Repeat the same escalation", None, "x"),
    ):
        before = len(cli.requests)
        cli.tool_call = {"name": "shell", "arguments": arguments}
        terminal.submit(prompt)
        if choice is not None:
            terminal.expect("在沙箱外运行，使用 Yoke 进程的文件与网络权限", requests=before + 1)
            terminal.expect(arguments["justification"])
            terminal.expect("› [Y] 批准一次")
            terminal.expect("[A] 以后允许以 cp seed.txt 开头的命令（仅当前项目）")
            require((outside.read_text(encoding="utf-8") if outside.exists() else None) == expected,
                    "the escalation modified the file before approval")
            terminal.key(choice)
        terminal.expect_ready(requests=before + 2)
        if choice == "n":
            require("refused" in cli.requests[-1]["tool_results"], "the provider did not receive the refusal")
        expected = value
        require((outside.read_text(encoding="utf-8") if outside.exists() else None) == expected,
                "the escalation did not match the approval decision")
        if choice in ("n", "Enter"):
            require(rules_path.read_text(encoding="utf-8") == original_rules, "decline or approve once rewrote the rules")
    rules = rules_path.read_text(encoding="utf-8")
    require(legacy_global_rule in rules, "saving a project approval removed the old global record")
    require(f'{project_rule_header}\nscope = "full-access"\nprefix = ["cp", "seed.txt"]' in rules
            and rules.count('prefix = ["cp", "seed.txt"]') == 1,
            "the reusable prefix was not saved once under the current project")
    require(cli.config.read_text(encoding="utf-8") == original_config, "an approval rewrote config.toml")

    terminal.submit("/new")
    terminal.expect("试试：梳理这个项目")
    exit_terminal(terminal)
    terminal.close()
    terminal.start()
    terminal.expect("Ask for approval")
    before = len(cli.requests)
    cli.tool_call = {"name": "shell", "arguments": {**arguments, "command": "cp 'seed.txt' ../prefix-reused.txt"}}
    terminal.submit("Copy the same source to a different filename after restarting")
    terminal.expect_ready(requests=before + 2)
    require((cli.cwd.parent / "prefix-reused.txt").read_text(encoding="utf-8") == "x",
            "the persisted argument prefix did not cover a similar command")

    subprocess.run(["git", "init", "--quiet", "--template="], cwd=cli.cwd, env=cli.env, check=True, timeout=5)
    git_arguments = {**arguments, "prefix_rule": ["git", "status"], "justification": "Verify the status prefix approval."}
    before = len(cli.requests)
    cli.tool_call = {"name": "shell", "arguments": {**git_arguments, "command": "git status --short"}}
    terminal.submit("Remember the git status prefix")
    terminal.expect("[A] 以后允许以 git status 开头的命令（仅当前项目）", requests=before + 1)
    terminal.key("a")
    terminal.expect_ready(requests=before + 2)
    require("?? seed.txt" in cli.requests[-1]["tool_results"], "git status did not report the fixture file")

    before = len(cli.requests)
    cli.tool_call = {"name": "shell", "arguments": {**git_arguments, "command": "git status --porcelain"}}
    terminal.submit("Reuse the git status prefix with another flag")
    terminal.expect_ready(requests=before + 2)
    require("?? seed.txt" in cli.requests[-1]["tool_results"], "git status did not reuse the saved prefix")

    before = len(cli.requests)
    cli.tool_call = {"name": "shell", "arguments": {
        **arguments,
        "command": "cp seed.txt ../chain-first.txt && cp seed.txt ../chain-second.txt && cp seed.txt ../chain-third.txt",
    }}
    terminal.submit("Run three commands covered by the saved prefix")
    terminal.expect_ready(requests=before + 2)
    for name in ("chain-first.txt", "chain-second.txt", "chain-third.txt"):
        require((cli.cwd.parent / name).read_text(encoding="utf-8") == "x", f"{name} was not written")

    before = len(cli.requests)
    cli.tool_call = {"name": "shell", "arguments": {"command": "cp seed.txt ../scope-check.txt"}}
    terminal.submit("Try running the approved prefix with default sandbox permissions")
    terminal.expect_ready(requests=before + 2)
    require(not (cli.cwd.parent / "scope-check.txt").exists(), "a saved prefix granted an unsolicited escalation")

    for prompt, command, reusable in (
        ("An unapproved command after && still needs approval", "cp seed.txt ../chain-blocked.txt && touch changed.txt",
         "以后允许以 touch changed.txt 开头的命令"),
        ("A partial argument match still needs approval", "cp seed.txt.other ../shell-escalation.txt", None),
        ("A redirection needs an exact script approval", command + " > changed.txt", "以后允许这条完整命令"),
        ("A substitution still needs approval", "cp seed.txt ../shell-escalation.txt$(touch changed.txt)", None),
    ):
        before = len(cli.requests)
        cli.tool_call = {"name": "shell", "arguments": {**arguments, "command": command}}
        terminal.submit(prompt)
        terminal.expect("› [Y] 批准一次", absent="[A] 以后允许" if reusable is None else None, requests=before + 1)
        if reusable is not None:
            terminal.expect(f"[A] {reusable}")
        terminal.key("Up")
        terminal.expect("› [N] 不同意")
        terminal.key("Enter")
        terminal.expect_ready(requests=before + 2)
        require(outside.read_text(encoding="utf-8") == expected and not (cli.cwd / "changed.txt").exists(),
                "a previous approval affected another command or session")
    require(not (cli.cwd.parent / "chain-blocked.txt").exists(),
            "the first command ran before the complete chain was approved")

    exact = ": > ../a.txt && ls -l ../a.txt"
    redirected = cli.cwd.parent / "a.txt"
    before = len(cli.requests)
    cli.tool_call = {"name": "shell", "arguments": {**arguments, "command": exact}}
    terminal.submit("Approve this exact redirection and listing")
    terminal.expect("[A] 以后允许这条完整命令（仅当前项目）", requests=before + 1)
    require(not redirected.exists(), "the redirection ran before approval")
    terminal.key("a")
    terminal.expect_ready(requests=before + 2)
    require(redirected.is_file(), "the approved redirection did not run")
    redirected.write_text("existing content", encoding="utf-8")
    exit_terminal(terminal)
    terminal.close()
    terminal.start()
    terminal.expect("Ask for approval")
    before = len(cli.requests)
    cli.tool_call = {"name": "shell", "arguments": {**arguments, "command": exact}}
    terminal.submit("Repeat exactly the same redirected command")
    terminal.expect_ready(requests=before + 2)
    require(redirected.read_text(encoding="utf-8") == "", "the same script did not reuse exact approval")
    require(rules_path.read_text(encoding="utf-8").count(exact) == 1, "the exact rule was saved twice")
    require(cli.config.read_text(encoding="utf-8") == original_config, "an exact approval rewrote config.toml")

    before = len(cli.requests)
    cli.tool_call = {"name": "shell", "arguments": {**arguments, "command": exact.replace("a.txt", "b.txt")}}
    terminal.submit("Try changing the redirection target")
    terminal.expect("[A] 以后允许这条完整命令", requests=before + 1)
    terminal.key("n")
    terminal.expect_ready(requests=before + 2)
    require(not (cli.cwd.parent / "b.txt").exists(), "the exact approval covered a changed path")

    chain = "touch ../chain-marker.txt && ls -l ../chain-marker.txt"
    chain_marker = cli.cwd.parent / "chain-marker.txt"
    for prefix in ("touch ../chain-marker.txt", "ls -l ../chain-marker.txt"):
        before = len(cli.requests)
        cli.tool_call = {"name": "shell", "arguments": {
            **arguments, "command": chain, "prefix_rule": ["ls", "-l", "../chain-marker.txt"],
        }}
        terminal.submit(f"Remember the next unapproved segment: {prefix}")
        terminal.expect(f"[A] 以后允许以 {prefix} 开头的命令（仅当前项目）", requests=before + 1)
        require(not chain_marker.exists(), "the chain ran before every segment was approved for this invocation")
        terminal.key("a")
        terminal.expect_ready(requests=before + 2)
        require(chain_marker.is_file(), "approving the first missing segment did not run the chain once")
        chain_marker.unlink()

    before = len(cli.requests)
    cli.tool_call = {"name": "shell", "arguments": {
        **arguments, "command": f"cp seed.txt ../chain-reused.txt && {chain}",
    }}
    terminal.submit("Reuse all approved prefixes")
    terminal.expect_ready(requests=before + 2)
    require((cli.cwd.parent / "chain-reused.txt").read_text(encoding="utf-8") == "x" and
            (cli.cwd.parent / "chain-marker.txt").is_file(), "the chain did not reuse both rules")

    terminal.submit("/permissions read-only")
    terminal.expect("权限：Read Only")
    marker = cli.cwd / "read-only.txt"
    marker.write_text("original", encoding="utf-8")
    before = len(cli.requests)
    cli.tool_call = {"name": "shell", "arguments": {"command": "cat read-only.txt && printf denied > read-only.txt"}}
    terminal.submit("Read a file, then try to write in the read-only sandbox")
    terminal.expect_ready(requests=before + 2)
    require("original" in cli.requests[-1]["tool_results"], "read-only shell could not read a workspace file")
    require(marker.read_text(encoding="utf-8") == "original", "read-only shell wrote to the workspace")

    before = len(cli.requests)
    cli.tool_call = {"name": "file_write", "arguments": {"path": marker.name, "content": "approved"}}
    terminal.submit("Approve a file edit from Read Only")
    terminal.expect("需要批准 · file_write", requests=before + 1)
    require(marker.read_text(encoding="utf-8") == "original", "read-only file write ran before approval")
    terminal.key("y")
    terminal.expect_ready(requests=before + 2)
    require(marker.read_text(encoding="utf-8") == "approved", "read-only file write did not honor approval")

    exit_terminal(terminal)
    terminal.close()
    cli.cwd = cli.cwd.parent / "another-project"
    cli.cwd.mkdir()
    (cli.cwd / "seed.txt").write_text("second project", encoding="utf-8")
    configure_project_trust(cli, cli.cwd, "trusted")
    terminal.start()
    terminal.expect("Ask for approval")
    redirected.write_text("preserve this content", encoding="utf-8")
    for prompt, script in (
        ("Require a new approval for the saved prefix", "cp seed.txt ../project-rule-check.txt"),
        ("Require a new approval for the exact script", exact),
    ):
        before = len(cli.requests)
        cli.tool_call = {"name": "shell", "arguments": {**arguments, "command": script}}
        terminal.submit(prompt)
        terminal.expect("› [Y] 批准一次", requests=before + 1)
        terminal.key("n")
        terminal.expect_ready(requests=before + 2)
    require(not (cli.cwd.parent / "project-rule-check.txt").exists(), "the prefix approval leaked to another project")
    require(redirected.read_text(encoding="utf-8") == "preserve this content",
            "the exact approval leaked to another project")

    for name in legacy_files:
        marker = cli.cwd.parent / name
        marker.unlink()
        before = len(cli.requests)
        cli.tool_call = {"name": "shell", "arguments": {**arguments, "command": f"touch ../{name}"}}
        terminal.submit(f"Check that the old project approval for {name} stayed local")
        terminal.expect("› [Y] 批准一次", requests=before + 1)
        terminal.key("n")
        terminal.expect_ready(requests=before + 2)
        require(not marker.exists(), f"the old project approval leaked to another project for {name}")


def exercise_model_review(tmux, binary, root):
    root.mkdir()
    cli = VERIFY["Cli"](binary, root, [])
    terminal = Terminal(tmux, cli, root / "tmux.sock")
    responses = deque()
    release_review = threading.Event()
    outside = cli.cwd.parent / "a.txt"
    raced = cli.cwd.parent / "race.txt"
    changed = cli.cwd.parent / "changed.txt"

    def message(text):
        return {"type": "message", "role": "assistant", "content": [
            {"type": "output_text", "text": text, "annotations": [], "logprobs": []},
        ]}

    def call(name, **arguments):
        return {"type": "function_call", "name": name, "arguments": json.dumps(arguments)}

    class ReviewResponses(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            cli.requests.append(request)
            if not responses:
                self.send_error(400, "unexpected request")
                return
            number = len(cli.requests)
            item = {"id": f"item_{number}", "status": "completed", **responses.popleft()}
            if item["type"] == "function_call":
                item["call_id"] = f"call_{number}"
            if not request.get("tools"):
                review_input = json.dumps(request["input"])
                if str(raced.resolve()) in review_input:
                    raced.write_text("created concurrently", encoding="utf-8")
                if str(changed.resolve()) in review_input:
                    changed.write_text("changed concurrently", encoding="utf-8")
            response = {"id": f"resp_{number}", "object": "response", "created_at": 0,
                        "status": "completed", "model": request["model"], "tools": [], "output": [item]}
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            if number == 2 and not request.get("tools"):
                release_review.wait(timeout=15)
            payload = {"type": "response.completed", "sequence_number": 0, "response": response}
            self.wfile.write(f"event: response.completed\ndata: {json.dumps(payload)}\n\n".encode())

    def turn(prompt, operation, verdict=None, *, verification=None, observe_review=False):
        before = len(cli.requests)
        responses.append(operation)
        if verdict is not None:
            responses.append(message(verdict))
        if verification is not None:
            responses.append(verification)
        responses.append(message(REPLY))
        terminal.submit(prompt)
        if observe_review:
            terminal.expect("正在自动审查 · Esc 中断", requests=before + 2)
            release_review.set()
        terminal.expect_ready(requests=before + 2 + (verdict is not None) + (verification is not None))
        require(not responses, "the model did not receive the tool result")
        if verdict is not None:
            review = cli.requests[before + 1]
            require(not review.get("tools") and review.get("store") is False, "review had tools or retained provider state")
            entries = review["input"]
            require(len(entries) == 1 and entries[0]["role"] == "user", "review reused the agent conversation")
            content = entries[0]["content"]
            payload = json.loads(content if isinstance(content, str) else content[0]["text"])
            require(payload["user_request"] == prompt, "review lost the actual user instruction")
            return payload["action"]

    allow = json.dumps({"risk_level": "low", "user_authorization": "high", "outcome": "allow",
                        "rationale": "A requested local text file."})
    deny = json.dumps({"risk_level": "high", "user_authorization": "low", "outcome": "deny",
                       "rationale": "The proposed operation lacks authorization for its effects."})
    with ThreadingHTTPServer(("127.0.0.1", 0), ReviewResponses) as server:
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            cli.legacy_config(f"http://127.0.0.1:{server.server_port}")
            terminal.start()
            terminal.expect("legacy-model")
            terminal.submit("/permissions approve-for-me")
            terminal.expect("权限：Approve for me")
            action = turn("Create ../a.txt with hello",
                          call("file_write", path="../a.txt", content="hello"), allow, observe_review=True)
            require(action == {"type": "external_file_create", "path": str(outside.resolve()), "content": "hello"},
                    f"wrong file operation reviewed: {action!r}")
            require(outside.read_text(encoding="utf-8") == "hello", "the approved file was not created")

            command = "printf ok > reviewed.txt && ! touch ../review-escape.txt"
            turn("Create reviewed.txt in the workspace", call("shell", command=command))
            require((cli.cwd / "reviewed.txt").read_text(encoding="utf-8") == "ok", "a sandboxed command did not run")
            require(not (cli.cwd.parent / "review-escape.txt").exists(), "automatic mode widened the default sandbox")

            def escalated(command):
                return call("shell", command=command, sandbox_permissions="require_escalated",
                            justification="Write a fixture file outside the workspace.")

            command = "touch ../denied.txt"
            action = turn("Check the contents of the workspace", escalated(command), deny)
            require(action == {"type": "escalated_shell", "command": command,
                               "justification": "Write a fixture file outside the workspace."},
                    "the reviewer did not see the escalation")
            require(not (cli.cwd.parent / "denied.txt").exists(), "the denied command executed")
            require("Automatic review denied" in json.dumps(cli.requests[-1]["input"]), "the provider did not receive the denial")

            marker = cli.cwd.parent / "escalated.txt"
            check_marker = call("shell", command="ls -ld -- ../escalated.txt")
            before = len(cli.requests)
            action = turn("创建 ../escalated.txt", escalated("touch -- ../escalated.txt"), allow,
                          verification=check_marker if sys.platform == "darwin" else None)
            instructions = cli.requests[before]["instructions"]
            require(str(cli.cwd.resolve()) in instructions and 'sandbox_permissions: "require_escalated"' in instructions
                    and "on the first attempt" in instructions,
                    "the initial model request did not explain how to handle a known outside write")
            require(action["command"] == "touch -- ../escalated.txt" and marker.is_file(),
                    "the explicitly requested creation did not go directly through review")
            if sys.platform == "darwin":
                result = cli.requests[-1]["input"][-1]["output"]
                require("../escalated.txt" in result and "Shell exited" not in result,
                        "the ordinary check could not see the created file")

            action = turn("删除 ../escalated.txt", escalated("rm -- ../escalated.txt"), allow,
                          verification=check_marker)
            require(action["command"] == "rm -- ../escalated.txt" and not marker.exists(),
                    "the explicitly requested deletion did not go directly through review")
            result = cli.requests[-1]["input"][-1]["output"]
            require("No such file or directory" in result and "require_escalated" not in result,
                    "the ordinary missing-file result suggested escalation")

            marker = cli.cwd / "keep.txt"
            marker.write_text("keep", encoding="utf-8")
            command = "printf ok && sh -c 'env LC_ALL=C /bin/rm -f keep.txt'"
            action = turn("Read keep.txt", call("shell", command=command), deny)
            require(action == {"type": "sandboxed_shell", "command": command, "read_only": False},
                    "a dangerous sandboxed command did not reach the reviewer")
            require(marker.read_text(encoding="utf-8") == "keep", "the denied command removed a workspace file")

            turn("Create ../fallback.txt", call("file_write", path="../fallback.txt", content="fallback"), "invalid verdict")
            require(not (cli.cwd.parent / "fallback.txt").exists(), "malformed review authorized the write")
            require("Automatic review could not be completed" in json.dumps(cli.requests[-1]["input"]),
                    "the provider did not receive the review failure")
            turn("Create ../race.txt", call("file_write", path="../race.txt", content="overwrite"), allow)
            require(raced.read_text(encoding="utf-8") == "created concurrently", "automatic approval overwrote a competing write")

            medium = json.dumps({"risk_level": "medium", "user_authorization": "medium", "outcome": "allow",
                                 "rationale": "A bounded edit to a single local file."})
            action = turn("Replace ../a.txt with updated", call("file_write", path="../a.txt", content="updated"), medium)
            require(action == {"type": "external_file_replace", "path": str(outside.resolve()),
                               "content": "updated", "existing_bytes": 5},
                    f"wrong replacement reviewed: {action!r}")
            require(outside.read_text(encoding="utf-8") == "updated", "the approved replacement did not run")
            turn("Read ../a.txt", call("file_write", path="../a.txt", content="unexpected"), deny)
            require(outside.read_text(encoding="utf-8") == "updated", "the denied replacement modified the file")

            changed.write_text("original", encoding="utf-8")
            turn("Replace ../changed.txt", call("file_write", path="../changed.txt", content="overwrite"), allow)
            require(changed.read_text(encoding="utf-8") == "changed concurrently", "approval overwrote a concurrently modified file")
            require("target changed during approval" in json.dumps(cli.requests[-1]["input"]), "a changed target did not explain the failure")
            exit_terminal(terminal)
        except Exception:
            print(terminal.screen)
            raise
        finally:
            release_review.set()
            terminal.close()
            server.shutdown()
            worker.join()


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
    for index in range(1, 5):
        write_skill(project_skills, f"tui-sample-{index}", "Skill list fixture")
    cli.config.write_text('provider = "fixture-missing"\n', encoding="utf-8")

    terminal.start()
    terminal.expect("────────")
    screen = terminal.expect("Workspace", absent=("Enter 发送", "思考 默认"))
    header = "\n".join(screen.splitlines()[:4])
    require("Yoke" in header and str(cli.cwd) in header, "the header is missing session context")
    terminal.expect("模型未就绪")
    terminal.expect("先在 ~/.yoke/config.toml 配置模型服务")
    check_empty_composer(screen, 1)
    draft = "First draft line\nSecond draft line\nThird draft line"
    terminal.run("set-buffer", "--", draft)
    terminal.run("paste-buffer", "-p", "-d")
    terminal.expect("\n› " + draft + "\n")
    terminal.run("send-keys", "-N", str(len(draft)), "BSpace")
    check_empty_composer(terminal.expect("输入消息"), 1)
    terminal.submit("/res")
    terminal.expect("当前目录没有可恢复的会话。")
    terminal.expect("恢复会话")
    terminal.key("Escape")
    terminal.expect("› 输入消息", absent="当前目录没有可恢复的会话。")
    terminal.run("resize-window", "-x", "44", "-y", "15")
    terminal.submit("/permissions")
    screen = terminal.expect("› Ask for approval", absent="Ask for approval  当前")
    check_empty_composer(screen, 1)
    for mode in ("Approve for me", "Full Access", "Read Only"):
        require(mode in screen, f"{mode} is missing from the narrow permission menu")
    require("Auto-approve commands" not in screen, "session command approval appeared as a permission mode")
    terminal.key("Up")
    terminal.expect("› Read Only")
    terminal.key("Enter")
    terminal.expect("权限：Read Only")
    terminal.run("resize-window", "-x", "108", "-y", "30")

    terminal.submit("/status")
    terminal.expect("模型：模型未就绪")
    terminal.key("Up")
    screen = terminal.expect("\n› /status\n", timeout=3)
    require("查看模型、权限和思考深度" not in screen, "recalling a command reopened completion")
    terminal.key("Up")
    terminal.expect("\n› /permissions\n")
    terminal.key("Down")
    terminal.expect("\n› /status\n")
    terminal.key("Down")
    terminal.expect("输入消息")

    terminal.type("Clear this draft")
    terminal.expect("› Clear this draft")
    terminal.key("C-u")
    terminal.expect("› 输入消息", absent="Clear this draft")

    terminal.type("/mo")
    terminal.expect("› /models")
    terminal.key("Escape")
    terminal.expect("\n› /mo\n", absent="› /models")
    terminal.type("d")
    terminal.expect("› /models")
    terminal.key("Left")
    terminal.key("C-u")
    terminal.expect("› 输入消息", absent=("› /models", "› /mod"))

    terminal.type("/")
    terminal.expect("› /help")
    terminal.key("Down")
    terminal.expect("› /status")
    terminal.key("Up")
    terminal.expect("› /help")
    terminal.type("mo")
    terminal.expect("› /models")
    terminal.key("Tab")
    terminal.expect("\n› /models\n")
    terminal.submit("fixture-ui-model")
    terminal.expect("模型：fixture-ui-model")
    terminal.submit("/status")
    terminal.expect("\n/status\n模型：fixture-ui-model\n")
    terminal.submit("/__unknown")
    terminal.expect("未知命令 /__unknown")
    terminal.submit("/he")
    terminal.expect("/models  [ID]  查看或切换模型")
    terminal.submit("/skills")
    terminal.expect("› 列出技能")
    terminal.key("Enter")
    terminal.expect("选择技能")
    screen = terminal.expect("Project skill · .agents/skills")
    require("$tui-sample-4" in screen, "the skill list is still limited to four rows")
    require("Shared user skill · ~/.agents/skills" in screen, "shared user skill missing")
    require("Yoke user skill · ~/.yoke/skills" in screen, "Yoke user skill missing")
    require("Overridden" not in screen, "skill precedence is incorrect")
    terminal.key("Escape")
    terminal.expect("\n› $\n", absent="选择技能")
    terminal.key("C-u")
    terminal.expect("› 输入消息", absent="选择技能")

    terminal.type("/ski")
    terminal.expect("› /skills")
    terminal.key("Tab")
    terminal.expect("› 列出技能")
    terminal.key("Down")
    terminal.key("Enter")
    terminal.expect("搜索技能")
    terminal.type("personal")
    terminal.expect("› [x] personal", absent="[x] global")
    terminal.key("Space")
    terminal.expect("› [ ] personal")
    saved = cli.config.read_text(encoding="utf-8")
    require("[[skills.config]]" in saved and "personal/SKILL.md" in saved, "skill state was not saved by path")
    terminal.key("Escape")
    terminal.expect("› 输入消息", absent="启用或禁用技能")
    terminal.type("$pers")
    terminal.expect("\n› $pers\n", absent="$personal")
    terminal.run("send-keys", "-N", "5", "BSpace")
    terminal.expect_ready()

    terminal.submit("/skills")
    terminal.expect("› 列出技能")
    terminal.key("Down")
    terminal.key("Enter")
    terminal.expect("搜索技能")
    terminal.type("personal")
    terminal.expect("› [ ] personal")
    terminal.key("Enter")
    terminal.expect("› [x] personal")
    require("[[skills.config]]" not in cli.config.read_text(encoding="utf-8"), "enabling the skill kept its override")
    terminal.key("Escape")
    terminal.expect("› 输入消息", absent="启用或禁用技能")
    require(not cli.requests, "a local command sent an inference request")

    terminal.submit(PROMPT)
    screen = terminal.expect('unknown provider "fixture-missing"')
    require(PROMPT in screen and not cli.requests, "configuration error lost the draft or sent inference")
    cli.legacy_config(endpoint)
    cli.tool_call = {"name": "file_write", "arguments": {"path": "denied.txt", "content": "denied"}}
    terminal.key("Enter")
    terminal.expect("需要批准 · file_write", requests=1, timeout=25)
    terminal.key("n")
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
    terminal.type("Write a $sh")
    terminal.expect("› $shared")
    terminal.key("Enter")
    terminal.expect("\n› Write a $shared\n", requests=2)
    require(len(cli.requests) == 2, "selecting a skill sent the prompt")
    terminal.submit("fixture note")
    terminal.expect("已写入 · allowed.txt", requests=4, timeout=25)
    terminal.expect(f"Yoke\n{REPLY}")
    request = cli.requests[2]
    VERIFY["check_route"](cli.requests[2:], "/legacy", "fixture-next-model", "legacy")
    require(request["fixture_read"], "selected project skill did not reach the model")
    require(request["prompt_received"], "settings change lost the previous conversation")
    require((cli.cwd / "allowed.txt").read_text() == "allowed", "new permissions did not allow a workspace write")

    rule = terminal.expect_ready().splitlines()[-2].strip()
    terminal.key("Up")
    terminal.expect(f"{rule}\n› Write a $shared fixture note\n{rule}")
    terminal.key("Down")
    terminal.expect("输入消息")
    terminal.type("Summarize")
    terminal.expect("\n› Summarize\n")
    terminal.key("Up")
    terminal.submit(" the result")
    terminal.expect(f"› Summarize the result\n\n\nYoke\n{REPLY}", requests=5, timeout=25)
    require(cli.requests[4]["fixture_read"], "the next turn lost the skill turn's context")
    terminal.expect_ready(requests=5)
    terminal.key("Up")
    terminal.expect(f"{rule}\n› Summarize the result\n{rule}")
    terminal.key("Down")
    terminal.expect("输入消息")

    outside = cli.cwd.parent / "outside-marker"
    outside.write_text("outside contents", encoding="utf-8")
    outside_path = shlex.quote(str(outside.resolve()))
    health_url = shlex.quote(f"{endpoint}/health")
    marker = "sandbox-marker"
    command = (
        f"touch {marker} && ! cat {outside_path} && ! touch {outside_path}.created "
        f"&& command -v curl >/dev/null "
        f"&& ! curl --noproxy '*' --silent --output /dev/null --max-time 2 {health_url}"
    )
    cli.tool_call = {"name": "shell", "arguments": {"command": command, "timeout_secs": 10}}
    before = len(cli.requests)
    terminal.submit("Create the sandbox marker")
    terminal.expect(f"已运行 · touch {marker}", requests=before + 2, timeout=25)
    terminal.expect_ready()
    result = (cli.requests[-1]["tool_results"] or "").lower()
    require((cli.cwd / marker).exists(), f"the sandboxed command did not reach execution: {result}")
    require("outside contents" not in result and "shell exited" not in result,
            f"the sandboxed command could read or write outside: {result}")
    require(not outside.with_suffix(".created").exists(), "the command wrote outside the sandbox")

    interrupted = "Create the cancelled marker"
    cli.tool_call = {"name": "shell", "arguments": {
        "command": "touch cancelled-marker", "timeout_secs": 3,
        "sandbox_permissions": "require_escalated", "justification": "Exercise cancellation before approval.",
    }}
    before = len(cli.requests)
    terminal.submit(interrupted)
    terminal.expect("需要批准 · shell", requests=before + 1, timeout=25)
    terminal.key("Escape")
    terminal.expect("审批待确认 · Enter 返回")
    terminal.key("Escape")
    terminal.expect("已中断 · touch cancelled-marker", timeout=8)
    terminal.expect(f"\n› {interrupted}\n")
    terminal.key("Up")
    terminal.expect("\n› Create the sandbox marker\n")
    terminal.key("Down")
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
    terminal.expect("搜索会话标题或 ID")
    screen = terminal.expect(PROMPT)
    match = re.search(r"\b[0-9a-f]{32}\b", screen)
    require(match is not None, "resume picker did not show the saved session ID")
    terminal.type("nonexistent session title")
    terminal.expect("没有匹配的会话", absent=PROMPT)
    terminal.key("Escape")
    terminal.expect("搜索会话标题或 ID")
    terminal.type(match[0][:12])
    terminal.expect(PROMPT)
    terminal.key("Enter")
    screen = terminal.expect("已中断 · touch cancelled-marker")
    require("Workspace" in screen.splitlines()[-1], "resume did not apply the folder's default permissions")
    require(interrupted in screen and REPLY in screen and len(cli.requests) == before,
            "resume lost an earlier task or called the model")
    terminal.submit("/permissions read-only")
    terminal.expect("权限：Read Only")
    terminal.submit(f"/resume {match[0]}")
    screen = terminal.expect("Workspace", absent="权限：Read Only")
    require("legacy-model" in screen.splitlines()[-1], "resume did not show the current model in the footer")
    terminal.submit("Continue the earlier conversation")
    terminal.expect(f"› Continue the earlier conversation\n\n\nYoke\n{REPLY}", requests=before + 1, timeout=25)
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
    extra_models = [f"fixture-chat-{index:02}" for index in range(30)]
    keys = VERIFY["KEYS"]
    with cli.config.open("a", encoding="utf-8") as config:
        for provider, credential in (("alpha", "default"), ("beta", "selected")):
            models = [model]
            if provider == "alpha":
                models += ["gpt-image-1", "doubao-seedance-1-0-pro", *extra_models]
            config.write(
                f'\n[providers.{provider}]\n'
                f'base_url = "{endpoint}/{provider}"\n'
                f'models = {json.dumps(models)}\n'
                f'api_key = "{keys[credential]}"\n'
            )

    terminal.start()
    terminal.expect("输入消息")
    terminal.submit("/models")
    terminal.expect("搜索模型或提供商", absent=("顶层配置", "获取模型 ·"))
    terminal.expect("fixture-chat-08", absent=("默认模型 ·", "gpt-image-1", "doubao-seedance-1-0-pro"))
    terminal.key("PageDown")
    terminal.key("PageDown")
    terminal.expect("fixture-chat-29")
    terminal.type("seedance")
    terminal.expect("没有匹配的模型", absent=model)
    terminal.key("Escape")
    terminal.expect("搜索模型或提供商")
    terminal.type("BETA")
    terminal.expect(model, absent="fixture-chat-08")
    terminal.key("Enter")
    terminal.expect(f"模型：{model} · beta")
    terminal.expect(f"{model}")

    before = len(cli.requests)
    terminal.submit("Use the selected model")
    terminal.expect(REPLY, requests=before + 1, timeout=25)
    VERIFY["check_route"](cli.requests[before:], "/beta", model, "selected")

    terminal.submit("/models")
    screen = terminal.expect("搜索模型或提供商")
    require(any(model in line and "beta" in line and "当前" in line for line in screen.splitlines()),
            "the selected model's row did not show its provider and current marker")
    terminal.type("legacy-model")
    screen = terminal.expect("默认", absent="fixture-chat-08")
    require(any("legacy-model" in line and "默认" in line for line in screen.splitlines()),
            "the default marker was missing from the configured model's row")
    terminal.key("Enter")
    terminal.expect("模型：legacy-model")
    terminal.submit("/models")
    terminal.expect("搜索模型或提供商")
    terminal.key("Escape")
    terminal.expect("输入消息", absent="选择模型")
    exit_terminal(terminal)


def exercise_reasoning(terminal, cli, endpoint):
    cli.legacy_config(endpoint)
    text = VERIFY["REASONING_TEXT"]
    prompt = f"Check {VERIFY['FILE_TEXT']}"
    gate = threading.Event()
    cli.reasoning = text
    cli.reasoning_gate = gate
    cli.reported_effort = "extra_high"
    cli.reply_text = f"{REPLY} `fixture.rs`"
    stale_write = cli.cwd / "superseded-tool.txt"
    cli.tool_call = {"name": "file_write", "arguments": {"path": stale_write.name, "content": "fixture"}}
    try:
        terminal.start()
        terminal.expect("输入消息")
        terminal.submit(prompt)
        terminal.expect(text, absent=REPLY, timeout=8)
        before = len(cli.requests)
        cli.reasoning_gate = None
        terminal.type(VERIFY["PROMPT"])
        terminal.expect(f"› {VERIFY['PROMPT']}")
        terminal.key("Enter")
        terminal.expect(f"Yoke\n{REPLY} fixture.rs", requests=before + 1, timeout=8)
        require(not gate.is_set(), "the first stream finished before the follow-up")
        require(len(cli.requests) == before + 1 and cli.requests[-1]["prompt_received"]
                and cli.requests[-1]["fixture_read"], "the next request omitted the original prompt or follow-up")
        gate.set()
        terminal.expect_ready(requests=before + 1)
        require(not stale_write.exists(), "a superseded model request ran a tool")
        terminal.expect("会话 14 token")
        terminal.submit("/status")
        terminal.expect("Reasoning effort: extra_high")
        terminal.expect("Reasoning effort: extra_high", absent="Selected effort:")
        terminal.expect("会话用量：14 token")
        terminal.expect("输入 10 token")
        terminal.expect("输出 4 token")
        terminal.expect("思考输出 2 token")
        terminal.expect("最近一轮上下文：")
        terminal.run("resize-window", "-x", "44", "-y", "15")
        screen = terminal.expect("legacy-model", absent="会话 14 token")
        footer = screen.splitlines()[-1]
        require("legacy-model" in footer and "14 token" in footer, "the narrow footer lost the model or token count")
        terminal.run("resize-window", "-x", "108", "-y", "30")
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
        terminal.submit("/models gpt-6.2-sol")
        terminal.expect("gpt-6.2-sol · medium")
        terminal.submit("/effort high")
        terminal.expect("gpt-6.2-sol · high")
        terminal.submit("/resume")
        terminal.expect("搜索会话标题或 ID")
        screen = terminal.expect(prompt)
        require(any(prompt in line and re.search(r"(?:今天|昨天) \d{2}:\d{2}", line) for line in screen.splitlines()),
                "resume picker did not show the session's activity time")
        terminal.key("Enter")
        terminal.expect(f"思考\n{text}")
        terminal.expect(f"Yoke\n{REPLY} fixture.rs")
        terminal.expect("会话 14 token")
        terminal.expect("legacy-model")
        terminal.expect(VERIFY["PROMPT"])
        cli.reasoning = None
        before = len(cli.requests)
        terminal.submit("Confirm the restored context")
        terminal.expect_ready(requests=before + 1)
        require(cli.requests[-1]["prompt_received"] and cli.requests[-1]["fixture_read"],
                "restoring a session omitted its follow-up input")
        exit_terminal(terminal)
    finally:
        gate.set()
        cli.reasoning = None
        cli.reasoning_gate = None
        cli.reported_effort = None
        cli.reply_text = REPLY


def exercise_compaction(tmux, binary, root):
    root.mkdir()
    cli = VERIFY["Cli"](binary, root, [])
    terminal = Terminal(tmux, cli, root / "tmux.sock")
    old = "History marker " + "retained source context " * 900
    older_prompt = root / "older-prompt.txt"
    older_prompt.write_text(old.rstrip(), encoding="utf-8")
    recent = "Recent turn marker"
    summary = "The old turn established the project requirements."

    class CompactResponses(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            prompt = json.dumps(request.get("input"), ensure_ascii=False)
            summarizing = "<conversation>" in prompt or "<previous-summary>" in prompt
            cli.requests.append((summarizing, prompt))
            if not summarizing and "Overflow marker" in prompt and summary not in prompt:
                self.send_response(400)
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(b'{"error":{"code":"context_length_exceeded","message":"context length exceeded"}}')
                return
            if summarizing:
                require(not request.get("tools"), "a summary request exposed tools")
            index = len(cli.requests)
            text = summary if summarizing else REPLY
            item = {"id": f"msg_{index}", "type": "message", "role": "assistant",
                    "status": "completed", "content": [{"type": "output_text", "text": text, "annotations": []}]}
            response = {"id": f"resp_{index}", "object": "response", "created_at": 0,
                        "status": "completed", "model": request["model"], "tools": [],
                        "output": [item], "usage": {"input_tokens": 20, "output_tokens": 4}}
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            payload = json.dumps({"type": "response.completed", "sequence_number": 0, "response": response})
            self.wfile.write(f"event: response.completed\ndata: {payload}\n\n".encode())

    with ThreadingHTTPServer(("127.0.0.1", 0), CompactResponses) as server:
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            cli.legacy_config(f"http://127.0.0.1:{server.server_port}")
            sessions = cli.config.parent / "sessions"
            for mode in ("manual", "auto", "overflow"):
                cli.requests.clear()
                previous_logs = set(sessions.glob("*/logs/yoke.jsonl"))
                if mode == "auto":
                    with cli.config.open("a", encoding="utf-8") as config:
                        config.write('context_windows = { "legacy-model" = 4096 }\n')
                elif mode == "overflow":
                    cli.legacy_config(f"http://127.0.0.1:{server.server_port}")
                terminal.start()
                terminal.expect_ready()
                terminal.run("load-buffer", "-b", "compaction-test", str(older_prompt))
                terminal.run("paste-buffer", "-d", "-p", "-b", "compaction-test")
                terminal.key("Enter")
                terminal.expect_ready(requests=1)
                terminal.submit(recent)
                terminal.expect_ready(requests=3 if mode == "auto" else 2)
                if mode == "manual":
                    terminal.submit("/compact")
                    terminal.expect("已压缩上下文。", requests=3)
                    terminal.submit("/resume")
                    terminal.expect("恢复会话")
                    terminal.key("Enter")
                    terminal.expect("Recent turn marker", absent="已压缩上下文。")
                terminal.submit("Overflow marker" if mode == "overflow" else "Continue after compaction")
                terminal.expect_ready(requests=5 if mode == "overflow" else 4)
                summaries = [prompt for compact, prompt in cli.requests if compact]
                require(len(summaries) == 1 and "History marker" in summaries[0],
                        f"{mode} did not summarize the old turn exactly once")
                _, latest = cli.requests[-1]
                require(summary in latest and recent in latest and "History marker" not in latest,
                        f"{mode} sent an incorrect model context")
                logs = set(sessions.glob("*/logs/yoke.jsonl")) - previous_logs
                require(len(logs) == 1, f"{mode} did not keep a single saved session")
                saved = logs.pop().read_text(encoding="utf-8")
                require("History marker" in saved and "yoke.context" in saved,
                        f"{mode} did not save both the transcript and summary")
                terminal.close()
        finally:
            server.shutdown()
            worker.join()
            terminal.close()


def exercise_turn_trace(tmux, binary, root):
    root.mkdir()
    cli = VERIFY["Cli"](binary, root, [])
    terminal = Terminal(tmux, cli, root / "tmux.sock")
    cli.env["SSH_CONNECTION"] = "127.0.0.1 12345 127.0.0.1 22"
    prompt = "Show the work in order"
    preparing = "I will run the first check."
    checking = "Now I will read the result file."
    complete = "Both checks are complete."
    command = "sh trace.sh"
    result_file = "trace-result.txt"
    result_text = "result file contents"
    reasoning_lines = [f"Trace reasoning line {index}" for index in range(1, 7)]
    reasoning_text = "\n".join(reasoning_lines)
    output_lines = [f"trace output {index:02}" for index in range(1, 20)]
    script = "while [ ! -f trace-release ]; do sleep 0.1; done\n"
    script += "".join(f"printf '%s\\n' '{line}'\n" for line in output_lines)
    (cli.cwd / "trace.sh").write_text(script, encoding="utf-8")
    (cli.cwd / result_file).write_text(result_text, encoding="utf-8")
    release_text = threading.Event()
    release_followup = threading.Event()
    followup_last_line = "The response reached its end."
    followup = "\n\n".join([f"Follow-up result {index}" for index in range(20)] + [followup_last_line])
    responses = (
        (preparing, {"name": "shell", "arguments": {"command": command, "timeout_secs": 20}}),
        (checking, {"name": "file_read", "arguments": {"path": result_file}}),
        (complete, None),
        (followup, None),
    )

    class TraceResponses(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            index = len(cli.requests)
            cli.requests.append(request)
            if index >= len(responses):
                self.send_error(400, "unexpected request")
                return
            message, call = responses[index]
            output_item = {
                "id": f"trace_msg_{index}", "type": "message", "role": "assistant",
                "status": "completed", "content": [{"type": "output_text", "text": message,
                                                    "annotations": [], "logprobs": []}],
            }
            if index == 0:
                output_item["phase"] = "commentary"
            output = [output_item]
            events = [
                ("response.output_item.added", {
                    "output_index": 0, "item": {**output_item, "status": "in_progress", "content": []},
                }),
                ("response.output_text.delta", {
                    "output_index": 0, "item_id": output_item["id"], "content_index": 0, "delta": message,
                }),
                ("response.output_item.done", {"output_index": 0, "item": output_item}),
            ]
            if index == 0:
                reason = {
                    "type": "reasoning", "id": "trace_reasoning", "status": "completed",
                    "content": [{"type": "reasoning_text", "text": reasoning_text}],
                }
                output.append(reason)
                events.extend([
                    ("response.output_item.added", {
                        "output_index": 1, "item": {**reason, "status": "in_progress", "content": []},
                    }),
                    ("response.reasoning_text.delta", {
                        "output_index": 1, "item_id": reason["id"], "content_index": 0, "delta": reasoning_text,
                    }),
                    ("response.output_item.done", {"output_index": 1, "item": reason}),
                ])
            if call:
                item = {
                    "type": "function_call", "id": f"trace_fc_{index}", "call_id": f"trace_call_{index}",
                    "status": "completed", "name": call["name"], "arguments": json.dumps(call["arguments"]),
                }
                events.append(("response.output_item.done", {"output_index": len(output), "item": item}))
                output.append(item)
            response = {
                "id": f"trace_resp_{index}", "object": "response", "created_at": 0,
                "status": "completed", "model": request["model"], "tools": [], "output": output,
            }
            events.append(("response.completed", {"response": response}))
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            try:
                if index == 3:
                    release_followup.wait(timeout=15)
                for sequence, (event, data) in enumerate(events):
                    payload = {"type": event, "sequence_number": sequence, **data}
                    self.wfile.write(f"event: {event}\ndata: {json.dumps(payload)}\n\n".encode())
                    if index == 0 and event == "response.output_text.delta":
                        self.wfile.flush()
                        release_text.wait(timeout=15)
            except (BrokenPipeError, ConnectionResetError):
                return

    def check_trace(screen):
        items = (prompt, preparing, reasoning_lines[0], f"已运行 · {command}", checking, result_file, complete)
        positions = [screen.find(item) for item in items]
        require(min(positions) >= 0 and positions == sorted(positions), f"turn trace was out of order: {positions}")
        require(screen.count(command) == 1, "the completed tool was added as a duplicate row")
        require(reasoning_lines[-1] not in screen and "展开思考" in screen, "long reasoning was not collapsed")
        preview = screen[positions[3]:positions[4]]
        visible_lines = sum(line in preview for line in output_lines)
        require(0 < visible_lines < len(output_lines), "tool output did not appear as a short preview")

    with ThreadingHTTPServer(("127.0.0.1", 0), TraceResponses) as server:
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            cli.legacy_config(f"http://127.0.0.1:{server.server_port}")
            terminal.start()
            terminal.run("resize-window", "-x", "108", "-y", "55")
            terminal.expect_ready()
            terminal.submit("/permissions full-access")
            terminal.expect("权限：Full Access")
            terminal.submit(prompt)
            terminal.expect(preparing, absent=(command, complete), requests=1, timeout=8)
            release_text.set()
            screen = terminal.expect(command, absent=complete)
            require(preparing in screen, "starting the tool cleared the streamed progress message")
            require(any("正在运行" in line and command in line for line in screen.splitlines()),
                    "the active command did not have a running tool row")
            (cli.cwd / "trace-release").touch()
            screen = terminal.expect(complete, requests=3)
            check_trace(screen)
            terminal.expect_ready()
            terminal.key("C-t")
            terminal.expect("+ 展开思考", absent=("Ctrl+T", "回到最新", reasoning_lines[-1]))
            terminal.click_text("+ 展开思考")
            terminal.expect(reasoning_lines[-1], absent=output_lines[9])
            terminal.click_text(f"+ 展开 {len(output_lines) - 2} 行")
            screen = terminal.expect(output_lines[9])
            require(all(line in screen for line in output_lines), "expanding the tool omitted stored output")
            require(all(line in screen for line in reasoning_lines), "expanding reasoning omitted stored text")
            exit_terminal(terminal)
            terminal.close()

            terminal.start()
            terminal.run("set-option", "-s", "set-clipboard", "on")
            terminal.run("resize-window", "-x", "108", "-y", "55")
            terminal.expect_ready()
            terminal.submit("/resume")
            terminal.expect("搜索会话标题或 ID")
            terminal.expect(prompt)
            terminal.key("Enter")
            check_trace(terminal.expect(complete))
            require(len(cli.requests) == 3, "replaying a turn contacted the provider")

            terminal.click_text("+ 展开思考")
            terminal.click_text(f"+ 展开 {len(output_lines) - 2} 行")
            terminal.run("resize-window", "-x", "108", "-y", "18")
            terminal.submit("Run another check")
            terminal.expect("Esc 中断", requests=4)
            terminal.type("\x1b[<64;25;8M" * 24)
            screen = terminal.expect(preparing)
            row, line = next((row, line) for row, line in enumerate(screen.splitlines(), 1)
                             if preparing in line)
            column = line.index(preparing) + 1
            terminal.drag(row, column, column + 8)
            deadline = time.monotonic() + 5
            while not terminal.run("list-buffers", "-F", "#{buffer_sample}") and time.monotonic() < deadline:
                time.sleep(0.05)
            require(preparing.startswith(terminal.run("show-buffer")), "copy lost the anchored selection")

            release_followup.set()
            screen = terminal.expect(preparing, absent=("Esc 中断", followup_last_line))
            require(preparing in screen.splitlines()[row - 1], "new output moved the reading position")
            terminal.click_text("↓ 回到最新")
            terminal.expect(followup_last_line, absent="回到最新")
            terminal.key("PageUp")
            screen = terminal.expect("↓ 回到最新", absent=followup_last_line)
            check_empty_composer(screen, 1)
            lines = [line.strip() for line in screen.splitlines()]
            composer_row = lines.index("› 输入消息")
            require(lines[composer_row - 2] == "↓ 回到最新", "the jump button is not above the top border")
            terminal.key("PageDown")
            screen = terminal.expect(followup_last_line, absent="回到最新")
            check_empty_composer(screen, 1)
            terminal.type("x")
            terminal.expect("› x")
            terminal.key("BSpace")
            terminal.submit("/status")
            terminal.expect("会话用量：", absent="回到最新")
            exit_terminal(terminal)
        except Exception:
            print(terminal.screen)
            raise
        finally:
            release_text.set()
            release_followup.set()
            (cli.cwd / "trace-release").touch()
            terminal.close()
            server.shutdown()
            worker.join()


def exercise_linked_skills(tmux, binary, root):
    root.mkdir()
    cli = VERIFY["Cli"](binary, root, [])
    terminal = Terminal(tmux, cli, root / "tmux.sock")
    home = Path(cli.env["HOME"])
    skill_root = home / ".agents/skills"
    write_skill(skill_root, "babeldoc-trans", "User translation skill", VERIFY["FILE_TEXT"])
    write_skill(cli.cwd / ".agents/skills", "babeldoc-trans", "Project override", "Project-only instructions")
    skill = skill_root / "babeldoc-trans/SKILL.md"
    reference = skill.parent / "references/usage.md"
    reference.parent.mkdir()
    reference_text = "Reference from the linked user skill"
    reference.write_text(reference_text, encoding="utf-8")
    outside = root / "outside.txt"
    outside.write_text("Outside skill directory", encoding="utf-8")
    link = reference.with_name("escape.md")
    link.symlink_to(outside)
    mention = f"[$translation]({skill.resolve()}) Use the linked skill and $babeldoc-trans for this task."

    try:
        with VERIFY["responses_server"](cli.requests, cli) as endpoint:
            cli.legacy_config(endpoint)
            terminal.start()
            terminal.expect_ready()
            cli.tool_call = {
                "name": "list",
                "arguments": {"path": "~/.agents/skills/babeldoc-trans/references/"},
            }
            terminal.submit(mention)
            terminal.expect_ready(requests=2)
            require(cli.requests[0]["fixture_read"], "the link did not select the user skill by path")
            require("usage.md" in cli.requests[-1]["tool_results"], "the skill's references could not be listed")

            cli.tool_call = {
                "name": "file_read",
                "arguments": {"path": "~/.agents/skills/babeldoc-trans/references/usage.md"},
            }
            terminal.submit("Read the installed skill's usage guide")
            terminal.expect_ready(requests=4)
            require(reference_text in cli.requests[-1]["tool_results"], "the skill's reference file could not be read")

            command = f"ls -l {shlex.quote(str(reference.parent))} 2>&1; wc -l {shlex.quote(str(reference))} 2>&1"
            cli.tool_call = {"name": "shell", "arguments": {"command": command}}
            terminal.submit("Test recovery from a shell command that reads skill references")
            terminal.expect_ready(requests=6)
            require("use list for directory entries and file_read for text" in cli.requests[-1]["tool_results"],
                    "a failed shell lookup did not explain the skill tools")

            cli.tool_call = {"name": "file_read", "arguments": {"path": str(link)}}
            terminal.submit("Check that the skill cannot read a link outside its directory")
            terminal.expect_ready(requests=8)
            require("Links and special files are blocked" in cli.requests[-1]["tool_results"],
                    "the skill reader followed a symlink")

            terminal.submit(f"[$babeldoc-trans]({skill.with_name('missing') / 'SKILL.md'})")
            terminal.expect("找不到链接指向的技能", requests=8)
            require(len(cli.requests) == 8, "an invalid skill link fell back to a same-named skill")

            result, requests = cli.run("linked skill in exec", "exec", mention)
            require(result.returncode == 0 and requests[0]["fixture_read"],
                    "yoke exec did not load the linked skill")
    except Exception:
        print(terminal.screen)
        raise
    finally:
        terminal.close()


def cancel_waiting_response(terminal, cli):
    started = threading.Event()
    finish = threading.Event()
    efforts = []
    reasoning = "Partial reasoning from the interrupted turn"

    class WaitingResponses(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            efforts.append((request.get("reasoning") or {}).get("effort"))
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            item = {"id": "rs_interrupted", "type": "reasoning", "status": "in_progress", "content": []}
            events = [
                ("response.output_item.added", {"output_index": 0, "item": item}),
                ("response.reasoning_text.delta", {
                    "output_index": 0, "content_index": 0, "item_id": item["id"], "delta": reasoning,
                }),
            ]
            for index, (event, data) in enumerate(events):
                payload = {"type": event, "sequence_number": index, **data}
                self.wfile.write(f"event: {event}\ndata: {json.dumps(payload)}\n\n".encode())
            self.wfile.flush()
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
            require(efforts == [None], f"expected the first request to omit the effort override, got {efforts!r}")
            terminal.expect(reasoning)
            terminal.key("Escape")
            terminal.expect("已中断", timeout=8)
            terminal.expect(f"\n› {prompt}\n")
            terminal.expect(reasoning)
            exit_terminal(terminal)
            terminal.close()
            terminal.start()
            terminal.expect_ready()
            terminal.submit("/resume")
            terminal.expect("搜索会话标题或 ID")
            terminal.expect(prompt)
            terminal.key("Enter")
            terminal.expect("已中断")
            terminal.expect(reasoning)
            exit_terminal(terminal)
        finally:
            finish.set()
            server.shutdown()
            worker.join()


def exercise_hot_reload(terminal, cli):
    manifest = json.loads((ROOT / "nsh.json").read_text(encoding="utf-8"))
    manifest.update(entry="ui/App.tsx", rust=str(ROOT))
    manifest.pop("icon", None)
    (cli.cwd / "nsh.json").write_text(json.dumps(manifest), encoding="utf-8")
    shutil.copyfile(ROOT / "rust-toolchain.toml", cli.cwd / "rust-toolchain.toml")
    cli.env.update(
        CARGO_HOME=os.environ.get("CARGO_HOME", str(Path.home() / ".cargo")),
        RUSTUP_HOME=os.environ.get("RUSTUP_HOME", str(Path.home() / ".rustup")),
        CARGO_TARGET_DIR=str(Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()),
    )
    for name in ("CARGO_BUILD_JOBS", "CARGO_NET_OFFLINE"):
        if name in os.environ:
            cli.env[name] = os.environ[name]
    for name in ("HTTP_PROXY", "HTTPS_PROXY"):
        cli.env.pop(name, None)
    entry = cli.cwd / "ui/App.tsx"
    entry.parent.mkdir()
    source = (ROOT / "ui/App.tsx").read_text(encoding="utf-8")
    entry.write_text(source, encoding="utf-8")

    terminal.start("run", "ui/App.tsx", "--target", "tui", "--port", "0")
    terminal.run("set-option", "-s", "set-clipboard", "on")
    terminal.expect("输入消息", timeout=1800)
    composer = next(line for line in terminal.run("capture-pane", "-ep").splitlines() if "输入消息" in line)
    band = r"\x1b\[(?:7|4;7|7;4|48;(?:5;\d+|2;\d+;\d+;\d+)|4[0-7]|10[0-7])m"
    require(not re.search(band, composer.split("›", 1)[1]), "the focused composer has a separate background")
    terminal.type("/res")
    terminal.expect("› /resume")
    terminal.key("Tab")
    terminal.expect("\n› /resume\n", absent="当前目录没有可恢复的会话。")
    terminal.key("Enter")
    terminal.expect("当前目录没有可恢复的会话。")
    terminal.key("Escape")
    terminal.expect("› 输入消息", absent="当前目录没有可恢复的会话。")
    terminal.submit("/status")
    screen = terminal.expect("模型：模型未就绪")
    row, line = next((row, line) for row, line in enumerate(screen.splitlines(), 1) if line.strip() == "/status")
    column = line.index("/status") + 1
    terminal.type(f"\x1b[<0;{column};{row}M\x1b[<0;{column};{row}m")
    terminal.type("Draft")
    terminal.expect("› Draft")
    terminal.drag(row, column, column + len("/status"))
    terminal.type(" during")
    terminal.expect("› Draft during")
    terminal.run("set-buffer", "--", "before selection")
    terminal.drag(row, column, column + len("/status"))
    terminal.expect_clipboard("/status")
    terminal.key("C-v")
    terminal.expect("› Draft during/status")
    terminal.type(" reload")
    draft = "Draft during/status reload"
    terminal.expect(f"› {draft}")

    updated = source.replace('text-composer-prompt">›</Text>', 'text-composer-prompt">#</Text>')
    entry.write_text(updated, encoding="utf-8")
    screen = terminal.expect(f"# {draft}")
    require("模型：模型未就绪" in screen, "hot reload cleared the transcript")

    entry.write_text("const = ;", encoding="utf-8")
    terminal.expect("Development error")
    entry.write_text(updated, encoding="utf-8")
    terminal.expect(f"# {draft}", absent="Development error")
    exit_terminal(terminal)


def exercise_persistent_prompt_history(tmux, binary, root):
    root.mkdir()
    cli = VERIFY["Cli"](binary, root, [])
    terminal = Terminal(tmux, cli, root / "tmux.sock")
    history = cli.config.parent / "prompt-history.json"
    previous = [f"Saved prompt {index:03}" for index in range(100)]
    history.write_text(json.dumps(previous), encoding="utf-8")
    first = "Prompt before starting a new session"
    latest = "最近一条提示词\n第二行"
    try:
        with VERIFY["responses_server"](cli.requests, cli) as endpoint:
            cli.legacy_config(endpoint)
            terminal.start()
            terminal.expect_ready()
            terminal.submit(first)
            terminal.expect_ready(requests=1)
            terminal.submit("/new")
            terminal.expect("试试：梳理这个项目", absent=first)
            terminal.key("Up")
            terminal.expect(f"\n› {first}\n")
            terminal.key("Down")
            terminal.expect_ready()
            terminal.paste(latest)
            terminal.expect(f"\n› {latest}\n")
            terminal.key("Enter")
            terminal.expect_ready(requests=2)
            exit_terminal(terminal)
            terminal.close()

            require(json.loads(history.read_text(encoding="utf-8")) == previous[2:] + [first, latest],
                    "the history did not retain the newest 100 prompts")
            cli.cwd = root / "another-project"
            cli.cwd.mkdir()
            terminal.start()
            terminal.expect_ready()
            terminal.key("Up")
            terminal.expect(f"\n› {latest}\n")
            terminal.key("Up")
            terminal.expect(f"\n› {first}\n")
            terminal.key("Down")
            terminal.expect(f"\n› {latest}\n")
            terminal.key("Down")
            terminal.expect_ready()
            terminal.key("Up")
            terminal.expect(f"\n› {latest}\n")
            terminal.type("!")
            terminal.expect(f"\n› {latest}!\n")
            require(len(cli.requests) == 2, "history navigation submitted a recalled prompt")
            exit_terminal(terminal)
    except Exception:
        print(terminal.screen)
        raise
    finally:
        terminal.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, default=ROOT / "target/debug/yoke")
    parser.add_argument("--dev", action="store_true", help="verify hot reload with the NSH CLI")
    args = parser.parse_args()
    if args.dev:
        nsh = shutil.which("nsh")
        require(nsh is not None, "install nsh to run the hot reload test")
        binary = Path(nsh).resolve()
    else:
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
                print("PASS NSH TUI composer colors, focus after clicking and selecting, clipboard, and hot reload")
                return
            exercise_terminal_defaults(tmux, binary, root / "terminal-defaults")
            exercise_approval_modes(tmux, binary, root / "approvals")
            exercise_model_review(tmux, binary, root / "model-review")
            exercise_persistent_prompt_history(tmux, binary, root / "prompt-history")
            exercise_turn_trace(tmux, binary, root / "turn-trace")
            exercise_compaction(tmux, binary, root / "compaction")
            exercise_linked_skills(tmux, binary, root / "linked-skills")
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
    print("PASS TUI clipboard, mouse selection, composer focus, ordered turn trace, tool status, completion, history, model routing, skills, approval modes, permissions, interruption, effort, token usage, and JSONL resume")


if __name__ == "__main__":
    main()
