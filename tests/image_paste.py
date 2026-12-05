#!/usr/bin/env python3
"""Shared fixtures for real GUI and ConPTY image-paste regression drives.

The fixture never reads or writes the machine's clipboard. Native UI steps use
NSH's synthetic rich paste, or a terminal's bracketed paste of an owned image
path. All model requests terminate at the verify loopback Responses fixture.
"""

from contextlib import contextmanager
import base64
import codecs
import hashlib
import inspect
import io
import json
import os
from pathlib import Path
import re
import runpy
import struct
import subprocess
import threading
import types
import unicodedata
import zlib


ROOT = Path(__file__).resolve().parents[1]
VERIFY = runpy.run_path(str(ROOT / ".agents/skills/verify/drive.py"))
require = VERIFY["require"]
PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"
RGBA = bytes((255, 0, 0, 255, 0, 255, 0, 128,
              0, 0, 255, 255, 255, 255, 255, 0))
OPAQUE_RGBA = bytes((255, 0, 0, 255, 0, 255, 0, 255,
                     0, 0, 255, 255, 255, 255, 255, 255))
PAUSE_MARKER = "PAUSE_IMAGE_PASTE"
PAUSE_REASONING = "IMAGE_PASTE_STREAM_WAITING"
FAIL_MARKER = "FAIL_IMAGE_PASTE"
REPLY_PREFIX = "LOCAL IMAGE PASTE REPLY "


def png_fixture():
    def chunk(kind, payload):
        return (struct.pack(">I", len(payload)) + kind + payload
                + struct.pack(">I", zlib.crc32(kind + payload) & 0xFFFFFFFF))
    rows = b"\0" + RGBA[:8] + b"\0" + RGBA[8:]
    return (PNG_SIGNATURE
            + chunk(b"IHDR", struct.pack(">IIBBBBB", 2, 2, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows))
            + chunk(b"IEND", b""))


def bmp_fixture():
    # A bottom-up 24-bit bitmap, as a Windows DIB may reach GPUI. Its row
    # padding and BGR ordering catch flipped or incorrectly converted images.
    rows = bytes((255, 0, 0, 255, 255, 255, 0, 0,
                  0, 0, 255, 0, 255, 0, 0, 0))
    info = struct.pack("<IiiHHIIiiII", 40, 2, 2, 1, 24, 0, len(rows), 0, 0, 0, 0)
    return b"BM" + struct.pack("<IHHI", 14 + len(info) + len(rows), 0, 0, 54) + info + rows


def png_rgba(data):
    """Decode the tiny RGB/RGBA PNGs in this test without installing Pillow."""
    require(data.startswith(PNG_SIGNATURE), "image payload is not PNG")
    at, encoded = 8, bytearray()
    width = height = color = depth = interlace = None
    while at < len(data):
        require(at + 12 <= len(data), "truncated PNG chunk")
        size = struct.unpack_from(">I", data, at)[0]
        kind = data[at + 4:at + 8]
        payload = data[at + 8:at + 8 + size]
        require(at + 12 + size <= len(data), "truncated PNG chunk data")
        crc = struct.unpack_from(">I", data, at + 8 + size)[0]
        require(zlib.crc32(kind + payload) & 0xFFFFFFFF == crc, "invalid PNG CRC")
        if kind == b"IHDR":
            width, height, depth, color, compression, filtering, interlace = struct.unpack(">IIBBBBB", payload)
            require(compression == filtering == 0, "unsupported test PNG compression/filter")
        elif kind == b"IDAT":
            encoded.extend(payload)
        at += size + 12
        if kind == b"IEND":
            break
    require(width == height == 2 and depth == 8 and color in (2, 6) and interlace == 0,
            f"unexpected normalized PNG header: {width}x{height}, depth={depth}, color={color}")
    channels = 4 if color == 6 else 3
    stride = width * channels
    raw = zlib.decompress(encoded)
    require(len(raw) == height * (stride + 1), "unexpected PNG scanline size")
    previous, pixels = bytearray(stride), bytearray()
    for y in range(height):
        filtering = raw[y * (stride + 1)]
        row = bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        require(filtering in range(5), "unsupported PNG row filter")
        for x in range(stride):
            left = row[x - channels] if x >= channels else 0
            above = previous[x]
            upper_left = previous[x - channels] if x >= channels else 0
            if filtering == 1:
                predictor = left
            elif filtering == 2:
                predictor = above
            elif filtering == 3:
                predictor = (left + above) // 2
            elif filtering == 4:
                p = left + above - upper_left
                distances = (abs(p - left), abs(p - above), abs(p - upper_left))
                predictor = (left, above, upper_left)[distances.index(min(distances))]
            else:
                predictor = 0
            row[x] = (row[x] + predictor) & 255
        previous = row
        for x in range(width):
            pixels.extend(row[x * channels:x * channels + 3])
            pixels.append(row[x * channels + 3] if channels == 4 else 255)
    return bytes(pixels)


def latest_user_content(body):
    # Rig emits one Responses message per part of a multimodal UserContent.
    # A turn is the trailing contiguous user block, not only its final image.
    block = []
    for item in reversed(body.get("input", [])):
        if isinstance(item, dict) and item.get("role") == "user":
            block.append(item)
        elif block:
            break
    require(bool(block), "request has no user message")
    parts = []
    for item in reversed(block):
        content = item.get("content", [])
        parts.extend(content if isinstance(content, list) else [{"type": "input_text", "text": content}])
    return parts


def user_text(body):
    return "\n".join(item.get("text", "") for item in latest_user_content(body)
                     if item.get("type") == "input_text")


def assert_wire_images(body, expected_pixels, text_marker=None):
    content = latest_user_content(body)
    images = [item for item in content if item.get("type") == "input_image"]
    require(len(images) == len(expected_pixels),
            f"expected {len(expected_pixels)} current-turn image(s), got {len(images)}")
    proofs = []
    for image, expected in zip(images, expected_pixels):
        uri = image.get("image_url", "")
        require(uri.startswith("data:image/png;base64,"), "image must be carried as typed PNG bytes")
        png = base64.b64decode(uri.split(",", 1)[1], validate=True)
        require(png_rgba(png) == expected, "model received different image pixels")
        proofs.append({"sha256": hashlib.sha256(png).hexdigest(), "bytes": len(png), "pixels_match": True})
    if text_marker is not None:
        require(user_text(body).count(text_marker) == 1, "pasted prompt text was duplicated or lost")
    return proofs


class StreamGate:
    def __init__(self):
        self.entered = threading.Event()
        self.release = threading.Event()

    def wait(self, timeout=None):
        self.entered.set()
        # The driver or fixture teardown releases this gate. Avoid an automatic
        # model completion racing the deliberate cancel on a slow UI host.
        return self.release.wait()

    def set(self):
        self.release.set()


@contextmanager
def image_responses_server(cli, calls):
    """Reuse the standard verify SSE wire shape, adding input-image evidence."""
    server_factory = VERIFY["responses_server"]
    scope = inspect.unwrap(server_factory).__globals__
    original_server = scope["ThreadingHTTPServer"]
    gates = []
    failure_seen = False
    pause_seen = False

    class RecordingServer(original_server):
        def __init__(self, address, handler, *args, **kwargs):
            class RecordingHandler(handler):
                def do_POST(self):
                    nonlocal failure_seen, pause_seen
                    size = int(self.headers.get("Content-Length", "0"))
                    require(size <= 1024 * 1024, "unexpectedly large image fixture request")
                    raw = self.rfile.read(size)
                    body = json.loads(raw)
                    text = user_text(body)
                    credential = next((label for label, key in VERIFY["KEYS"].items()
                                       if self.headers.get("Authorization") == "Bearer " + key), None)
                    record = {"path": self.path, "model": body.get("model"), "credential": credential,
                              "input": body.get("input"), "body": body}
                    calls.append(record)
                    for gate in gates:
                        gate.set()
                    if FAIL_MARKER in text and not failure_seen:
                        failure_seen = True
                        payload = json.dumps({"error": {"message": "deliberate local image-paste failure",
                                                       "type": "invalid_request_error",
                                                       "code": "fixture_error"}}).encode()
                        self.send_response(400)
                        self.send_header("Content-Type", "application/json")
                        self.send_header("Content-Length", str(len(payload)))
                        self.end_headers()
                        self.wfile.write(payload)
                        record["deliberate_failure"] = True
                        return
                    cli.reply_text = REPLY_PREFIX + str(len(calls))
                    cli.reasoning = None
                    cli.reasoning_gate = None
                    if PAUSE_MARKER in text and not pause_seen:
                        pause_seen = True
                        cli.reasoning = PAUSE_REASONING
                        cli.reasoning_gate = StreamGate()
                        gates.append(cli.reasoning_gate)
                    original_reader = self.rfile
                    self.rfile = io.BytesIO(raw)
                    try:
                        super().do_POST()
                    except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
                        record["client_disconnected"] = True
                    finally:
                        self.rfile = original_reader
            super().__init__(address, RecordingHandler, *args, **kwargs)

    scope["ThreadingHTTPServer"] = RecordingServer
    try:
        with server_factory(cli.requests, cli) as endpoint:
            try:
                yield endpoint
            finally:
                for gate in gates:
                    gate.set()
    finally:
        scope["ThreadingHTTPServer"] = original_server


class TinyScreen:
    """The cursor/erase subset emitted by ratatui, for current-screen assertions."""
    def __init__(self, columns=100, rows=36):
        self.columns, self.rows = columns, rows
        self.cells = [[" "] * columns for _ in range(rows)]
        self.row = self.col = 0
        self.saved = (0, 0)
        self.top, self.bottom = 0, rows - 1
        self.pending = ""
        self.decoder = codecs.getincrementaldecoder("utf-8")("replace")

    def text(self):
        return "\n".join("".join(row).rstrip() for row in self.cells)

    def blank(self):
        return [" "] * self.columns

    def newline(self):
        if self.row == self.bottom:
            self.cells.pop(self.top)
            self.cells.insert(self.bottom, self.blank())
        else:
            self.row = min(self.rows - 1, self.row + 1)

    def csi(self, parameters, final):
        if final == "m":
            return
        if parameters.startswith(("?", ">", "<")):
            return
        values = [int(value or 0) for value in parameters.split(";")] if parameters else [0]
        n = values[0] or 1
        if final in ("H", "f"):
            self.row = max(0, min(self.rows - 1, n - 1))
            self.col = max(0, min(self.columns - 1, (values[1] or 1) - 1 if len(values) > 1 else 0))
        elif final == "A":
            self.row = max(self.top, self.row - n)
        elif final == "B":
            self.row = min(self.bottom, self.row + n)
        elif final == "C":
            self.col = min(self.columns - 1, self.col + n)
        elif final == "D":
            self.col = max(0, self.col - n)
        elif final == "G":
            self.col = min(self.columns - 1, n - 1)
        elif final == "d":
            self.row = min(self.rows - 1, n - 1)
        elif final == "E":
            self.row, self.col = min(self.bottom, self.row + n), 0
        elif final == "F":
            self.row, self.col = max(self.top, self.row - n), 0
        elif final == "J":
            if values[0] in (2, 3):
                self.cells = [self.blank() for _ in range(self.rows)]
            elif values[0] == 0:
                self.cells[self.row][self.col:] = [" "] * (self.columns - self.col)
                for row in range(self.row + 1, self.rows):
                    self.cells[row] = self.blank()
            elif values[0] == 1:
                for row in range(self.row):
                    self.cells[row] = self.blank()
                self.cells[self.row][:self.col + 1] = [" "] * (self.col + 1)
        elif final == "K":
            if values[0] == 2:
                self.cells[self.row] = self.blank()
            elif values[0] == 1:
                self.cells[self.row][:self.col + 1] = [" "] * (self.col + 1)
            else:
                self.cells[self.row][self.col:] = [" "] * (self.columns - self.col)
        elif final == "P":
            row = self.cells[self.row]
            self.cells[self.row] = (row[:self.col] + row[self.col + n:] + [" "] * n)[:self.columns]
        elif final == "@":
            row = self.cells[self.row]
            self.cells[self.row] = (row[:self.col] + [" "] * n + row[self.col:])[:self.columns]
        elif final == "X":
            end = min(self.columns, self.col + n)
            self.cells[self.row][self.col:end] = [" "] * (end - self.col)
        elif final == "S":
            for _ in range(n):
                self.cells.pop(self.top)
                self.cells.insert(self.bottom, self.blank())
        elif final == "T":
            for _ in range(n):
                self.cells.pop(self.bottom)
                self.cells.insert(self.top, self.blank())
        elif final == "r":
            self.top = max(0, n - 1)
            self.bottom = min(self.rows - 1, (values[1] or self.rows) - 1 if len(values) > 1 else self.rows - 1)
        elif final == "s":
            self.saved = self.row, self.col
        elif final == "u":
            self.row, self.col = self.saved

    def feed(self, data):
        self.pending += self.decoder.decode(data)
        while self.pending:
            if self.pending[0] == "\x1b":
                if len(self.pending) < 2:
                    return
                if self.pending[1] == "[":
                    match = re.match(r"\x1b\[([0-?]*)(?:[ -/]*)([@-~])", self.pending)
                    if match is None:
                        return
                    self.csi(match[1], match[2])
                    self.pending = self.pending[match.end():]
                elif self.pending[1] == "]":
                    endings = [at for at in (self.pending.find("\x07"), self.pending.find("\x1b\\"))
                               if at >= 0]
                    if not endings:
                        return
                    at = min(endings)
                    self.pending = self.pending[at + (2 if self.pending[at] == "\x1b" else 1):]
                else:
                    code = self.pending[1]
                    if code == "7":
                        self.saved = self.row, self.col
                    elif code == "8":
                        self.row, self.col = self.saved
                    self.pending = self.pending[2:]
                continue
            char, self.pending = self.pending[0], self.pending[1:]
            if char == "\r":
                self.col = 0
            elif char in "\n\v\f":
                self.newline()
            elif char == "\b":
                self.col = max(0, self.col - 1)
            elif char == "\t":
                self.col = min(self.columns - 1, (self.col // 8 + 1) * 8)
            elif ord(char) >= 32 and not unicodedata.combining(char) and char != "\ufe0f":
                width = 2 if unicodedata.east_asian_width(char) in ("W", "F") else 1
                if self.col + width > self.columns:
                    self.col = 0
                    self.newline()
                self.cells[self.row][self.col] = char
                if width == 2:
                    self.cells[self.row][self.col + 1] = ""
                self.col += width

def gui_steps(png, bmp, screenshot=None, appearance=None):
    steps = r'''
const equal = (actual, expected) => {
  if (actual !== expected) throw new Error(JSON.stringify({ actual, expected }));
};
const composer = "id:composer";
const attached = () => app.count("id:remove-attachment");
const decoded = () => app.count("id:attachment-preview-loaded");
await app.waitFor(composer, { timeout: 10000 });
await app.waitUntil(() => app.enabled(composer), { timeout: 10000 });
await app.type(composer, "");
__APPEARANCE_SETUP__
// Consecutive native snapshots enqueue independently and preserve both images.
await app.paste(composer, { files: [__PNG__] });
await app.paste(composer, { files: [__BMP__] });
await app.waitUntil(() => attached() === 2 && decoded() === 2 && app.enabled("id:send-message"));
const previewBoxes = [0, 1].map((index) => app.layout(`id:attachment-preview >> nth=${index}`));
if (previewBoxes.some((box) => !box || box.width <= 0 || box.height <= 0 || box.hidden || box.clipped)) {
  throw new Error("invisible image preview: " + JSON.stringify(previewBoxes));
}
if (app.texts().some((text) => text.includes("粘贴图片.png"))) {
  throw new Error("image attachment filename is still visible");
}
const removeBox = app.layout("id:remove-attachment >> nth=0");
const firstPreview = previewBoxes[0];
if (removeBox.x < firstPreview.x || removeBox.y < firstPreview.y
    || removeBox.x + removeBox.width > firstPreview.x + firstPreview.width + 1
    || removeBox.y + removeBox.height > firstPreview.y + firstPreview.height + 1) {
  throw new Error("image remove button is outside its thumbnail: " + JSON.stringify(removeBox));
}
console.log("PREVIEW boxes: " + JSON.stringify(previewBoxes));
if (__SCREENSHOT__) await app.screenshot(__SCREENSHOT__);
equal(app.value(composer), "");
await app.press("id:remove-attachment >> nth=0");
await app.waitUntil(() => attached() === 1);
await app.press("id:remove-attachment");
await app.waitUntil(() => attached() === 0);
equal(app.value(composer), "");

// Consecutive image paths convert independently and leave no raw path text.
await app.paste(composer, { text: '"' + __PNG__ + '"' });
await app.paste(composer, { text: '"' + __BMP__ + '"' });
await app.waitUntil(() => attached() === 2 && decoded() === 2 && app.value(composer) === "");
await app.press("id:remove-attachment >> nth=0");
await app.waitUntil(() => attached() === 1);
await app.press("id:remove-attachment");
await app.waitUntil(() => attached() === 0);

// An image-only draft can submit without inventing text in the input history.
await app.paste(composer, { files: [__PNG__] });
await app.waitUntil(() => attached() === 1 && decoded() === 1 && app.enabled("id:send-message"));
await app.press("id:send-message");
await app.waitFor("text:__REPLY__1", { timeout: 10000 });
await app.waitUntil(() => attached() === 0 && app.enabled(composer));

// Native insertion owns the text. The onPaste image handler must not insert it twice.
await app.paste(composer, { files: [__BMP__], text: "GUI_MIXED_IMAGE_MARKER" });
await app.waitUntil(() => attached() === 1 && decoded() === 1 && app.enabled("id:send-message"));
equal(app.value(composer), "GUI_MIXED_IMAGE_MARKER");
await app.submit(composer);
await app.waitFor("text:__REPLY__2", { timeout: 10000 });
await app.waitUntil(() => attached() === 0 && app.enabled(composer));

await app.paste(composer, { text: "GUI_PLAIN_TEXT_MARKER" });
equal(app.value(composer), "GUI_PLAIN_TEXT_MARKER");
equal(attached(), 0);
await app.submit(composer);
await app.waitFor("text:__REPLY__3", { timeout: 10000 });
await app.waitUntil(() => app.enabled(composer));

// An HTTP failure restores both image and text, and the same image survives retry.
await app.paste(composer, { files: [__PNG__], text: "__FAIL__" });
await app.waitUntil(() => attached() === 1 && decoded() === 1 && app.enabled("id:send-message"));
await app.submit(composer);
await app.waitUntil(() => app.enabled(composer) && app.value(composer) === "__FAIL__" && attached() === 1,
                    { timeout: 10000 });
equal(app.value(composer), "__FAIL__");
await app.submit(composer);
await app.waitFor("text:__REPLY__5", { timeout: 10000 });
await app.waitUntil(() => attached() === 0 && app.enabled(composer));

// Waiting for streamed reasoning proves that cancellation interrupts an in-flight request.
await app.paste(composer, { files: [__PNG__], text: "__PAUSE__" });
await app.waitUntil(() => attached() === 1 && decoded() === 1 && app.enabled("id:send-message"));
await app.submit(composer);
await app.waitFor("text:__REASONING__", { timeout: 10000 });
// A second image pasted during the request must join the restored old draft.
await app.paste(composer, { files: [__BMP__] });
await app.waitUntil(() => attached() === 1);
await app.press("id:stop-turn");
await app.waitUntil(() => app.enabled(composer) && app.value(composer) === "__PAUSE__" && attached() === 2,
                    { timeout: 10000 });
await app.submit(composer);
await app.waitFor("text:__REPLY__7", { timeout: 10000 });
await app.waitUntil(() => attached() === 0 && app.enabled(composer));
console.log("PASS GUI image-only, mixed BMP, plain text, queued pastes, remove, failure/retry and concurrent cancellation/retry");
'''
    appearance_setup = ""
    if appearance:
        mode = json.dumps(appearance)
        appearance_setup = f"""
await app.press("id:open-settings");
const settings = app.window("settings");
await app.waitFor("id:settings-appearance-" + {mode});
await app.press("id:settings-appearance-" + {mode});
await app.waitUntil(() => app.storage()["desktop.appearance"] === {mode});
await settings.pressClose();
await app.waitUntil(() => !app.window("settings").state()?.visible);
"""
    steps = steps.replace("__APPEARANCE_SETUP__", appearance_setup)
    replacements = {"__PNG__": json.dumps(str(png)), "__BMP__": json.dumps(str(bmp)),
                    "__REPLY__": REPLY_PREFIX, "__FAIL__": FAIL_MARKER, "__PAUSE__": PAUSE_MARKER,
                    "__REASONING__": PAUSE_REASONING, "__SCREENSHOT__": json.dumps(str(screenshot) if screenshot else "")}
    for key, value in replacements.items():
        steps = steps.replace(key, value)
    return steps


def case_files(directory):
    png = directory / "image paste 图.png"
    bmp = directory / "image paste 位图.bmp"
    png.write_bytes(png_fixture())
    bmp.write_bytes(bmp_fixture())
    return png, bmp


def check_case_calls(calls, png, *, target):
    require(len(calls) == 7, f"{target}: expected seven local model requests, got {len(calls)}")
    expected = [([RGBA], None), ([OPAQUE_RGBA if target == "gui" else RGBA], f"{target.upper()}_MIXED_IMAGE_MARKER"),
                ([], f"{target.upper()}_PLAIN_TEXT_MARKER"), ([RGBA], FAIL_MARKER),
                ([RGBA], FAIL_MARKER), ([RGBA], PAUSE_MARKER), ([RGBA, OPAQUE_RGBA], PAUSE_MARKER)]
    proofs = []
    for call, (pixels, marker) in zip(calls, expected):
        require(call["path"] == "/legacy/responses" and call["model"] == "legacy-model"
                and call["credential"] == "legacy", "unexpected model route or credential")
        require(call["body"].get("stream") is True and call["body"].get("store") is False,
                "expected streaming Responses without remote storage")
        require(str(png) not in user_text(call["body"]), "pasted image path leaked into the prompt")
        proofs.append(assert_wire_images(call["body"], pixels, marker))
    require(calls[3].get("deliberate_failure") is True, "failure restoration was not exercised")
    require(proofs[3] == proofs[4], "failed send did not retry the same image")
    require(proofs[5] == proofs[6][:1], "canceled send did not retain its original image")
    require(len(proofs[6]) == 2, "image pasted during the request was lost on cancellation")
    return proofs


def isolated_env(cli):
    helper = runpy.run_path(str(ROOT / "tests/desktop_history.py"))
    env, proof = helper["test_environment"](cli)
    home = Path(env["HOME"])
    for key, path in {"APPDATA": home / "AppData/Roaming",
                      "LOCALAPPDATA": home / "AppData/Local",
                      "XDG_CONFIG_HOME": home / ".config",
                      "XDG_DATA_HOME": home / ".local/share",
                      "XDG_CACHE_HOME": home / ".cache"}.items():
        path.mkdir(parents=True, exist_ok=True)
        env[key] = str(path)
    return env, proof


def watch_windows_icons(root_pid, stopped, proof):
    """Inspect only windows owned by this test process and its descendants."""
    import ctypes
    from ctypes import wintypes
    import time

    pointer = ctypes.c_size_t

    class ProcessEntry(ctypes.Structure):
        _fields_ = [("size", wintypes.DWORD), ("usage", wintypes.DWORD),
                    ("pid", wintypes.DWORD), ("heap", pointer), ("module", wintypes.DWORD),
                    ("threads", wintypes.DWORD), ("parent", wintypes.DWORD),
                    ("priority", wintypes.LONG), ("flags", wintypes.DWORD),
                    ("exe", wintypes.WCHAR * 260)]

    class IconInfo(ctypes.Structure):
        _fields_ = [("is_icon", wintypes.BOOL), ("hotspot_x", wintypes.DWORD),
                    ("hotspot_y", wintypes.DWORD), ("mask", wintypes.HBITMAP),
                    ("color", wintypes.HBITMAP)]

    class Bitmap(ctypes.Structure):
        _fields_ = [("type", wintypes.LONG), ("width", wintypes.LONG),
                    ("height", wintypes.LONG), ("stride", wintypes.LONG),
                    ("planes", wintypes.WORD), ("bits_per_pixel", wintypes.WORD),
                    ("bits", ctypes.c_void_p)]

    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    user = ctypes.WinDLL("user32", use_last_error=True)
    gdi = ctypes.WinDLL("gdi32", use_last_error=True)
    callback_type = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    for function, arguments, result in [
        (kernel.CreateToolhelp32Snapshot, [wintypes.DWORD, wintypes.DWORD], wintypes.HANDLE),
        (kernel.Process32FirstW, [wintypes.HANDLE, ctypes.POINTER(ProcessEntry)], wintypes.BOOL),
        (kernel.Process32NextW, [wintypes.HANDLE, ctypes.POINTER(ProcessEntry)], wintypes.BOOL),
        (kernel.CloseHandle, [wintypes.HANDLE], wintypes.BOOL),
        (user.EnumWindows, [callback_type, wintypes.LPARAM], wintypes.BOOL),
        (user.GetWindowThreadProcessId, [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)], wintypes.DWORD),
        (user.GetClassNameW, [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int], ctypes.c_int),
        (user.SendMessageTimeoutW, [wintypes.HWND, wintypes.UINT, pointer, wintypes.LPARAM,
                                   wintypes.UINT, wintypes.UINT, ctypes.POINTER(pointer)], wintypes.LPARAM),
        (user.GetClassLongPtrW, [wintypes.HWND, ctypes.c_int], pointer),
        (user.GetIconInfo, [wintypes.HICON, ctypes.POINTER(IconInfo)], wintypes.BOOL),
        (gdi.GetObjectW, [wintypes.HANDLE, ctypes.c_int, ctypes.c_void_p], ctypes.c_int),
        (gdi.DeleteObject, [wintypes.HANDLE], wintypes.BOOL),
    ]:
        function.argtypes, function.restype = arguments, result

    def icon_dimensions(handle):
        if not handle:
            return None
        info = IconInfo()
        if not user.GetIconInfo(handle, ctypes.byref(info)):
            return None
        try:
            bitmap = Bitmap()
            if not gdi.GetObjectW(info.color or info.mask, ctypes.sizeof(bitmap), ctypes.byref(bitmap)):
                return None
            return {"width": bitmap.width,
                    "height": bitmap.height if info.color else bitmap.height // 2,
                    "bits_per_pixel": bitmap.bits_per_pixel}
        finally:
            # GetIconInfo copies these bitmaps. The shared HICON belongs to the app.
            for bitmap in (info.color, info.mask):
                if bitmap:
                    gdi.DeleteObject(bitmap)

    def sample():
        snapshot = kernel.CreateToolhelp32Snapshot(0x00000002, 0)
        if snapshot == ctypes.c_void_p(-1).value:
            raise ctypes.WinError(ctypes.get_last_error())
        parents = {}
        try:
            entry = ProcessEntry()
            entry.size = ctypes.sizeof(entry)
            more = kernel.Process32FirstW(snapshot, ctypes.byref(entry))
            while more:
                parents[entry.pid] = entry.parent
                more = kernel.Process32NextW(snapshot, ctypes.byref(entry))
        finally:
            kernel.CloseHandle(snapshot)
        descendants = {root_pid}
        while True:
            expanded = descendants | {pid for pid, parent in parents.items() if parent in descendants}
            if expanded == descendants:
                break
            descendants = expanded
        windows = []

        @callback_type
        def collect(hwnd, _):
            pid = wintypes.DWORD()
            user.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
            if pid.value not in descendants:
                return True
            name = ctypes.create_unicode_buffer(256)
            user.GetClassNameW(hwnd, name, len(name))
            if name.value != "GpuiFast::Window":
                return True
            icons = {}
            for label, kind, class_index in (("small", 0, -34), ("big", 1, -14)):
                handle = pointer()
                user.SendMessageTimeoutW(hwnd, 0x007F, kind, 0, 0x0002, 500, ctypes.byref(handle))
                source = "WM_GETICON"
                if not handle.value:
                    handle.value = user.GetClassLongPtrW(hwnd, class_index)
                    source = "GetClassLongPtrW"
                icons[label] = {"source": source, "dimensions": icon_dimensions(handle.value)}
            windows.append({"pid": pid.value, "hwnd": int(hwnd), "class": name.value, "icons": icons})
            return True

        user.EnumWindows(collect, 0)
        return windows

    proof.update(root_pid=root_pid, scope="owned nsh test process tree", status="waiting")
    try:
        while not stopped.is_set():
            windows = sample()
            proof["windows"] = windows
            for window in windows:
                small = window["icons"]["small"]["dimensions"] or {}
                big = window["icons"]["big"]["dimensions"] or {}
                if ((small.get("width"), small.get("height")) == (32, 32)
                        and (big.get("width"), big.get("height")) == (256, 256)):
                    proof.update(status="passed", matched=window)
                    return
            stopped.wait(0.2)
        proof["status"] = "failed"
    except Exception as error:
        proof.update(status="failed", error=f"{type(error).__name__}: {error}")


def run_gpui_with_icon_probe(helper, nsh, env, script, case, timeout, test_timeout=None):
    if os.name != "nt":
        helper["run_gpui"](nsh, env, script, "real GPUI image paste", case, timeout, test_timeout)
        return
    stopped = threading.Event()
    threads = []
    proof = case["windows_icon"] = {}
    original_popen = subprocess.Popen

    class OwnedProcess(original_popen):
        def __init__(self, *args, **kwargs):
            super().__init__(*args, **kwargs)
            thread = threading.Thread(target=watch_windows_icons, args=(self.pid, stopped, proof), daemon=True)
            threads.append(thread)
            thread.start()

    # Clone this helper's global namespace, leaving subprocess and other drives
    # untouched. The subclass only observes the PID that the helper owns.
    original = helper["run_gpui"]
    scope = {**original.__globals__,
             "subprocess": types.SimpleNamespace(**{**vars(subprocess), "Popen": OwnedProcess})}
    drive = types.FunctionType(original.__code__, scope, original.__name__, original.__defaults__)
    try:
        drive(nsh, env, script, "real GPUI image paste", case, timeout, test_timeout)
    finally:
        stopped.set()
        for thread in threads:
            thread.join(timeout=5)


def run_gui(binary, scratch, evidence, nsh, timeout, appearance=None):
    helper = runpy.run_path(str(ROOT / "tests/desktop_history.py"))
    directory = scratch / "gui"
    directory.mkdir()
    cli = VERIFY["Cli"](binary, directory, [])
    env, environment = isolated_env(cli)
    png, bmp = case_files(directory)
    calls = []
    case = {"name": "gui", "requests": calls, "environment": environment, "steps": []}
    evidence["cases"].append(case)
    with image_responses_server(cli, calls) as endpoint:
        cli.legacy_config(endpoint)
        case["endpoint"] = endpoint
        screenshot = Path(evidence["artifact_directory"]) / "image-paste-composer.png"
        case["composer_screenshot"] = str(screenshot)
        run_gpui_with_icon_probe(helper, nsh, env, gui_steps(png, bmp, screenshot, appearance), case, timeout,
                                 test_timeout=60 if appearance else None)
    case["appearance"] = appearance or "system"
    output = "\n".join(step.get("stdout", "") + step.get("stderr", "") for step in case["steps"])
    require("invalid value for style" not in output,
            "GPUI rejected a style value; inspect the captured runtime log")
    case["gpui_invalid_style_warnings"] = 0
    case["image_proofs"] = check_case_calls(calls, png, target="gui")
    require(png.read_bytes() == png_fixture() and bmp.read_bytes() == bmp_fixture(),
            "pasting altered or removed an original image")
    history = cli.config.parent / "prompt-history.json"
    if history.is_file():
        saved = json.loads(history.read_text(encoding="utf-8"))
        allowed = {"GUI_MIXED_IMAGE_MARKER", "GUI_PLAIN_TEXT_MARKER", FAIL_MARKER, PAUSE_MARKER}
        require(all(item in allowed for item in saved), "image-only paste polluted user prompt history")
    case["status"] = "passed"


def run_tui(binary, scratch, evidence, timeout):
    module = runpy.run_path(str(ROOT / "tests/terminal_status.py"))
    kernel = module["win32_api"]()

    class ScreenTerminal(module["Terminal"]):
        def __init__(self, kernel, cli):
            self.screen = TinyScreen()
            super().__init__(kernel, cli)

        def consume(self, chunk):
            self.screen.feed(chunk)
            super().consume(chunk)

    directory = scratch / "tui"
    directory.mkdir()
    cli = VERIFY["Cli"](binary, directory, [])
    cli.env, environment = isolated_env(cli)
    environment["image_presentation"] = "numbered text tags"
    png, bmp = case_files(directory)
    calls = []
    case = {"name": "tui", "requests": calls, "environment": environment, "screens": []}
    evidence["cases"].append(case)
    terminal = None

    def snapshot(label):
        case["screens"].append({"name": label, "screen": terminal.screen.text()})

    def paste(text):
        terminal.send(b"\x1b[200~" + text.encode("utf-8") + b"\x1b[201~")

    def attachment_present():
        return "[Image #" in terminal.screen.text() and "正在读取图片" not in terminal.screen.text()

    def attach():
        paste('"' + str(png) + '"')
        terminal.wait(attachment_present, "a pasted image attachment, after native path removal", timeout)

    def finish(expected_count, state="done"):
        before = len(terminal.states())
        terminal.send(b"\r")
        terminal.wait(lambda: len(calls) == expected_count and len(terminal.states()) > before
                      and terminal.states()[-1] == state, f"{state} after request {expected_count}", timeout)

    try:
        with image_responses_server(cli, calls) as endpoint:
            cli.legacy_config(endpoint)
            case["endpoint"] = endpoint
            terminal = ScreenTerminal(kernel, cli)
            terminal.wait(lambda: terminal.states() == ["idle"], "initial TUI input", timeout)
            terminal.wait(lambda: "legacy-model" in terminal.screen.text() and "›" in terminal.screen.text(),
                          "the initial composer has rendered before pasting", timeout)
            attach()
            require("[Image #1]" in terminal.screen.text(), "image placeholder lacks its number")
            image_rows = [line for line in terminal.screen.text().splitlines() if "[Image #" in line]
            require(all("粘贴图片.png" not in line and "▀" not in line and "▄" not in line for line in image_rows),
                    "image tags still contain filenames or pixel previews")
            case["image_presentation"] = {"renderer": "numbered text tags", "label": "[Image #1]"}
            snapshot("image attached")
            terminal.send(b"\x7f")
            terminal.wait(lambda: "[Image #" not in terminal.screen.text(), "Backspace removes an image-only draft", timeout)
            require(not calls, "removing an unsent attachment requested a model")
            paste('"' + str(png) + '" "' + str(bmp) + '"')
            terminal.wait(lambda: terminal.screen.text().count("[Image #") == 2
                          and "正在读取图片" not in terminal.screen.text(), "two pasted image paths", timeout)
            require("[Image #1]" in terminal.screen.text() and "[Image #2]" in terminal.screen.text(),
                    "multiple images must have distinct numbered placeholders")
            # The separator between two quoted paths remains ordinary text.
            # Clear that whitespace so Backspace addresses an image-only draft.
            terminal.send(b"\x15")
            terminal.wait(lambda: "输入消息" in terminal.screen.text(), "empty composer after clearing path separators", timeout)
            terminal.send(b"\x7f")
            terminal.wait(lambda: terminal.screen.text().count("[Image #") == 1, "remove second pasted image", timeout)
            terminal.send(b"\x7f")
            terminal.wait(lambda: "[Image #" not in terminal.screen.text(), "remove first pasted image", timeout)
            attach()
            finish(1)
            terminal.wait(lambda: "[Image #" not in terminal.screen.text(), "successful image send clears attachments", timeout)
            snapshot("image-only completed")

            # Typing immediately after path paste must survive async import and
            # removal of only the pasted path span.
            paste('"' + str(png) + '"')
            paste("TUI_MIXED_IMAGE_MARKER")
            terminal.wait(lambda: attachment_present() and "TUI_MIXED_IMAGE_MARKER" in terminal.screen.text(),
                          "image path followed immediately by prompt text", timeout)
            finish(2)

            paste("TUI_PLAIN_TEXT_MARKER")
            terminal.wait(lambda: "TUI_PLAIN_TEXT_MARKER" in terminal.screen.text(), "plain text paste", timeout)
            require("[Image #" not in terminal.screen.text(), "plain text unexpectedly attached an image")
            finish(3)

            paste(FAIL_MARKER)
            terminal.wait(lambda: FAIL_MARKER in terminal.screen.text(), "failure prompt", timeout)
            attach()
            finish(4, "error")
            terminal.wait(attachment_present, "failed send restores its image", timeout)
            snapshot("failure restored")
            finish(5)

            paste(PAUSE_MARKER)
            terminal.wait(lambda: PAUSE_MARKER in terminal.screen.text(), "cancel prompt", timeout)
            attach()
            before = len(terminal.states())
            terminal.send(b"\r")
            terminal.wait(lambda: len(calls) == 6 and cli.reasoning_gate is not None
                          and cli.reasoning_gate.entered.is_set(), "reasoning stream is in flight", timeout)
            paste('"' + str(bmp) + '"')
            terminal.wait(attachment_present, "new draft image while an image request is running", timeout)
            terminal.send(b"\x1b")
            terminal.wait(lambda: len(terminal.states()) > before and terminal.states()[-1] == "idle",
                          "Escape cancels the image turn", timeout)
            terminal.wait(lambda: attachment_present() and terminal.screen.text().count("[Image #") == 2,
                          "canceled send restores its image together with the new draft image", timeout)
            snapshot("cancellation restored")
            finish(7)
            terminal.wait(lambda: "[Image #" not in terminal.screen.text(), "retry clears attachments", timeout)
            snapshot("retry completed")
            case["image_proofs"] = check_case_calls(calls, png, target="tui")
            history = cli.config.parent / "prompt-history.json"
            if history.is_file():
                saved = json.loads(history.read_text(encoding="utf-8"))
                allowed = {"TUI_MIXED_IMAGE_MARKER", "TUI_PLAIN_TEXT_MARKER", FAIL_MARKER, PAUSE_MARKER}
                require(all(item in allowed for item in saved), "image-only paste polluted TUI prompt history")
            require(png.read_bytes() == png_fixture() and bmp.read_bytes() == bmp_fixture(),
                    "pasting altered an original image file")
    finally:
        if terminal is not None:
            try:
                terminal.close()
            finally:
                case["terminal"] = terminal.snapshot()
    require(case["terminal"]["exit_code"] == 0 and not case["terminal"]["forced_exit"],
            "TUI did not exit normally")
    case["status"] = "passed"


def main():
    import argparse
    import shutil
    import sys
    import tempfile

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mode", choices=("all", "gui", "tui"), default="all")
    parser.add_argument("--appearance", choices=("light", "dark"), help="exercise GUI colors in this appearance")
    parser.add_argument("--bin", type=Path, default=ROOT / "target/debug" / ("yoke.exe" if os.name == "nt" else "yoke"))
    parser.add_argument("--nsh", default=shutil.which("nsh"))
    parser.add_argument("--timeout", type=float, default=30, help="TUI transition deadline, in seconds")
    parser.add_argument("--gui-timeout", type=float, default=1200, help="GPUI process/build deadline, in seconds")
    parser.add_argument("--evidence", type=Path)
    args = parser.parse_args()
    path = (args.evidence.expanduser().resolve() if args.evidence else
            Path(tempfile.mkdtemp(prefix="yoke-image-paste-evidence-")) / "evidence.json")
    evidence = {"journey": "image-paste", "status": "failed", "cases": [], "os_clipboard_changed": False,
                "artifact_directory": str(path.parent)}
    scratch = None
    try:
        require(args.bin.is_file(), "build the real CLI before running image paste verification")
        require(args.timeout > 0 and args.gui_timeout > 0, "timeouts must be positive")
        if args.mode in ("all", "gui"):
            require(bool(args.nsh), "the NSH version declared in nsh.json must be installed")
            version = subprocess.run([args.nsh, "--version"], capture_output=True, text=True,
                                     encoding="utf-8", timeout=20,
                                     creationflags=subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0)
            declared = json.loads((ROOT / "nsh.json").read_text(encoding="utf-8"))["nsh"].lstrip("=")
            require(version.returncode == 0 and re.search(r"\b" + re.escape(declared) + r"\b", version.stdout),
                    "the installed NSH CLI does not match nsh.json")
            evidence["nsh_version"] = version.stdout.strip()
        with tempfile.TemporaryDirectory(prefix="yoke-image-paste-") as temporary:
            scratch = Path(temporary)
            evidence["scratch"] = str(scratch)
            if args.mode in ("all", "gui"):
                require(bool(args.nsh), "the NSH version declared in nsh.json must be installed")
                run_gui(args.bin.resolve(), scratch, evidence, args.nsh, args.gui_timeout, args.appearance)
                print("PASS real GPUI image paste and model payload", flush=True)
                icon = evidence["cases"][-1].get("windows_icon")
                if icon:
                    print("Windows application icon: " + icon.get("status", "failed"), flush=True)
            if args.mode in ("all", "tui"):
                require(os.name == "nt", "this native TUI drive requires Windows ConPTY")
                run_tui(args.bin.resolve(), scratch, evidence, args.timeout)
                print("PASS real ConPTY image paste and model payload", flush=True)
            for case in evidence["cases"]:
                icon = case.get("windows_icon")
                if icon:
                    require(icon.get("status") == "passed",
                            "owned GPUI window lacks its 32px/256px application icons")
        evidence["status"] = "passed"
    except Exception as error:
        evidence["error"] = f"{type(error).__name__}: {error}"
    finally:
        evidence["scratch_removed"] = scratch is None or not scratch.exists()
        if not evidence["scratch_removed"]:
            evidence["status"] = "failed"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(evidence, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"Evidence: {path}")
    if evidence["status"] == "passed":
        print("PASS real image-only/mixed/plain paste, removal, failure and cancellation retries")
        return 0
    print("FAIL " + evidence.get("error", "temporary HOME was not removed"), file=sys.stderr)
    return 1


if __name__ == "__main__":
    import sys
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    raise SystemExit(main())