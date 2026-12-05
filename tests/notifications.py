"""Run NSH headless UI regressions with an isolated home and no provider credentials."""

import argparse
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence", type=Path, help="Keep output.log and results.xml here")
    parser.add_argument("--filter", help="Run only matching test names")
    parser.add_argument("--timeout", type=int, default=1200)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    nsh = shutil.which("nsh")
    if not nsh:
        parser.error("Install the NSH version declared in nsh.json first")
    version = subprocess.check_output([nsh, "--version"], text=True, encoding="utf-8").strip()
    if not version.startswith("nsh 0.8.0 "):
        parser.error(f"Expected NSH 0.8.0; found {version}")
    evidence = (args.evidence or Path(tempfile.mkdtemp(prefix="yoke-notifications-evidence-"))).resolve()
    evidence.mkdir(parents=True, exist_ok=True)
    print(f"Evidence: {evidence}", flush=True)
    env = {key: value for key, value in os.environ.items()
           if not key.upper().startswith(("OPENAI_", "DEEPSEEK_", "YOKE_"))}
    # Capture the real toolchain paths before replacing HOME/USERPROFILE.
    toolchain_home = Path.home()
    env.setdefault("CARGO_HOME", str(toolchain_home / ".cargo"))
    env.setdefault("RUSTUP_HOME", str(toolchain_home / ".rustup"))
    env.update(CARGO_TARGET_DIR=str(repo / "target"), CARGO_TERM_COLOR="never", NO_COLOR="1")
    command = [nsh, "test", "--junit", str(evidence / "results.xml")]
    if args.filter:
        command += ["--filter", args.filter]
    flags = subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
    code = None
    scratch = None
    try:
        with tempfile.TemporaryDirectory(prefix="yoke-notifications-home-") as isolated:
            scratch = Path(isolated)
            env.update(HOME=isolated, USERPROFILE=isolated, TMPDIR=isolated, TMP=isolated, TEMP=isolated)
            with (evidence / "output.log").open("wb") as log:
                process = subprocess.Popen(command, cwd=repo, env=env, stdin=subprocess.DEVNULL,
                                           stdout=log, stderr=subprocess.STDOUT, creationflags=flags,
                                           start_new_session=os.name != "nt")
                try:
                    code = process.wait(timeout=args.timeout)
                except BaseException:
                    if os.name == "nt":
                        subprocess.run(["taskkill", "/PID", str(process.pid), "/T", "/F"],
                                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, creationflags=flags)
                    else:
                        os.killpg(process.pid, signal.SIGKILL)
                    code = process.wait()
                    raise
    finally:
        removed = scratch is not None and not scratch.exists()
        report = {"status": "passed" if code == 0 and removed else "failed",
                  "scratch_removed": removed, "exit_code": code}
        (evidence / "evidence.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print((evidence / "output.log").read_text(encoding="utf-8", errors="replace"))
    return code


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    raise SystemExit(main())
