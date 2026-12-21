"""Offline libmpv comparison. Only synthetic files and the PCM file output, no device."""
import argparse
import ctypes as c
from pathlib import Path
import random
import subprocess
import tempfile
import time

from package_windows import ROOT, MPV, verified

CASES = (
    ("cd.flac", "flac", 44100, 16),
    ("48.flac", "flac", 48000, 24),
    ("88.flac", "flac", 88200, 24),
    ("96.flac", "flac", 96000, 24),
    ("192.flac", "flac", 192000, 24),
    ("lossless.m4a", "alac", 96000, 24),
    ("16.wav", "pcm_s16le", 44100, 16),
    ("24.wav", "pcm_s24le", 192000, 24),
    ("lossy.mp3", "libmp3lame", 44100, 0),
    ("lossy.m4a", "aac", 48000, 0),
    ("lossy.opus", "libopus", 48000, 0),
    ("lossy.ogg", "libvorbis", 44100, 0),
)


def render(lib, source, output):
    def bind(name, result, *args):
        f = getattr(lib, "mpv_" + name)
        f.restype, f.argtypes = result, args
        return f

    ptr, string = c.c_void_p, c.c_char_p
    ctx = bind("create", ptr)()
    if not ctx:
        raise RuntimeError("mpv_create failed")
    try:
        set_option = bind("set_option_string", c.c_int, ptr, string, string)
        for k, v in (("config", "no"), ("ao", "pcm"), ("ao-pcm-file", str(output)),
                     ("audio-fallback-to-null", "no"), ("vid", "no"), ("vo", "null"),
                     ("replaygain", "no"), ("volume", "100"), ("audio-display", "no")):
            if set_option(ctx, k.encode(), v.encode()) < 0:
                raise RuntimeError("unsupported " + k)
        if bind("initialize", c.c_int, ptr)(ctx) < 0:
            raise RuntimeError("mpv_initialize failed")
        command = bind("command", c.c_int, ptr, c.POINTER(string))
        if command(ctx, (string * 3)(b"loadfile", str(source).encode(), None)) < 0:
            raise RuntimeError("loadfile failed")
        # First field of mpv_event is the event id. Verify the actual PCM after close.
        wait = bind("wait_event", c.POINTER(c.c_int), ptr, c.c_double)
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            event = wait(ctx, 1)[0]
            if event == 7:  # MPV_EVENT_END_FILE
                return
            if event == 1:  # MPV_EVENT_SHUTDOWN
                break
        raise RuntimeError("missing end of file")
    finally:
        bind("terminate_destroy", None, ptr)(ctx)


def decode(file, rate, frames=None):
    params = subprocess.check_output(["ffprobe", "-v", "error", "-select_streams", "a:0",
        "-show_entries", "stream=sample_rate,channels", "-of", "csv=p=0", file]).strip()
    if params != f"{rate},2".encode():
        raise ValueError(f"unexpected rate or channels in {file.name}")
    command = ["ffmpeg", "-v", "error", "-i", file]
    if frames is not None:
        # FFmpeg can decode padding in the last AAC frame past the MP4 duration.
        command.extend(["-af", f"atrim=end_sample={frames}"])
    return subprocess.check_output([*command, "-f", "f32le", "-"])


def check(https, seconds):
    path = verified(ROOT/"target/native-audio/libmpv-2.dll", MPV)
    lib = c.CDLL(str(path), winmode=0x800)  # LOAD_LIBRARY_SEARCH_SYSTEM32
    seek_failures = []
    with tempfile.TemporaryDirectory(dir=ROOT/"target") as tmp:
        root = Path(tmp)
        for name, codec, rate, bits in CASES:
            source, output = root/name, root/(name+".out.wav")
            # Exercise all significant bits, with different content on L and R.
            sample = "s16le" if bits == 16 else "s24le"
            raw = random.Random(rate).randbytes(seconds * rate * 2 * (2 if bits == 16 else 3))
            cmd = ["ffmpeg", "-v", "error", "-f", sample, "-ar", str(rate), "-ac", "2", "-i", "-"]
            subprocess.run([*cmd, "-c:a", codec, source], input=raw, check=True)
            render(lib, source, output)
            pcm = decode(output, rate)
            if bits:
                # All 16/24-bit integers can be represented exactly as float32 PCM.
                reference = subprocess.check_output([*cmd, "-f", "f32le", "-"], input=raw)
            else:
                reference = decode(source, rate, seconds * rate if codec == "aac" else None)
            if len(pcm) != seconds * rate * 8 or pcm != reference:
                raise RuntimeError("PCM length or sample mismatch for " + name)
            result = "PCM identical"
            if https and not check_https(source, rate, bits, codec):
                seek_failures.append(name)
                result += " SEEK FAILED"
            print(name, len(pcm)//8, result, flush=True)
    if seek_failures:
        raise SystemExit("Failed Range/seek: " + ", ".join(seek_failures))


def check_https(source, rate, bits, codec):
    import threading
    from test_transport import EXE, Fixture, ITEM, Server, environment, test_context
    with tempfile.TemporaryDirectory(dir=ROOT/"target") as tmp, Server(("127.0.0.1", 0), Fixture) as server:
        server.socket = test_context(Path(tmp)).wrap_socket(server.socket, server_side=True)
        server.case, server.calls = "decode", []
        server.files = {ITEM: (source, bits, rate)}
        server.codec = {"libmp3lame": "mp3", "libopus": "opus", "libvorbis": "vorbis"}.get(codec, codec)
        thread = threading.Thread(target=server.serve_forever, args=(.02,))
        thread.start()
        try:
            result = subprocess.run([EXE, "--check-decode"], stdin=subprocess.DEVNULL,
                                    capture_output=True, timeout=30,
                                    env=environment(server.server_port, Path(tmp), server.files))
        finally:
            server.shutdown()
            thread.join()
        return (result.returncode == 0 and server.calls[:1] == ["info"] and len(server.calls) >= 2
                and all(isinstance(call, tuple) for call in server.calls[1:]))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--https", action="store_true", help="Test authenticated Range and seeks on loopback")
    parser.add_argument("--seconds", type=int, choices=[2, 12], default=12)
    args = parser.parse_args()
    check(args.https, args.seconds)
