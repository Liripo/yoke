#!/usr/bin/env python3
"""Check real Windows TUI OSC 7501 output through an isolated ConPTY.

Build yoke once, then run: python3 tests/terminal_status.py
Only the built binary, a disposable HOME, and the verify local Responses fixture
are used. No Rex session, external model, shell tool, or desktop toast is used.
Unsupported platforms report SKIP; an available but failing ConPTY reports FAIL.
"""

import argparse
import base64
import ctypes
from ctypes import wintypes
import json
import os
from pathlib import Path
import re
import runpy
import subprocess
import sys
import tempfile
import threading
import time


ROOT = Path(__file__).resolve().parents[1]
VERIFY = runpy.run_path(str(ROOT / ".agents/skills/verify/drive.py"))
require = VERIFY["require"]
OSC = re.compile(rb"\x1b\]7501;([^\x07\x1b]*)(?:\x07|\x1b\\)")
MESSAGES = {
    "idle": "等待输入",
    "working": "正在处理",
    "blocked": "等待审批",
    "done": "任务完成",
    "error": "任务失败",
}
RAW_LIMIT = 64 * 1024


class ConPTYUnavailable(RuntimeError):
    pass


class COORD(ctypes.Structure):
    _fields_ = [("X", ctypes.c_short), ("Y", ctypes.c_short)]


class STARTUPINFOW(ctypes.Structure):
    _fields_ = [
        ("cb", wintypes.DWORD), ("lpReserved", wintypes.LPWSTR),
        ("lpDesktop", wintypes.LPWSTR), ("lpTitle", wintypes.LPWSTR),
        ("dwX", wintypes.DWORD), ("dwY", wintypes.DWORD),
        ("dwXSize", wintypes.DWORD), ("dwYSize", wintypes.DWORD),
        ("dwXCountChars", wintypes.DWORD), ("dwYCountChars", wintypes.DWORD),
        ("dwFillAttribute", wintypes.DWORD), ("dwFlags", wintypes.DWORD),
        ("wShowWindow", wintypes.WORD), ("cbReserved2", wintypes.WORD),
        ("lpReserved2", ctypes.POINTER(ctypes.c_ubyte)),
        ("hStdInput", wintypes.HANDLE), ("hStdOutput", wintypes.HANDLE),
        ("hStdError", wintypes.HANDLE),
    ]


class STARTUPINFOEXW(ctypes.Structure):
    _fields_ = [("StartupInfo", STARTUPINFOW), ("lpAttributeList", ctypes.c_void_p)]


class PROCESS_INFORMATION(ctypes.Structure):
    _fields_ = [
        ("hProcess", wintypes.HANDLE), ("hThread", wintypes.HANDLE),
        ("dwProcessId", wintypes.DWORD), ("dwThreadId", wintypes.DWORD),
    ]


def win32_api():
    if os.name != "nt":
        raise ConPTYUnavailable("Windows ConPTY is required; this is not a simulated TTY test")
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    if not hasattr(kernel, "CreatePseudoConsole"):
        raise ConPTYUnavailable("CreatePseudoConsole is unavailable on this Windows version")
    signatures = {
        "CreatePipe": ([ctypes.POINTER(wintypes.HANDLE), ctypes.POINTER(wintypes.HANDLE),
                        ctypes.c_void_p, wintypes.DWORD], wintypes.BOOL),
        "CreatePseudoConsole": ([COORD, wintypes.HANDLE, wintypes.HANDLE, wintypes.DWORD,
                                 ctypes.POINTER(wintypes.HANDLE)], ctypes.c_int32),
        "ClosePseudoConsole": ([wintypes.HANDLE], None),
        "InitializeProcThreadAttributeList": ([ctypes.c_void_p, wintypes.DWORD, wintypes.DWORD,
                                               ctypes.POINTER(ctypes.c_size_t)], wintypes.BOOL),
        "UpdateProcThreadAttribute": ([ctypes.c_void_p, wintypes.DWORD, ctypes.c_size_t,
                                       ctypes.c_void_p, ctypes.c_size_t, ctypes.c_void_p,
                                       ctypes.c_void_p], wintypes.BOOL),
        "DeleteProcThreadAttributeList": ([ctypes.c_void_p], None),
        "CreateProcessW": ([wintypes.LPCWSTR, wintypes.LPWSTR, ctypes.c_void_p, ctypes.c_void_p,
                            wintypes.BOOL, wintypes.DWORD, ctypes.c_void_p, wintypes.LPCWSTR,
                            ctypes.POINTER(STARTUPINFOEXW), ctypes.POINTER(PROCESS_INFORMATION)],
                           wintypes.BOOL),
        "PeekNamedPipe": ([wintypes.HANDLE, ctypes.c_void_p, wintypes.DWORD,
                           ctypes.POINTER(wintypes.DWORD), ctypes.POINTER(wintypes.DWORD),
                           ctypes.POINTER(wintypes.DWORD)], wintypes.BOOL),
        "ReadFile": ([wintypes.HANDLE, ctypes.c_void_p, wintypes.DWORD,
                      ctypes.POINTER(wintypes.DWORD), ctypes.c_void_p], wintypes.BOOL),
        "WriteFile": ([wintypes.HANDLE, ctypes.c_void_p, wintypes.DWORD,
                       ctypes.POINTER(wintypes.DWORD), ctypes.c_void_p], wintypes.BOOL),
        "WaitForSingleObject": ([wintypes.HANDLE, wintypes.DWORD], wintypes.DWORD),
        "GetExitCodeProcess": ([wintypes.HANDLE, ctypes.POINTER(wintypes.DWORD)], wintypes.BOOL),
        "TerminateProcess": ([wintypes.HANDLE, wintypes.UINT], wintypes.BOOL),
        "CloseHandle": ([wintypes.HANDLE], wintypes.BOOL),
    }
    for name, (arguments, result) in signatures.items():
        function = getattr(kernel, name)
        function.argtypes = arguments
        function.restype = result
    return kernel


def checked(result, operation):
    if not result:
        raise ctypes.WinError(ctypes.get_last_error(), operation)
    return result


class Terminal:
    """Own one hidden child and drain its ConPTY, including during shutdown."""

    def __init__(self, kernel, cli):
        self.kernel = kernel
        self.started = time.monotonic()
        self.condition = threading.Condition()
        self.input_lock = threading.Lock()
        self.stop_reader = threading.Event()
        self.reader = None
        self.process = None
        self.pid = None
        self.pseudo = None
        self.input_read = self.input_write = self.output_read = self.output_write = None
        self.raw_tail = bytearray()
        self.pending_osc = bytearray()
        self.pending_dsr = bytearray()
        self.statuses = []
        self.reader_errors = []
        self.output_bytes = self.dsr_replies = 0
        self.exit_code = None
        self.forced_exit = False
        self.closed = False
        self.pseudoconsole_closed = False
        try:
            self.input_read, self.input_write = self.pipe()
            self.output_read, self.output_write = self.pipe()
            pseudo = wintypes.HANDLE()
            result = kernel.CreatePseudoConsole(
                COORD(100, 36), self.input_read, self.output_write, 0, ctypes.byref(pseudo)
            )
            if result < 0:
                if result & 0xFFFFFFFF in (0x80004001, 0x8007047E):
                    raise ConPTYUnavailable(f"CreatePseudoConsole is unsupported: HRESULT 0x{result & 0xFFFFFFFF:08x}")
                raise RuntimeError(f"CreatePseudoConsole failed: HRESULT 0x{result & 0xFFFFFFFF:08x}")
            self.pseudo = pseudo
            self.close_handle("input_read")
            self.close_handle("output_write")
            # Drain before starting the child: startup terminal queries also need answers.
            self.reader = threading.Thread(target=self.drain, name="yoke-conpty-drain", daemon=True)
            self.reader.start()
            self.start_child(cli)
        except BaseException:
            self.close()
            raise

    def pipe(self):
        read, write = wintypes.HANDLE(), wintypes.HANDLE()
        checked(self.kernel.CreatePipe(ctypes.byref(read), ctypes.byref(write), None, 0), "CreatePipe")
        return read, write

    def start_child(self, cli):
        size = ctypes.c_size_t()
        self.kernel.InitializeProcThreadAttributeList(None, 1, 0, ctypes.byref(size))
        require(size.value > 0, "InitializeProcThreadAttributeList did not report its buffer size")
        attributes = ctypes.create_string_buffer(size.value)
        checked(self.kernel.InitializeProcThreadAttributeList(attributes, 1, 0, ctypes.byref(size)),
                "InitializeProcThreadAttributeList")
        try:
            checked(self.kernel.UpdateProcThreadAttribute(
                attributes, 0, 0x00020016, self.pseudo, ctypes.sizeof(wintypes.HANDLE), None, None
            ), "UpdateProcThreadAttribute(PSEUDOCONSOLE)")
            startup = STARTUPINFOEXW()
            startup.StartupInfo.cb = ctypes.sizeof(startup)
            # Match Windows Terminal's ConptyConnection: STARTF_USESTDHANDLES
            # with NULL handles asks console attachment to populate all three.
            # Without it, redirected handles from this test runner can survive
            # in the child even though it is attached to the pseudoconsole.
            startup.StartupInfo.dwFlags = 0x00000100 | 0x00000001
            startup.StartupInfo.wShowWindow = 0  # SW_HIDE; ConPTY has no visible console window.
            startup.lpAttributeList = ctypes.cast(attributes, ctypes.c_void_p)
            process = PROCESS_INFORMATION()
            command = ctypes.create_unicode_buffer(subprocess.list2cmdline([str(cli.binary)]))
            # Do not inherit the real HOME, provider keys, application data, or user terminal.
            env = {**cli.env, "TERM": "xterm-256color", "COLORTERM": "truecolor"}
            environment = ctypes.create_unicode_buffer(
                "\0".join(f"{key}={value}" for key, value in sorted(env.items(), key=lambda item: item[0].upper()))
                + "\0\0"
            )
            checked(self.kernel.CreateProcessW(
                str(cli.binary), command, None, None, False,
                0x00080000 | 0x00000400,  # EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT
                environment, str(cli.cwd), ctypes.byref(startup), ctypes.byref(process)
            ), "CreateProcessW(yoke)")
            self.process = process.hProcess
            self.pid = process.dwProcessId
            self.kernel.CloseHandle(process.hThread)
        finally:
            self.kernel.DeleteProcThreadAttributeList(attributes)

    def close_handle(self, name):
        handle = getattr(self, name)
        if handle:
            self.kernel.CloseHandle(handle)
            setattr(self, name, None)

    def alive(self):
        return bool(self.process) and self.kernel.WaitForSingleObject(self.process, 0) == 0x00000102

    def send(self, data):
        with self.input_lock:
            require(bool(self.input_write), "ConPTY input is closed")
            offset = 0
            while offset < len(data):
                chunk = data[offset:]
                written = wintypes.DWORD()
                checked(self.kernel.WriteFile(self.input_write, chunk, len(chunk), ctypes.byref(written), None),
                        "WriteFile(ConPTY input)")
                require(written.value > 0, "ConPTY input made no progress")
                offset += written.value

    def consume(self, chunk):
        with self.condition:
            self.output_bytes += len(chunk)
            self.raw_tail.extend(chunk)
            del self.raw_tail[:-RAW_LIMIT]
            self.pending_osc.extend(chunk)
            consumed = 0
            for match in OSC.finditer(self.pending_osc):
                consumed = match.end()
                try:
                    fields = {}
                    for item in match[1].decode("ascii").split(":"):
                        key, value = item.split("=", 1)
                        require(key not in fields, f"duplicate OSC field: {key}")
                        fields[key] = value
                    state = fields.get("state")
                    require(state in MESSAGES, f"unexpected OSC state: {state}")
                    require(fields.get("app") == "yoke", "OSC app must be yoke")
                    expected = {"state", "app", "msg"} | ({"kind"} if state == "blocked" else set())
                    require(set(fields) == expected, "expected a complete root OSC record without an id")
                    if state == "blocked":
                        require(fields["kind"] == "permission", "blocked must name permission")
                    message = base64.b64decode(fields["msg"], validate=True).decode("utf-8")
                    require(base64.b64encode(message.encode()).decode("ascii") == fields["msg"],
                            "OSC message must use canonical standard base64")
                    require(message == MESSAGES[state], "OSC message did not decode to its fixed UTF-8 text")
                    require(len(self.statuses) < 128, "unexpectedly many OSC status reports")
                    self.statuses.append({
                        "state": state, "message": message, "fields": fields,
                        "elapsed_seconds": round(time.monotonic() - self.started, 3),
                        "frame": match[0].decode("ascii"),
                    })
                except Exception as error:
                    self.reader_errors.append(f"invalid OSC 7501: {error}")
            if consumed:
                del self.pending_osc[:consumed]
            # A full record is tiny; retain enough to catch records split across pipe reads.
            if len(self.pending_osc) > 4096:
                del self.pending_osc[:-4096]
            self.condition.notify_all()
        # Answer cursor-position queries, including requests split across reads.
        self.pending_dsr.extend(chunk)
        query = b"\x1b[6n"
        while query in self.pending_dsr:
            position = self.pending_dsr.index(query)
            del self.pending_dsr[:position + len(query)]
            self.send(b"\x1b[1;1R")
            self.dsr_replies += 1
        if len(self.pending_dsr) >= len(query):
            del self.pending_dsr[:-(len(query) - 1)]

    def drain(self):
        try:
            while not self.stop_reader.is_set():
                available = wintypes.DWORD()
                if not self.kernel.PeekNamedPipe(self.output_read, None, 0, None, ctypes.byref(available), None):
                    error = ctypes.get_last_error()
                    if error in (109, 232, 233):  # broken pipe / no data / pipe not connected
                        return
                    raise ctypes.WinError(error, "PeekNamedPipe(ConPTY output)")
                if not available.value:
                    self.stop_reader.wait(0.01)
                    continue
                buffer = ctypes.create_string_buffer(min(available.value, 16 * 1024))
                count = wintypes.DWORD()
                checked(self.kernel.ReadFile(self.output_read, buffer, len(buffer), ctypes.byref(count), None),
                        "ReadFile(ConPTY output)")
                if count.value:
                    self.consume(buffer.raw[:count.value])
        except Exception as error:
            with self.condition:
                self.reader_errors.append(f"{type(error).__name__}: {error}")
                self.condition.notify_all()

    def wait(self, predicate, description, timeout):
        deadline = time.monotonic() + timeout
        with self.condition:
            while not predicate():
                require(not self.reader_errors, "; ".join(self.reader_errors))
                require(self.alive(), f"yoke exited before {description}")
                remaining = deadline - time.monotonic()
                require(remaining > 0, f"timed out waiting for {description}")
                self.condition.wait(min(remaining, 0.05))
            require(not self.reader_errors, "; ".join(self.reader_errors))

    def states(self):
        with self.condition:
            return [item["state"] for item in self.statuses]

    def observe(self, duration):
        deadline = time.monotonic() + duration
        while time.monotonic() < deadline:
            require(not self.reader_errors, "; ".join(self.reader_errors))
            require(self.alive(), "yoke exited while checking its final status")
            self.stop_reader.wait(min(0.05, max(0, deadline - time.monotonic())))

    def close(self):
        if self.closed:
            return
        self.closed = True
        failures = []
        if self.alive():
            try:
                self.send(b"\x03")
            except Exception:
                pass
            if self.kernel.WaitForSingleObject(self.process, 1500) == 0x00000102:
                self.forced_exit = True
                # This handle belongs exclusively to the child created above.
                if not self.kernel.TerminateProcess(self.process, 1):
                    failures.append(f"TerminateProcess: {ctypes.get_last_error()}")
                if self.kernel.WaitForSingleObject(self.process, 5000) == 0x00000102:
                    failures.append("owned yoke process did not stop")
        if self.process:
            code = wintypes.DWORD()
            if self.kernel.GetExitCodeProcess(self.process, ctypes.byref(code)):
                self.exit_code = code.value
        self.close_handle("input_read")
        self.close_handle("output_write")
        if self.pseudo:
            # ClosePseudoConsole can block on a full output pipe. The drainer must
            # remain active until it returns; a bounded helper also guards regressions.
            pseudo, self.pseudo = self.pseudo, None
            closer = threading.Thread(target=self.kernel.ClosePseudoConsole, args=(pseudo,), daemon=True)
            closer.start()
            closer.join(timeout=10)
            self.pseudoconsole_closed = not closer.is_alive()
            if not self.pseudoconsole_closed:
                failures.append("ClosePseudoConsole did not complete while output was being drained")
        self.stop_reader.set()
        if self.reader:
            self.reader.join(timeout=2)
            if self.reader.is_alive():
                failures.append("ConPTY drainer did not stop")
        for name in ("input_write", "output_read", "process"):
            self.close_handle(name)
        if failures:
            raise RuntimeError("; ".join(failures))

    def snapshot(self):
        with self.condition:
            return {
                "pid": self.pid, "exit_code": self.exit_code, "forced_exit": self.forced_exit,
                "pseudoconsole_closed": self.pseudoconsole_closed,
                "stdout_terminal_proved_by_guarded_osc": bool(self.statuses),
                "statuses": list(self.statuses), "states": self.states(),
                "output_bytes": self.output_bytes, "dsr_replies": self.dsr_replies,
                "reader_errors": list(self.reader_errors),
                "raw_tail_utf8": bytes(self.raw_tail).decode("utf-8", errors="replace"),
                "raw_tail_base64": base64.b64encode(self.raw_tail).decode("ascii"),
                "raw_tail_limit_bytes": RAW_LIMIT,
            }


class ReasoningGate:
    """Expose when the standard fixture has flushed reasoning and paused."""

    def __init__(self):
        self.entered = threading.Event()
        self.release = threading.Event()

    def wait(self, timeout=None):
        self.entered.set()
        return self.release.wait(timeout)

    def set(self):
        self.release.set()


def run_case(kernel, binary, scratch, evidence, timeout, name):
    case_scratch = scratch / name
    case_scratch.mkdir()
    cli = VERIFY["Cli"](binary, case_scratch, [])
    case = {"name": name, "command": [str(binary)], "cwd": str(cli.cwd),
            "home": cli.env["HOME"], "requests": cli.requests}
    evidence["cases"].append(case)
    terminal = None
    gate = ReasoningGate() if name == "cancel" else None
    outside = case_scratch / "outside.txt"
    if name == "blocked":
        outside.write_text("untouched fixture\n", encoding="utf-8")
        cli.tool_call = {"name": "file_write", "arguments": {
            "path": str(outside), "content": "must never be written",
        }}
    if gate:
        cli.reasoning = VERIFY["REASONING_TEXT"]
        cli.reasoning_gate = gate
    try:
        with VERIFY["responses_server"](cli.requests, cli) as endpoint:
            cli.legacy_config(endpoint)
            if name == "error":
                # A deterministic native configuration failure exercises error
                # reporting without an external endpoint or retry delays.
                cli.config.write_text('provider = "fixture-missing"\n', encoding="utf-8")
            case["endpoint"] = endpoint
            try:
                terminal = Terminal(kernel, cli)
                terminal.wait(lambda: terminal.states() == ["idle"], "initial idle OSC", timeout)
                require(not cli.requests, "opening the TUI unexpectedly requested inference")
                prompt = VERIFY["PROMPT"]
                terminal.send(b"\x1b[200~" + prompt.encode("utf-8") + b"\x1b[201~")
                # NSH commits a Paste event before Enter consumes the editor's
                # value. Sending both in one write can submit the previous draft.
                terminal.wait(lambda: all(character.encode("utf-8") in terminal.raw_tail for character in prompt),
                              "pasted prompt to appear in the real composer", timeout)
                terminal.observe(0.1)
                terminal.send(b"\r")
                terminal.wait(lambda: "working" in terminal.states(), "working OSC after a real paste and Enter", timeout)
                if name == "cancel":
                    terminal.wait(gate.entered.is_set, "fixture reasoning stream to pause", timeout)
                    terminal.send(b"\x1b")
                    terminal.wait(lambda: terminal.states() == ["idle", "working", "idle"],
                                  "idle OSC after Escape cancellation", timeout)
                    gate.set()
                    # Release the old response too: cancellation must not later report done.
                    terminal.observe(1.0)
                elif name == "error":
                    terminal.wait(lambda: "error" in terminal.states(), "error OSC after the native provider failure", timeout)
                    terminal.observe(0.2)
                elif name == "blocked":
                    terminal.wait(lambda: "blocked" in terminal.states(), "blocked permission OSC for an external write", timeout)
                    require(outside.read_text(encoding="utf-8") == "untouched fixture\n",
                            "external file changed before approval")
                    terminal.observe(0.1)
                    terminal.send(b"n")
                    terminal.wait(lambda: "done" in terminal.states(), "done OSC after denying the external write", timeout)
                    terminal.observe(0.2)
                    require(outside.read_text(encoding="utf-8") == "untouched fixture\n",
                            "denied external write changed the fixture")
                    case["outside_file_unchanged"] = True
                else:
                    terminal.wait(lambda: "done" in terminal.states(), "done OSC after the local response", timeout)
                    terminal.observe(0.2)
                count = 0 if name == "error" else 2 if name == "blocked" else 1
                require(len(cli.requests) == count, f"{name}: expected exactly {count} local Responses calls")
                if count:
                    VERIFY["check_route"](cli.requests, "/legacy", "legacy-model", "legacy")
                    require(cli.requests[0]["prompt_received"], "the fixture did not receive the pasted raw prompt")
                if name == "blocked":
                    require("operation refused" in (cli.requests[-1]["tool_results"] or ""),
                            "the model did not receive the denied write result")
            finally:
                if gate:
                    gate.set()
                if terminal:
                    try:
                        terminal.close()
                    finally:
                        case.update(terminal.snapshot())
        expected = {
            "complete": ["idle", "working", "done"],
            "cancel": ["idle", "working", "idle"],
            "error": ["idle", "working", "error"],
            "blocked": ["idle", "working", "blocked", "working", "done"],
        }[name]
        require(case["states"] == expected, f"{name}: expected {expected}, got {case['states']}")
        require(not case["reader_errors"], "; ".join(case["reader_errors"]))
        require(case["pseudoconsole_closed"], "ConPTY was not closed")
        case["status"] = "passed"
    except Exception as error:
        case["status"] = "failed"
        case["error"] = f"{type(error).__name__}: {error}"
        raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, default=ROOT / "target/debug/yoke.exe", help="already-built Windows binary")
    parser.add_argument("--timeout", type=float, default=20, help="seconds per awaited TUI transition")
    parser.add_argument("--evidence", type=Path, help="retained JSON evidence file")
    args = parser.parse_args()
    evidence_path = (args.evidence.expanduser().resolve() if args.evidence else
                     Path(tempfile.mkdtemp(prefix="yoke-terminal-status-evidence-")) / "evidence.json")
    evidence = {"journey": "terminal-status-conpty", "status": "failed", "cases": [],
                "platform": sys.platform, "pointer_bits": ctypes.sizeof(ctypes.c_void_p) * 8}
    scratch = None
    try:
        kernel = win32_api()
        require(args.timeout > 0, "--timeout must be positive")
        binary = args.bin.expanduser().resolve()
        require(binary.is_file(), f"built yoke binary is missing: {binary}; build it before running this test")
        with tempfile.TemporaryDirectory(prefix="yoke-terminal-status-") as temporary:
            scratch = Path(temporary)
            evidence["scratch"] = str(scratch)
            for name in ("complete", "cancel", "error", "blocked"):
                run_case(kernel, binary, scratch, evidence, args.timeout, name)
        evidence["status"] = "passed"
    except ConPTYUnavailable as error:
        evidence.update(status="skipped", reason=str(error))
    except Exception as error:
        evidence["error"] = f"{type(error).__name__}: {error}"
    finally:
        evidence["scratch_removed"] = scratch is None or not scratch.exists()
        if not evidence["scratch_removed"]:
            evidence.update(status="failed", cleanup_error="temporary HOME and workspace were not removed")
        evidence_path.parent.mkdir(parents=True, exist_ok=True)
        evidence_path.write_text(json.dumps(evidence, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"Evidence: {evidence_path}")
    if evidence["status"] == "passed":
        print("PASS real ConPTY completion, Escape cancellation without done, native error, and blocked permission reports")
        return 0
    if evidence["status"] == "skipped":
        print(f"SKIP {evidence['reason']}")
        return 0
    print(f"FAIL {evidence.get('error', evidence.get('cleanup_error', 'unknown error'))}", file=sys.stderr)
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
