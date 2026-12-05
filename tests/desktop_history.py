#!/usr/bin/env python3
"""Exercise the real NSH 0.8.0 GPUI composer against a local Responses fixture.

Run from the repository root: python3 tests/desktop_history.py
The first native build may take up to 1200 seconds. Each test body has a
30-second interaction budget. No generated application or component mocks are
used; NSH receives its normal test steps on stdin and opens the real App.tsx.
"""

import argparse
import inspect
import json
import os
from pathlib import Path
import re
import runpy
import shutil
import signal
import subprocess
import sys
import tempfile
import time


ROOT = Path(__file__).resolve().parents[1]
VERIFY = runpy.run_path(str(ROOT / ".agents/skills/verify/drive.py"))
SAVED = "saved multi\n第二行"
PREVIOUS = "previous prompt"
SUBMITTED = "Desktop saved prompt"
COMPOSER = "id:composer"


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def steps(reopen=False):
    setup = r'''
// Entry-mode nsh test already opens App.tsx and supplies app.
const equal = (actual, expected) => {
  if (actual !== expected) throw new Error(JSON.stringify({ actual, expected }));
};
const started = Date.now();
await app.waitFor("id:composer", { timeout: 10000 });
await app.waitUntil(() => app.enabled("id:composer"), { timeout: 10000 });
await app.type("id:composer", "");
const valueIs = async (value) => {
  await app.waitUntil(() => app.value("id:composer") === value, { timeout: 3000 });
  equal(app.value("id:composer"), value);
};
await valueIs("");
'''
    if reopen:
        body = r'''
await app.keyboard.press("up");
await valueIs(__SUBMITTED__);
await app.keyboard.press("down");
await valueIs("");
console.log("PASS desktop history survived a fresh GPUI process");
'''
    else:
        body = r'''
await app.keyboard.press("up");
await valueIs(__SAVED__);
await app.keyboard.press("up");
await valueIs(__PREVIOUS__);
await app.keyboard.press("down");
await valueIs(__SAVED__);
await app.keyboard.press("down");
await valueIs("");

// The oldest entry must not move its caret when Up cannot go any further.
for (let index = 0; index < 100; index++) await app.keyboard.press("up");
await valueIs("Saved desktop prompt 000");
await app.keyboard.press("home");
await app.keyboard.press("up");
await app.keyboard.press("backspace");
await valueIs("Saved desktop prompt 000");
await app.clear("id:composer");

// Recall puts the caret at the end. Native vertical movement preserves pixel
// position in a proportional font, not a fixed character column.
await app.keyboard.press("up");
await valueIs(__SAVED__);
await app.keyboard.press("left");
await app.keyboard.press("up");
await valueIs(__SAVED__);
await app.keyboard.press("backspace");
const edited = app.value("id:composer");
const originalLines = __SAVED__.split("\n");
const editedLines = edited.split("\n");
equal(editedLines.length, 2);
equal(editedLines[1], originalLines[1]);
equal(editedLines[0].length, originalLines[0].length - 1);
const removedOne = Array.from(
  { length: originalLines[0].length },
  (_, index) => originalLines[0].slice(0, index) + originalLines[0].slice(index + 1)
).includes(editedLines[0]);
equal(removedOne, true);
console.log("PASS native multiline caret moved and edited only the first line");
await app.keyboard.press("up");
await valueIs(edited);
await app.keyboard.press("down");
await valueIs(edited);

await app.clear("id:composer");
await app.type("id:composer", "Unsent desktop draft");
await valueIs("Unsent desktop draft");
await app.keyboard.press("up");
await valueIs("Unsent desktop draft");
await app.keyboard.press("down");
await valueIs("Unsent desktop draft");

await app.clear("id:composer");
await app.type("id:composer", __SUBMITTED__);
await app.submit("id:composer");
await app.waitFor(__REPLY__, { timeout: 10000 });
await app.waitUntil(() => app.enabled("id:composer"), { timeout: 5000 });
await valueIs("");
await app.keyboard.press("up");
await valueIs(__SUBMITTED__);
await app.keyboard.press("down");
await valueIs("");

await app.press("id:new-conversation");
await app.waitUntil(
  () => app.enabled("id:composer") && !app.shows(__REPLY__),
  { timeout: 5000 }
);
await app.type("id:composer", "");
await app.keyboard.press("up");
await valueIs(__SUBMITTED__);
console.log("PASS desktop history navigation, native caret, draft safety, send, and new chat");
'''
    script = setup + body + r'''
equal(Date.now() - started < 30000, true);
'''
    for token, value in {
        "__SAVED__": SAVED,
        "__PREVIOUS__": PREVIOUS,
        "__SUBMITTED__": SUBMITTED,
        "__REPLY__": VERIFY["REPLY"],
    }.items():
        script = script.replace(token, json.dumps(value, ensure_ascii=False))
    return script


def test_environment(cli):
    env = dict(os.environ)
    cleared = []
    for name in list(env):
        upper = name.upper()
        if upper.startswith(("OPENAI", "DEEPSEEK", "YOKE")):
            cleared.append(name)
            del env[name]
    real_home = Path.home()
    cargo_home = Path(os.environ.get("CARGO_HOME", real_home / ".cargo")).resolve()
    rustup_home = Path(os.environ.get("RUSTUP_HOME", real_home / ".rustup")).resolve()
    env.update(cli.env)
    env.update(
        CARGO_HOME=str(cargo_home),
        RUSTUP_HOME=str(rustup_home),
        CARGO_TARGET_DIR=str(ROOT / "target"),
        PYTHONIOENCODING="utf-8",
    )
    return env, {
        "cleared_credential_variables": sorted(cleared),
        "home": env["HOME"],
        "cargo_home": str(cargo_home),
        "rustup_home": str(rustup_home),
        "cargo_target_dir": env["CARGO_TARGET_DIR"],
    }


def kill_tree(process):
    if process.poll() is not None:
        return
    if os.name == "nt":
        taskkill = Path(os.environ.get("SystemRoot", r"C:\Windows")) / "System32/taskkill.exe"
        subprocess.run(
            [str(taskkill), "/PID", str(process.pid), "/T", "/F"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            creationflags=subprocess.CREATE_NO_WINDOW,
            timeout=15,
            check=False,
        )
    else:
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    if process.poll() is None:
        process.kill()


def run_gpui(nsh, env, script, name, evidence, timeout, test_timeout=None):
    generated_root = ROOT / ".nsh/test"
    generated_root.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="yoke-gpui-", dir=generated_root) as generated:
        command = [nsh, "test", "App.tsx", "--target", "gpui"]
        input_script = script
        step = {"name": name, "command": command, "cwd": str(ROOT), "stdin": script}
        if test_timeout is not None:
            # Entry steps otherwise have NSH's fixed 30-second test budget.
            # A regular test file permits a bounded budget for longer UI journeys.
            source = ('import { open, test } from "nsh/test";\n'
                      + 'test(' + json.dumps(name) + ', async () => {\n'
                      + 'const app = await open(' + json.dumps((ROOT / "App.tsx").as_posix())
                      + ', { network: "live" });\nawait app.wait(1200);\n'
                      + script + '\n}, ' + str(round(test_timeout * 1000)) + ');\n')
            test_file = Path(generated) / "steps.test.tsx"
            test_file.write_text(source, encoding="utf-8")
            command[2] = str(test_file)
            input_script = None
            step.update(test_source=source, test_timeout_seconds=test_timeout)
        evidence["steps"].append(step)
        started = time.monotonic()
        process = None
        timed_out = False
        try:
            process = subprocess.Popen(
                command, cwd=ROOT, env=env, stdin=subprocess.PIPE,
                stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                encoding="utf-8", errors="replace",
                creationflags=subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0,
                start_new_session=os.name != "nt",
            )
            try:
                stdout, stderr = process.communicate(input_script, timeout=timeout)
            except subprocess.TimeoutExpired:
                timed_out = True
                kill_tree(process)
                stdout, stderr = process.communicate(timeout=15)
            step.update(exit_code=process.returncode, stdout=stdout, stderr=stderr,
                        elapsed_seconds=round(time.monotonic() - started, 3), timed_out=timed_out)
        finally:
            if process is not None:
                kill_tree(process)
        require(not timed_out, f"{name} exceeded {timeout} seconds")
        require(process.returncode == 0, f"{name} failed; see its stdout/stderr in the evidence")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--nsh", default=shutil.which("nsh"), help="NSH 0.8.0 executable")
    parser.add_argument("--timeout", type=float, default=1200, help="seconds per NSH process, including builds")
    parser.add_argument("--evidence", type=Path, help="retained evidence JSON file")
    args = parser.parse_args()
    evidence_path = (
        args.evidence.expanduser().resolve()
        if args.evidence
        else Path(tempfile.mkdtemp(prefix="yoke-desktop-history-evidence-")) / "evidence.json"
    )
    evidence = {"journey": "desktop-history", "status": "failed", "steps": [], "requests": []}
    cli = None
    scratch = None
    try:
        require(bool(args.nsh), "NSH is not on PATH; supply --nsh")
        require(args.timeout > 0, "--timeout must be positive")
        config = json.loads((ROOT / "nsh.json").read_text(encoding="utf-8"))
        require(config.get("nsh") == "=0.8.0", "this regression targets the project's declared NSH 0.8.0")
        with tempfile.TemporaryDirectory(prefix="yoke-desktop-history-") as temporary:
            scratch = Path(temporary)
            evidence["scratch"] = str(scratch)
            binary = ROOT / "target/debug" / ("yoke.exe" if os.name == "nt" else "yoke")
            cli = VERIFY["Cli"](binary, scratch, [])
            env, evidence["environment"] = test_environment(cli)
            version = subprocess.run(
                [args.nsh, "--version"], cwd=ROOT, env=env, capture_output=True,
                encoding="utf-8", errors="replace", timeout=30, check=False,
                creationflags=subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0,
            )
            evidence["nsh_version"] = {
                "exit_code": version.returncode, "stdout": version.stdout, "stderr": version.stderr,
            }
            require(version.returncode == 0 and re.search(r"\b0\.8\.0\b", version.stdout),
                    "expected NSH 0.8.0; see nsh_version in the evidence")
            previous = [f"Saved desktop prompt {index:03}" for index in range(98)] + [PREVIOUS, SAVED]
            history_path = cli.config.parent / "prompt-history.json"
            history_path.write_text(json.dumps(previous, ensure_ascii=False) + "\n", encoding="utf-8")
            evidence["initial_history"] = previous

            # Customize only the standard HTTP fixture's prompt assertion.
            # The real Rust Conversation, component, native host, and model route remain in use.
            server = VERIFY["responses_server"]
            inspect.unwrap(server).__globals__["PROMPT"] = SUBMITTED
            with server(cli.requests, cli) as endpoint:
                cli.legacy_config(endpoint)
                evidence["endpoint"] = endpoint
                run_gpui(args.nsh, env, steps(), "navigation and one local turn", evidence, args.timeout)
                require(len(cli.requests) == 1, "expected exactly one Responses call after the first process")
                VERIFY["check_route"](cli.requests, "/legacy", "legacy-model", "legacy")
                require(cli.requests[0]["prompt_received"], "the endpoint did not receive the submitted raw prompt")

                actual = json.loads(history_path.read_text(encoding="utf-8"))
                evidence["history_after_send"] = actual
                require(actual == previous[1:] + [SUBMITTED], "history must retain the latest 100 raw prompts")
                run_gpui(args.nsh, env, steps(reopen=True), "fresh process persistent history", evidence, args.timeout)
                require(len(cli.requests) == 1, "history recall or reopening unexpectedly sent inference")
                require(json.loads(history_path.read_text(encoding="utf-8")) == actual,
                        "reading history changed its persisted contents")
                evidence["persisted_history_count"] = len(actual)
        evidence["status"] = "passed"
    except Exception as error:
        evidence["error"] = f"{type(error).__name__}: {error}"
    finally:
        if cli is not None:
            evidence["requests"] = cli.requests
        evidence["scratch_removed"] = scratch is None or not scratch.exists()
        if not evidence["scratch_removed"]:
            evidence["status"] = "failed"
        evidence_path.parent.mkdir(parents=True, exist_ok=True)
        evidence_path.write_text(
            json.dumps(evidence, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
        )
    print(f"Evidence: {evidence_path}")
    if evidence["status"] == "passed":
        print("PASS GPUI desktop history, native multiline caret, draft safety, local send, and persistence")
        return 0
    print(f"FAIL {evidence.get('error', 'temporary HOME was not removed')}", file=sys.stderr)
    return 1


if __name__ == "__main__":
    raise SystemExit(main())