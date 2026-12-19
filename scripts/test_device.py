"""Opt-in WASAPI test with quiet synthetic files on a local HTTPS mock. No recording."""
import argparse
import ctypes
import queue
import re
import subprocess
import tempfile
import threading
import time
from pathlib import Path
from statistics import median

from test_transport import EXE, TARGET, Fixture, Server, environment, test_context


def handles(process):
    count = ctypes.c_ulong()
    if not ctypes.windll.kernel32.GetProcessHandleCount(ctypes.c_void_p(int(process._handle)),
                                                       ctypes.byref(count)):
        raise ctypes.WinError()
    return count.value


def exercise(env, mode, stress, reads, resume=None):
    if resume is not None:
        env["JF_RESUME_SECONDS"] = str(resume)
    lines = queue.Queue()
    negotiated = None
    with subprocess.Popen([EXE, mode], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT, text=True) as proc:
        def listen():
            for line in proc.stdout:
                lines.put(line.strip())
            lines.put(None)

        def send(*commands):
            proc.stdin.write("\n".join(commands) + "\n")
            proc.stdin.flush()

        def expect(prefix, new_file=False):
            nonlocal negotiated
            starts = 0
            deadline = time.monotonic() + (20 if prefix == "end-file eof" else 10)
            while True:
                try:
                    line = lines.get(timeout=max(0, deadline - time.monotonic()))
                except queue.Empty:
                    raise RuntimeError(f"timeout awaiting {prefix}") from None
                if line is None:
                    if prefix is None:
                        return
                    raise RuntimeError(f"exited before {prefix}")
                if line == "start-file":
                    starts += 1
                    if starts > int(new_file):
                        raise RuntimeError(f"unexpected start-file awaiting {prefix}")
                if line.startswith("wasapi-accepted="):
                    negotiated = line.split("=")[1]
                    if negotiated != mode.removeprefix("--"):
                        raise RuntimeError(f"unexpected WASAPI mode: {negotiated}")
                if ("rejected" in line or "invalid command" in line or "Error:" in line
                        or re.match(r"slot \d+:", line)):
                    raise RuntimeError(line)
                if prefix is not None and line.startswith(prefix):
                    if starts != int(new_file):
                        raise RuntimeError(f"missing start-file before {prefix}")
                    return line
                if line.startswith(("restart ", "end-file eof")):
                    raise RuntimeError(f"unexpected {line.split()[0]} awaiting {prefix}")

        def restart(slot, show=False, seek=None):
            if seek is not None:
                send(f"seek {seek}")
            line = expect(f"restart slot={slot} ", new_file=seek is None)
            info = dict(re.findall(r"([a-z/-]+)=([^ ]+)", line))
            if info["current-ao"] != "wasapi":
                raise RuntimeError("no WASAPI output")
            if negotiated is None:
                raise RuntimeError("missing WASAPI format negotiation")
            if seek is not None:
                desired = float(info["duration"]) * seek / 100
                if not abs(float(info["time-pos"]) - desired) <= 0.25 or info["pause"] != "yes":
                    raise RuntimeError(f"bad paused seek to {seek}% on slot {slot}")
            if show:
                print("slot", slot, "in", info["audio-params/samplerate"],
                      "out", info["audio-out-params/samplerate"], info["audio-out-params/format"])
            return info

        def stress_test():
            counts = []
            for batch in range(5):  # First batch warms up WASAPI and the HTTP pool.
                for n in range(10):
                    send("prefetch 3", "prefetch 2", "next")
                    restart(2)
                    restart(2, seek=10 + 3*n)
                    send("play", "pause", "prev")
                    restart(1)
                    restart(1, seek=80 - 4*n)
                    send("mute", "unmute")
                send("clear", "status")
                status = expect("slot=1 received=")
                if " pause=yes " not in status or " mute=no " not in status:
                    raise RuntimeError("unexpected state after batch")
                samples = []
                for _ in range(5):
                    time.sleep(0.1)
                    samples.append(handles(proc))
                print("batch", batch + 1, "handles", samples)
                if batch:
                    counts.append(median(samples))
            if min(counts[2:]) > max(counts[:2]):
                raise RuntimeError(f"sustained handle growth after warmup: {counts}")
            print("PASS 5 x 100 commands, 100 transitions, handle medians after warmup", counts)

        def run():
            first = restart(1, True)
            if first["pause"] != "yes":
                raise RuntimeError("unexpected autoplay")
            if resume is not None:
                if abs(float(first["time-pos"]) - resume) > 0.1:
                    raise RuntimeError("position not restored on pause")
                print("PASS paused restore", resume)
                return

            if stress:
                stress_test()

            for idx, slot in enumerate((1, 2, 8, 1)):
                if idx:
                    send(f"load {slot}")
                    restart(slot, True)
                if idx < 2:
                    for percent in (10, 50, 90):
                        restart(slot, seek=percent)
            print("PASS 44.1 / 96 / 48 / 44.1 and paused seeks")
            send("load 3")
            restart(3, True)
            send("play")
            time.sleep(0.7)
            send("pause", "load 6")
            restart(6, True)
            send("load 7")
            odd = restart(7, True)
            if odd["audio-params/samplerate"] != "12345":
                raise RuntimeError("unexpected source rate")
            print("WASAPI", negotiated, "accepted 12345 Hz" if odd["audio-out-params/samplerate"] == "12345"
                  else "rate conversion visible")
            send("load 4")
            restart(4, True)
            offset = len(reads)
            send("prefetch 5", "play")
            deadline = time.monotonic() + 12
            while not any(item == f"{5:032x}" and start == 0 for item, start, _ in reads[offset:]):
                if time.monotonic() >= deadline:
                    raise RuntimeError("missing Range request for B")
                time.sleep(0.01)
            # A status response *after* B's request rules out a read triggered by EOF.
            send("status")
            if " pause=no " not in expect("slot=4 received="):
                raise RuntimeError("A was not playing during prefetch")
            expect("end-file eof")
            restart(5, True)
            time.sleep(0.7)
            send("status")
            if " pause=no " not in expect("slot=5 received="):
                raise RuntimeError("B did not continue")
            print("PASS Range prefetch and automatic A to B (gap length not measured)")
            send("pause", "load 4")
            restart(4)
            send("enqueue 1", "enqueue 5", "move 2 1")
            restart(4, seek=92)
            send("play")
            expect("end-file eof")
            restart(5)
            send("pause", "repeat one")
            restart(5, seek=92)
            send("play")
            expect("end-file eof")
            restart(5)
            send("pause", "repeat off", "next")
            restart(1)
            send("status")
            expect("slot=1 received=")
            line = expect("controller=Paused ")
            if "input=44100" not in line or "output=" + first["audio-out-params/samplerate"] not in line:
                raise RuntimeError("incorrect quality snapshot")
            print("PASS reordered prefetch, repeat one, explicit next and output snapshot")
            send("pause", "load 1")
            restart(1)
            final = restart(1, seek=10)
            return float(final["time-pos"])

        threading.Thread(target=listen, daemon=True).start()
        try:
            position = run()
        finally:
            if proc.poll() is None:
                send("quit")
                try:
                    proc.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    raise
        if proc.returncode:
            raise RuntimeError(f"probe returned {proc.returncode}")
        expect("slot=1 received=")  # quit prints a final snapshot.
        expect(None)
        print("PASS shutdown")
        return position


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--shared", action="store_true")
    group.add_argument("--exclusive", action="store_true")
    parser.add_argument("--stress", action="store_true")
    args = parser.parse_args()
    mode = "--shared" if args.shared else "--exclusive"
    with tempfile.TemporaryDirectory(dir=TARGET) as folder, Server(("127.0.0.1", 0), Fixture) as server:
        tmp = Path(folder)
        server.socket = test_context(tmp).wrap_socket(server.socket, server_side=True)
        server.case, server.calls, server.reads = "device", [], []
        server.files = {f"{i:032x}": (TARGET / "fixtures" / (name + ".flac"), bits, rate)
                        for i, (name, bits, rate) in enumerate([
                            ("16-44100", 16, 44100), ("24-96000", 24, 96000),
                            ("24-192000", 24, 192000), ("gapless-a", 16, 44100),
                            ("gapless-b", 16, 44100), ("24-88200", 24, 88200),
                            ("16-12345", 16, 12345), ("24-48000", 24, 48000)], 1)}
        thread = threading.Thread(target=server.serve_forever, args=(0.02,))
        thread.start()
        try:
            env = environment(server.server_port, tmp, server.files)
            position = exercise(env, mode, args.stress, server.reads)
            exercise(env, mode, False, server.reads, position)
        finally:
            server.shutdown()
            thread.join()
