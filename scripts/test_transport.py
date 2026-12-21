"""Loopback HTTPS tests. Run after make-fixtures.ps1 and cargo build --release.

python scripts/test_transport.py [--decode]   # optional libmpv test uses ao=null
"""
import argparse
import hashlib
import json
import os
import re
import secrets
import shutil
import ssl
import subprocess
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

TARGET = Path(__file__).resolve().parents[1] / "target"
EXE = TARGET / "release/nami-probe.exe"
FLAC = TARGET / "fixtures/16-44100.flac"
ITEM = "0123456789abcdef0123456789abcdef"
PREFIX = "/music/jellyfin"
TOKEN = secrets.token_hex(16)


def test_context(tmp):
    git = shutil.which("git")
    if not git:
        raise SystemExit("Git for Windows is required")
    openssl = Path(git).resolve().parents[1] / "usr/bin/openssl.exe"
    req = [openssl, "req", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
           "-days", "1", "-noenc", "-batch", "-x509"]
    for name, options in [
        ("root", ["-addext", "basicConstraints=critical,CA:TRUE",
                  "-addext", "keyUsage=critical,keyCertSign"]),
        ("localhost", ["-CA", "root.pem", "-CAkey", "root.key",
                       "-addext", "basicConstraints=critical,CA:FALSE",
                       "-addext", "subjectAltName=IP:127.0.0.1,DNS:localhost"]),
    ]:
        subprocess.run([*req, "-subj", "/CN=" + name, "-keyout", name + ".key",
                        "-out", name + ".pem", *options], cwd=tmp, capture_output=True, check=True)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(tmp / "localhost.pem", tmp / "localhost.key")
    return ctx


class Server(ThreadingHTTPServer):
    def handle_error(self, request, client_address):
        self.calls.append("request handler error")


class Fixture(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass  # The default logger includes the request target.

    def send_error(self, *args):
        self.server.calls.append("unexpected method or malformed request")
        self.reply(400)

    def reply(self, status, body=b"", headers=None):
        self.send_response(status)
        # The client rejects these headers before reading the response body.
        # Close the negative fixture after its reply instead of trying to
        # read another HTTP request on a connection Windows may have reset.
        if self.server.case in ("200", "wrong-range", "401", "403", "decode-403", "redirect"):
            self.send_header("Connection", "close")
        self.send_header("Content-Length", str(len(body)))
        for key, value in (headers or {}).items():
            self.send_header(key, value)
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        server = self.server
        if self.headers.get_all("Authorization") != [f'MediaBrowser Token="{TOKEN}"']:
            server.calls.append("invalid auth")
            return self.reply(401)
        fields = self.path.split("/")
        item = fields[4] if len(fields) > 4 else ""
        if item not in server.files:
            return self.send_error(404)
        path, bits, rate = server.files[item]
        if self.path == f"{PREFIX}/Items/{item}/PlaybackInfo":
            server.calls.append("info")
            source = {"Id": "Orig", "Protocol": "File", "Size": path.stat().st_size,
                      "SupportsDirectPlay": True, "IsInfiniteStream": False,
                      "IsRemote": False, "RequiresOpening": False,
                      "MediaStreams": [{"Type": "Audio", "Codec": getattr(server, "codec", "flac"), "BitDepth": bits,
                                        "SampleRate": rate, "Channels": 2}]}
            return self.reply(200, json.dumps({"MediaSources": [source]}).encode(),
                              {"Content-Type": "application/json"})

        match = re.fullmatch(r"bytes=([0-9]+)-([0-9]+)", self.headers.get("Range", ""))
        if (self.path != f"{PREFIX}/Audio/{item}/stream?static=true&mediaSourceId=Orig"
                or not match or self.headers.get("Accept-Encoding") != "identity"):
            server.calls.append("unexpected request")
            return self.reply(400)
        start, end = map(int, match.groups())
        size = path.stat().st_size
        if not 0 <= start <= end < size:
            server.calls.append("invalid range")
            return self.reply(416)
        server.calls.append((start, end))
        if hasattr(server, "reads"):
            server.reads.append((item, start, end))
        if hasattr(server, "interrupt") and server.interrupt(item, start):
            return self.reply(503)
        if server.case == "redirect":
            return self.reply(302, headers={"Location": "/must-not-follow"})
        if server.case in ("401", "403", "decode-403"):
            return self.reply(int(server.case[-3:]))
        if server.case == "disconnected" and len(server.calls) == 3:
            self.close_connection = True
            return
        if server.case == "trickle":
            # Individual reads complete inside the deadline, the whole body cannot.
            self.send_response(206)
            self.send_header("Content-Length", str(end - start + 1))
            self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
            self.end_headers()
            for _ in range(10):
                try:
                    self.wfile.write(b"x")
                except OSError:
                    return
                time.sleep(1)
            self.close_connection = True
            return
        if server.case == "drop" and len(server.calls) == 3:
            self.send_response(206)
            self.send_header("Content-Length", str(end - start + 1))
            self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
            self.end_headers()
            self.close_connection = True
            return
        with path.open("rb") as audio:
            audio.seek(start)
            body = audio.read(end - start + 1)
        if server.case == "wrong-range":
            start += 1
            end += 1
        self.reply(200 if server.case == "200" else 206, body, {
            "Content-Type": "application/octet-stream" if hasattr(server, "codec") else "audio/flac",
            "Content-Range": f"bytes {start}-{end}/{size}"})


def environment(port, tmp, ids):
    env = {k: v for k, v in os.environ.items() if not k.upper().startswith("JF_")
           and not k.upper().endswith("_PROXY") and k.upper() != "SSLKEYLOGFILE"}
    env.update(JF_URL=f"https://127.0.0.1:{port}{PREFIX}", JF_TOKEN=TOKEN,
               JF_ITEMS=",".join(ids), JF_CA_PEM=str(tmp / "root.pem"), NO_PROXY="*")
    return env


def check(tmp, ctx, case, error=None):
    with Server(("127.0.0.1", 0), Fixture) as server:
        server.socket = ctx.wrap_socket(server.socket, server_side=True)
        server.case, server.calls = case, []
        server.files = {ITEM: (FLAC, 16, 44100)}
        env = environment(server.server_port, tmp, server.files)
        if case == "untrusted":
            del env["JF_CA_PEM"]
        thread = threading.Thread(target=server.serve_forever, args=(0.02,))
        thread.start()
        try:
            flag = "--check-decode" if case in ("decode", "drop", "disconnected", "decode-403") else "--check-stream"
            result = subprocess.run([EXE, flag], env=env, stdin=subprocess.DEVNULL,
                                    capture_output=True, timeout=8 if case == "trickle" else 30)
        finally:
            server.shutdown()
            thread.join()

    output = (result.stdout + result.stderr).lower()
    if any(secret in output for secret in (TOKEN.encode(), b"authorization", b"mediabrowser",
                                           b"https://", b"127.0.0.1", b"-----begin ")):
        raise SystemExit(f"{case}: sensitive output")
    if (result.returncode != 0) != bool(error) or (error and error.lower() not in output):
        raise SystemExit(f"{case}: unexpected exit or diagnostic ({result.returncode})")
    offsets = [FLAC.stat().st_size * p // 100 for p in (10, 50, 90)]
    calls = ["info"] + [(n, n + 4095) for n in offsets]
    if case == "untrusted":
        calls = []
    elif error:
        calls = calls[:2]  # One metadata request and just the first failing range.
    if case == "decode-403":
        if server.calls != ["info", (0, 524287)]:
            raise SystemExit("forbidden stream was retried")
    elif case in ("decode", "drop", "disconnected"):
        if (server.calls[:1] != ["info"] or len(server.calls) < 2
                or not all(isinstance(r, tuple) for r in server.calls[1:])):
            raise SystemExit("decode: expected authenticated range reads")
        if sum(b - a + 1 for a, b in server.calls[1:]) >= FLAC.stat().st_size:
            raise SystemExit("decode: test should not retrieve the complete track")
        if case in ("drop", "disconnected") and (server.calls[2] != server.calls[3] or b"retrying" not in output):
            raise SystemExit("drop: exact retry missing")
    elif server.calls != calls:
        raise SystemExit(f"{case}: unexpected HTTP requests")
    if case == "stream":
        with FLAC.open("rb") as audio:
            for offset in offsets:
                audio.seek(offset)
                if hashlib.sha256(audio.read(4096)).hexdigest().encode() not in result.stdout.lower():
                    raise SystemExit("stream: wrong block digest")
    print(f"PASS {case}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--decode", action="store_true")
    args = parser.parse_args()
    if not EXE.is_file() or not FLAC.is_file():
        raise SystemExit("Build release and run scripts/make-fixtures.ps1 first")
    with tempfile.TemporaryDirectory(dir=TARGET) as folder:
        tmp = Path(folder)
        ctx = test_context(tmp)
        check(tmp, ctx, "stream")
        check(tmp, ctx, "untrusted", b"HTTPS connection failed")
        check(tmp, ctx, "redirect", b"redirect refused")
        check(tmp, ctx, "200", b"expected unencoded HTTP 206")
        check(tmp, ctx, "wrong-range", b"Content-Range does not match")
        check(tmp, ctx, "trickle", b"stream interrupted")
        check(tmp, ctx, "401", b"session expired or invalid")
        check(tmp, ctx, "403", b"access denied")
        if args.decode:
            check(tmp, ctx, "decode")
            check(tmp, ctx, "drop")
            check(tmp, ctx, "disconnected")
            check(tmp, ctx, "decode-403", b"access denied")
