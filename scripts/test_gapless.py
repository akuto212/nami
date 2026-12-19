"""Explicit process-only WASAPI loopback test of the two synthetic FLAC tracks."""
import argparse
import queue
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

from test_transport import EXE, TARGET, Fixture, Server, environment, test_context

sys.path.insert(0, str(TARGET / "analysis"))
import numpy as np

RATE = 48000
MID = 15 * RATE
FILES = [TARGET / "fixtures" / f"gapless-{x}.flac" for x in "ab"]


def reference():
    pcm = subprocess.check_output([
        "ffmpeg", "-v", "error", "-i", FILES[0], "-i", FILES[1],
        "-filter_complex", "[0:a][1:a]concat=n=2:v=0:a=1,aresample=48000",
        "-f", "f32le", "-"])
    return np.frombuffer(pcm, "<f4").reshape((2 * MID, 2)).astype(float)


def locate(ref, samples, start):
    # Normalized sliding dot product, constrained to plausible offsets.
    window = ref[start:start + 19200]
    low = start - 2 * RATE
    search = samples[low:start + 2 * RATE + len(window)]
    size = 1 << (len(search) + len(window) - 1).bit_length()
    product = np.fft.rfft(search, size) * np.fft.rfft(window, size).conj()
    dot = np.fft.irfft(product, size)[:len(search) - len(window) + 1]
    energy = np.concatenate(([0.], np.cumsum(search * search)))
    norm = np.sqrt((energy[len(window):] - energy[:-len(window)]) * (window @ window))
    scores = dot / np.maximum(norm, 1e-20)
    peak = int(np.argmax(scores))
    score = scores[peak]
    scores[max(0, peak-2):peak+3] = 0
    if not (score > .9 and scores.max() < .5):
        raise ValueError(f"unreliable reference match {score:.5f}")
    return low + peak - start, score


def measure(ref, samples):
    if len(samples) < 29 * RATE or not np.isfinite(samples).all():
        raise ValueError("short or invalid capture")
    before, a = locate(ref, samples, MID - 24000)
    after, b = locate(ref, samples, MID + 4800)
    # Use one offset and gain across the join. Include overlapping and
    # centre-aligned windows so that replacing audio without a shift fails too.
    x = ref[MID-4800:MID+4800]
    y = samples[MID+before-4800:MID+before+4800]
    gain = (x @ y) / (x @ x)
    if gain <= 0:
        raise ValueError("invalid level")
    y = y / gain
    def energy(values):
        return np.convolve(values ** 2, np.ones(96), mode="valid")
    residual = np.sqrt(energy(y-x) / energy(x))
    return after - before, min(a, b), residual.max(), gain


def validate(result):
    delta, _, error, _ = result
    if delta or not error < .35:
        raise ValueError("shift or local waveform mismatch at join")


def controls(ref):
    for x in ref.T:
        validate(measure(x, x * .01))
        for change in (-1, 1, 480):
            test = np.r_[x[:MID], np.zeros(max(change, 0)), x[MID-min(change, 0):]]
            if measure(x, test)[0] != change:
                raise RuntimeError("incorrect offset")
        for replacement in (0., x[MID-96:MID]):
            test = x.copy()
            test[MID:MID+96] = replacement
            try:
                validate(measure(x, test))
            except ValueError:
                continue
            raise RuntimeError("missed replacement")
    print("PASS controls on both channels: intact, -1/+1/+480, silence, duplication")


def run(env, reads, pair):
    with subprocess.Popen([EXE, "--shared"], env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True) as player:
        lines = queue.Queue()

        def listen():
            for line in player.stdout:
                lines.put(line.strip())
            lines.put(None)

        threading.Thread(target=listen, daemon=True).start()
        helper = None
        try:
            def expect(prefix):
                while True:
                    line = lines.get(timeout=36)
                    if line and line.startswith(prefix):
                        return line
                    if not line or line.startswith(("end-file", "restart ", "Error:", "slot ")):
                        raise RuntimeError(f"expected {prefix}, got {line}")

            expect("wasapi-accepted=shared")
            first = expect("restart slot=1 ")
            if "pause=yes" not in first or "audio-out-params/samplerate=48000" not in first:
                raise RuntimeError("unexpected startup state or output rate")
            helper = subprocess.Popen([TARGET / "loopback.exe", str(player.pid)],
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            if helper.stderr.readline().strip() != b"ready":
                raise RuntimeError("process loopback activation failed")
            player.stdin.write("prefetch 2\nplay\n" if pair else "play\n")
            player.stdin.flush()
            expect("end-file eof")
            if pair:
                expect("restart slot=2 ")
                expect("end-file eof")
                if not any(item == f"{2:032x}" for item, _, _ in reads):
                    raise RuntimeError("missing B")
        finally:
            if player.poll() is None:
                player.stdin.write("quit\n")
                player.stdin.flush()
                try:
                    player.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    player.kill()
                    raise
            if helper:
                pcm, err = helper.communicate(timeout=6)
                if helper.returncode:
                    raise RuntimeError(err.decode())
        if player.returncode:
            raise RuntimeError("player failed")
        return np.frombuffer(pcm, "<f4").reshape((-1, 2)).astype(float)


def capture(pair):
    with tempfile.TemporaryDirectory(dir=TARGET) as folder, Server(("127.0.0.1", 0), Fixture) as server:
        tmp = Path(folder)
        server.socket = test_context(tmp).wrap_socket(server.socket, server_side=True)
        server.case, server.calls, server.reads = "device", [], []
        files = FILES
        if not pair:
            files = [tmp / "uncut.flac"]
            subprocess.run(["ffmpeg", "-v", "error", "-i", FILES[0], "-i", FILES[1],
                            "-filter_complex", "[0:a][1:a]concat=n=2:v=0:a=1",
                            "-sample_fmt", "s16", files[0]], check=True)
        server.files = {f"{i:032x}": (path, 16, 44100) for i, path in enumerate(files, 1)}
        thread = threading.Thread(target=server.serve_forever, args=(.02,))
        thread.start()
        try:
            return run(environment(server.server_port, tmp, server.files), server.reads, pair)
        finally:
            server.shutdown()
            thread.join()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--loopback", action="store_true")
    args = parser.parse_args()
    ref = reference()
    controls(ref)
    if args.loopback:
        # Compare against a single continuous FLAC through the same resampler.
        # Independently check both runs against the original for timing.
        uncut = capture(False)
        offsets = []
        for x, y in zip(ref.T, uncut.T):
            base = measure(x, y)
            print("Uncut vs software resampler", base)
            if base[0]:
                raise ValueError("unstable reference")
            offsets.append(locate(x, y, MID - 24000)[0])
        if offsets[0] != offsets[1]:
            raise ValueError("reference channel misalignment")
        aligned = np.roll(uncut, -offsets[0], axis=0)
        data = capture(True)
        for x, y in zip(ref.T, data.T):
            source = measure(x, y)
            print("Pair vs software resampler", source)
            if source[0]:
                raise ValueError("shift vs original")
        results = [measure(x, y) for x, y in zip(aligned.T, data.T)]
        for label, (delta, score, error, gain) in zip("LR", results):
            print(f"{label}: {delta:+d} frames ({1000*delta/RATE:.6f} ms), "
                  f"min_corr={score:.6f}, max_2ms_error={error:.6f}, gain={gain:.8f}")
        for result in results:
            validate(result)
        print("PASS WASAPI Shared process loopback, 48000 Hz stereo")
