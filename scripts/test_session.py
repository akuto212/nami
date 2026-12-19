"""One explicitly authorized write test on an isolated Jellyfin test account.

Run with --confirm-one-report. Changes playback history and may change resume data.
"""
import json
import os
import queue
import re
import subprocess
import sys
import threading
import time
import urllib.request
from pathlib import Path
from urllib.parse import urlsplit


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def run():
    base = os.environ["JF_URL"].rstrip("/")
    item = os.environ["JF_ITEMS"]
    token = os.environ["JF_TOKEN"]
    url = urlsplit(base)
    if (url.scheme != "https" or not url.hostname or url.username is not None
            or url.query or url.fragment or not re.fullmatch("[a-fA-F0-9]{32}", item)
            or not re.fullmatch("[a-zA-Z0-9._~-]+", token)):
        raise ValueError("expected HTTPS and one unambiguous test item")
    client = urllib.request.build_opener(NoRedirect)

    def api(path, body=None):
        req = urllib.request.Request(base + path, json.dumps(body).encode() if body else None,
                                     headers={"Authorization": f'MediaBrowser Token="{token}"',
                                              "Content-Type": "application/json"})
        with client.open(req, timeout=5) as response:
            if body is None:
                return json.load(response)
            print(path, response.status)

    info = api(f"/Items/{item}/PlaybackInfo")
    source, = info["MediaSources"]
    play_id = info["PlaySessionId"]
    if not play_id or source["Protocol"] != "File" or not source["SupportsDirectPlay"]:
        raise ValueError("unsuitable source")
    common = dict(ItemId=item, MediaSourceId=source["Id"], PlaySessionId=play_id)
    state = dict(common, CanSeek=True, IsPaused=False, IsMuted=False, VolumeLevel=5,
                 PlayMethod="DirectPlay")
    exe = Path(__file__).resolve().parents[1] / "target/release/audio-spike.exe"
    lines = queue.Queue()
    with subprocess.Popen([exe, "--shared"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT, text=True) as player:
        def listen():
            for line in player.stdout:
                lines.put(line)
            lines.put(None)

        def send(command):
            player.stdin.write(command + "\n")
            player.stdin.flush()

        def position(prefix):
            while line := lines.get(timeout=10):
                if line.startswith(prefix) and "current-ao=wasapi " in line:
                    return round(float(re.search(r"time-pos=([\d.]+)", line)[1]) * 10_000_000)
            raise RuntimeError("no WASAPI output")

        threading.Thread(target=listen, daemon=True).start()
        started = False
        ticks = 0
        try:
            position("restart slot=1 ")
            send("play")
            time.sleep(0.5)
            send("status")
            ticks = position("slot=1 received=")
            if ticks <= 0:
                raise RuntimeError("no playback")
            api("/Sessions/Playing", dict(state, PositionTicks=ticks))
            started = True
            time.sleep(2)
            send("status")
            ticks = position("slot=1 received=")
            api("/Sessions/Playing/Progress", dict(state, PositionTicks=ticks))
            sessions = api("/Sessions")
            active = [s for s in sessions
                      if (s.get("NowPlayingItem") or {}).get("Id") == item
                      and (s.get("PlayState") or {}).get("MediaSourceId") == source["Id"]]
            verified = len(active) == 1 and active[0]["PlayState"].get("PlayMethod") == "DirectPlay"
            print("matching sessions", len(active), "DirectPlay", verified,
                  "transcoding info", any(s.get("TranscodingInfo") for s in active))
            if not verified or active[0].get("TranscodingInfo"):
                raise RuntimeError("inconclusive session")
        finally:
            try:
                if player.poll() is None:
                    send("pause\nquit")
                    player.wait(timeout=8)
            finally:
                if started:
                    api("/Sessions/Playing/Stopped", dict(common, PositionTicks=ticks, Failed=False))


if __name__ == "__main__":
    if sys.argv[1:] != ["--confirm-one-report"]:
        raise SystemExit("Requires explicit permission for a test account and --confirm-one-report")
    try:
        run()
    except Exception as exc:
        raise SystemExit(f"session test failed: {type(exc).__name__} {getattr(exc, 'code', '')}") from None
