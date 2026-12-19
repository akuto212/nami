"""Gate 0. Interrupt only the loopback HTTPS fixture, never the machine's network."""
import argparse
import queue
import subprocess
import tempfile
import threading
import time
from pathlib import Path

from test_transport import EXE, TARGET, ITEM, FLAC, Fixture, Server, environment, test_context


def scenario(tmp, ctx, action):
    with Server(("127.0.0.1", 0), Fixture) as server:
        server.socket = ctx.wrap_socket(server.socket, server_side=True)
        server.case, server.calls, server.reads = action, [], []
        server.files = {ITEM: (TARGET / "fixtures/24-192000.flac", 24, 192000),
                        "f" * 32: (FLAC, 16, 44100)}
        online = threading.Event()
        # Leave enough for FFmpeg's initial probe and first audio packets.
        server.interrupt = lambda item, start: item == ITEM and start >= 2**21 and not online.is_set()
        thread = threading.Thread(target=server.serve_forever, args=(0.02,))
        thread.start()
        env = environment(server.server_port, tmp, server.files)
        proc = subprocess.Popen([EXE, "--shared"], env=env, stdin=subprocess.PIPE,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        lines = queue.Queue()

        def listen():
            for line in proc.stdout:
                lines.put(line.strip())
            lines.put(None)

        def send(command):
            proc.stdin.write(command + "\n")
            proc.stdin.flush()

        def expect(text):
            while line := lines.get(timeout=7):
                if line.startswith(text):
                    return line
                if "end-file eof" in line or "rejected" in line or "Error:" in line:
                    raise RuntimeError(f"{action} failed: {line}")
            raise RuntimeError("unexpected exit")

        def status(slot=1):
            send("status")
            line = expect(f"slot={slot} received=")
            return dict(part.split("=", 1) for part in line.split())

        try:
            threading.Thread(target=listen, daemon=True).start()
            expect("restart slot=1 ")
            send("prefetch 2\nplay")
            expect("paused-for-cache=yes")
            paused = status()
            initial = float(paused["time-pos"])
            if not 0 < initial < 2.5 or paused["paused-for-cache"] != "yes":
                raise RuntimeError("expected buffered media before stall")
            # MPV can report starvation while WASAPI still drains the tail.
            # Bound that tail separately, then require a stationary clock.
            time.sleep(.15)
            stopped = float(status()["time-pos"])
            if not -.001 <= stopped - initial <= .1:
                raise RuntimeError(f"unexpected audio tail {initial} to {stopped}")
            time.sleep(0.25)
            stalled = status()
            if (abs(float(stalled["time-pos"]) - stopped) > .005
                    or stalled["paused-for-cache"] != "yes"
                    or stalled["received"] != paused["received"]):
                raise RuntimeError(f"unstable stall {stopped} to {stalled['time-pos']}")
            if action == "resume":
                online.set()
                expect("paused-for-cache=no")
                time.sleep(0.5)
                delta = float(status()["time-pos"]) - stopped
                if not 0.1 < delta < 1:
                    raise RuntimeError("wrong resume position")
                print(f"PASS resume {stopped:.3f}s +{delta:.3f}s")
            elif action == "revoked":
                # The account/token belongs to the test harness. Invalidate
                # it while disconnected, before the next connection attempt.
                server.case = "401"
                before = len(server.reads)
                online.set()
                expect("slot 1: session expired or invalid")
                expect("Error:")
                if not proc.wait(timeout=6) or len(server.reads) != before + 1:
                    raise RuntimeError("session revoked but transport retried")
                print("PASS revoked session, no retry after 401")
                return
            elif action in ("offline", "pause-retry", "next-retry"):
                lost = float(expect("recovering position=").split("=")[1])
                if abs(lost - stopped) > .1:
                    raise RuntimeError(f"checkpoint at {lost}, last position {stopped}")
                if sum(item == ITEM and start >= 2**21 for item, start, _ in server.reads) != 5:
                    raise RuntimeError("unexpected retry count")
                before = sum(item == ITEM for item, _, _ in server.reads)
                if action != "offline":
                    send(action.split("-")[0])
                online.set()
                if action == "offline":
                    expect("restart slot=1 ")
                    time.sleep(.4)
                    resumed = status()
                    if resumed["pause"] != "no" or not .1 < float(resumed["time-pos"]) - stopped < 1:
                        raise RuntimeError("wrong position after reopening")
                else:
                    time.sleep(1.4)
                    if sum(item == ITEM for item, _, _ in server.reads) != before:
                        raise RuntimeError("stale recovery request")
                    if action == "next-retry":
                        expect("restart slot=2 ")
                    else:
                        send("play")
                        expect("restart slot=1 ")
                        if abs(float(status()["time-pos"]) - stopped) > .3:
                            raise RuntimeError("resume lost position")
                print(f"PASS {action} after bounded range retries, checkpoint {lost:.3f}")
            elif action == "pause":
                send("pause")
                expect("pause=yes")
                online.set()
                expect("paused-for-cache=no")
                time.sleep(0.4)
                state = status()
                if state["pause"] != "yes" or abs(float(state["time-pos"]) - stopped) > 0.1:
                    raise RuntimeError("playback restarted after pause")
                print("PASS pause during outage")
            else:
                if action == "next":
                    send("next")
                    expect("restart slot=2 ")
                else:
                    send("stop\nquit")
                    proc.wait(timeout=6)
                count = len([r for r in server.reads if r[0] == ITEM])
                online.set()
                time.sleep(0.6)
                if len([r for r in server.reads if r[0] == ITEM]) != count:
                    raise RuntimeError("stale read after cancellation")
                if action == "next" and status(2)["pause"] != "no":
                    raise RuntimeError("next item not playing")
                print(f"PASS cancel on {action}")
        finally:
            online.set()
            try:
                if proc.poll() is None:
                    send("quit")
                    proc.wait(timeout=7)
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait()
                server.shutdown()
                thread.join()
        if proc.returncode:
            raise RuntimeError("probe failed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--shared", action="store_true", required=True)
    parser.parse_args()
    with tempfile.TemporaryDirectory(dir=TARGET) as folder:
        root = Path(folder)
        tls = test_context(root)
        for action in ("resume", "pause", "next", "stop", "offline", "pause-retry", "next-retry", "revoked"):
            scenario(root, tls, action)
