"""Opt-in temporary Jellyfin 12.4 on loopback. Never accepts an external server."""
import argparse
import hashlib
import http.client
import json
import os
import secrets
import shutil
import socket
import sqlite3
import ssl
import subprocess
import tempfile
import time
import zipfile
from contextlib import contextmanager
from pathlib import Path
from urllib.parse import urlencode
from xml.sax.saxutils import escape

from test_transport import TARGET, test_context

ARCHIVE = TARGET / "reference/jellyfin.zip"
DIGEST = "d62b5b30390213680fd1fae5484082ae27b2a778cfd40a473ad7b1e4147d75a6"
HOST = "127.0.0.1"


def port():
    with socket.socket() as sock:
        sock.bind((HOST, 0))
        return sock.getsockname()[1]


class LocalServer:
    def __init__(self, tmp):
        self.tmp = tmp
        self.http = port()
        self.https = port()
        while self.https == self.http:
            self.https = port()
        self.password = secrets.token_urlsafe(24)
        self.token = None
        test_context(tmp)
        openssl = Path(shutil.which("git")).resolve().parents[1] / "usr/bin/openssl.exe"
        subprocess.run([openssl, "pkcs12", "-export", "-out", "server.pfx", "-inkey",
                        "localhost.key", "-in", "localhost.pem", "-passout", "pass:"],
                       cwd=tmp, capture_output=True, check=True)
        self.tls = ssl.create_default_context(cafile=str(tmp / "root.pem"))
        self.music = tmp / "music"
        self.music.mkdir()
        config = tmp / "config"
        config.mkdir()
        (config / "network.xml").write_text(f"""<NetworkConfiguration>
<EnableHttps>true</EnableHttps><RequireHttps>true</RequireHttps>
<CertificatePath>{escape(str(tmp / 'server.pfx'))}</CertificatePath>
<InternalHttpPort>{self.http}</InternalHttpPort><PublicHttpPort>{self.http}</PublicHttpPort>
<InternalHttpsPort>{self.https}</InternalHttpsPort><PublicHttpsPort>{self.https}</PublicHttpsPort>
<AutoDiscovery>false</AutoDiscovery><EnableUPnP>false</EnableUPnP>
<EnableIPv4>true</EnableIPv4><EnableIPv6>false</EnableIPv6>
<EnableRemoteAccess>false</EnableRemoteAccess>
<LocalNetworkAddresses><string>127.0.0.1</string></LocalNetworkAddresses>
</NetworkConfiguration>""", encoding="utf-8")

    def request(self, method, path, body=None):
        auth = 'MediaBrowser Client="Local fixture",Device="Local",DeviceId="fixture",Version="1"'
        if self.token:
            auth += f',Token="{self.token}"'
        conn = http.client.HTTPSConnection(HOST, self.https, timeout=6, context=self.tls)
        try:
            conn.request(method, path, json.dumps(body) if body is not None else None,
                         {"Content-Type": "application/json", "Authorization": auth})
            res = conn.getresponse()
            data = res.read()
            if res.status not in (200, 204):
                raise RuntimeError(f"{method} {path.split('?')[0]} returned {res.status}")
            return json.loads(data) if data else None
        finally:
            conn.close()

    def initialize(self, proc):
        deadline = time.monotonic() + 40
        while time.monotonic() < deadline and proc.poll() is None:
            try:
                with socket.create_connection((HOST, self.https), .2):
                    break
            except OSError:
                time.sleep(.2)
        else:
            raise RuntimeError("local TLS listener missing")
        listeners = subprocess.check_output(["netstat.exe", "-ano", "-p", "tcp"], text=True,
                                            errors="replace")
        bound = {f[1] for line in listeners.splitlines() if len(f := line.split()) == 5
                 and f[-1] == str(proc.pid) and f[2] == "0.0.0.0:0"}
        if bound != {f"{HOST}:{p}" for p in (self.http, self.https)}:
            raise RuntimeError("unexpected listener configuration")
        while time.monotonic() < deadline:
            try:
                info = self.request("GET", "/System/Info/Public")
                if info.get("Version") == "12.4.0":
                    if self.token and info.get("StartupWizardCompleted"):
                        self.wait_for(3)
                        print("PASS local server restored")
                        return
                    if not self.token and not info.get("StartupWizardCompleted"):
                        break
            except RuntimeError:
                pass
            time.sleep(.25)
        else:
            raise RuntimeError("unexpected startup state")
        self.request("GET", "/Startup/User")
        self.request("POST", "/Startup/User", {"Name": "fixture", "Password": self.password})
        self.request("POST", "/Startup/Complete")
        login = self.request("POST", "/Users/AuthenticateByName",
                             {"Username": "fixture", "Pw": self.password})
        self.token = login["AccessToken"]
        print("PASS local Jellyfin 12.4, loopback listeners, verified TLS and temporary account")

    def add_track(self, n, benchmark=False):
        album = self.music / "Artist" / "Album"
        album.mkdir(parents=True, exist_ok=True)
        path = album / f"{n:02}.flac"
        source = ["-i", TARGET / "fixtures/gapless-a.flac", "-t", "5"]
        if benchmark:
            high = n == 2
            source = ["-stream_loop", "6" if n == 1 else "1", "-i",
                      TARGET / "fixtures" / ("24-96000.flac" if high else "16-44100.flac"),
                      "-t", "1860" if n == 1 else "330", "-sample_fmt", "s32" if high else "s16"]
        subprocess.run(["ffmpeg", "-v", "error", *source,
                        "-c:a", "flac", "-metadata", f"title=Песня {n}",
                        "-metadata", "artist=Исполнитель", "-metadata", "album=Альбом",
                        "-metadata", f"track={n}", path], check=True)
        path.with_suffix(".lrc").write_text("[00:00.50]Начало\n[00:02.00]Строка", encoding="utf-8")
        return path

    def library(self, benchmark=False):
        for n in range(1, 4):
            self.add_track(n, benchmark)
        subprocess.run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i", "color=c=purple:s=320x320",
                        "-frames:v", "1", self.music / "Artist" / "Album" / "cover.jpg"], check=True)
        options = {"EnableRealtimeMonitor": False, "EnableLUFSScan": False,
                   "EnableInternetProviders": False, "TypeOptions": [
                       {"Type": kind, "MetadataFetchers": [], "ImageFetchers": []}
                       for kind in ("Audio", "MusicAlbum", "MusicArtist")]}
        query = urlencode(dict(name="Music", collectionType="music", paths=str(self.music),
                               refreshLibrary="false"))
        self.request("POST", "/Library/VirtualFolders?" + query, {"LibraryOptions": options})
        self.scan()
        self.wait_for(3)

    def scan(self):
        # A concurrent startup scan can finish against the old folder list.
        # Only the admin fixture may start a scan. Wait for a new completed run.
        def task():
            return next(t for t in self.request("GET", "/ScheduledTasks") if t["Key"] == "RefreshLibrary")
        deadline = time.monotonic() + 30
        previous = task()
        while previous["State"] != "Idle":
            if time.monotonic() >= deadline:
                raise RuntimeError("previous library scan did not finish")
            time.sleep(.2)
            previous = task()
        self.request("POST", "/Library/Refresh")
        while time.monotonic() < deadline:
            current = task()
            status = current.get("LastExecutionResult")
            if current["State"] == "Idle" and status and status != previous.get("LastExecutionResult"):
                if status["Status"] != "Completed":
                    raise RuntimeError("fixture scan failed")
                return
            time.sleep(.2)
        raise RuntimeError("fixture scan did not finish")

    def wait_for(self, count):
        for _ in range(100):
            data = self.request("GET", "/Items?recursive=true&includeItemTypes=Audio")
            if len(data["Items"]) == count and all(
                    item.get("ArtistItems") and item.get("AlbumPrimaryImageTag")
                    and item.get("Name", "").startswith("Песня ") for item in data["Items"]):
                return data["Items"]
            time.sleep(.25)
        raise RuntimeError("local library did not reach expected size")


@contextmanager
def local_server():
    with ARCHIVE.open("rb") as file:
        if hashlib.file_digest(file, "sha256").hexdigest() != DIGEST:
            raise RuntimeError("Unexpected Jellyfin 12.4 archive")
    with tempfile.TemporaryDirectory(dir=TARGET) as folder:
        tmp = Path(folder)
        with zipfile.ZipFile(ARCHIVE) as archive:
            archive.extractall(tmp)
        server = LocalServer(tmp)
        exe = tmp / "jellyfin/jellyfin.exe"
        env = {k:v for k,v in os.environ.items() if not k.upper().startswith(("JF_", "JELLYFIN_", "ASPNETCORE_"))}
        env.update(DOTNET_CLI_TELEMETRY_OPTOUT="1", HTTPS_PROXY="http://127.0.0.1:1",
                   HTTP_PROXY="http://127.0.0.1:1", NO_PROXY=HOST)
        args = [exe, "--nowebclient", "--nonetchange", "--datadir", tmp / "data",
                "--cachedir", tmp / "cache", "--configdir", tmp / "config", "--logdir", tmp / "logs",
                "--ffmpeg", exe.parent / "ffmpeg.exe"]
        def start():
            server.proc = subprocess.Popen(args, cwd=exe.parent, env=env, stdin=subprocess.DEVNULL,
                                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                           creationflags=subprocess.CREATE_NO_WINDOW)
            server.initialize(server.proc)
        server.start = start
        try:
            start()
            yield server
        finally:
            proc = getattr(server, "proc", None)
            if proc is not None:
                if proc.poll() is None:
                    if server.token:
                        try:
                            server.request("POST", "/System/Shutdown")
                            proc.wait(timeout=8)
                        except (OSError, RuntimeError, subprocess.TimeoutExpired):
                            pass
                    if proc.poll() is None:
                        proc.terminate()
                        proc.wait(timeout=6)


def seed_scroll_fixture(client):
    # This database is under the private TemporaryDirectory of the test
    # server. Never attach a production catalog or send these IDs to Jellyfin.
    db_path, = (client / "data").glob("*/catalog.sqlite3")
    if client.resolve() not in db_path.resolve().parents:
        raise RuntimeError("unexpected test database")
    db = sqlite3.connect(db_path, timeout=5)
    def catalog_order(a, b):
        return (a.lower() > b.lower()) - (a.lower() < b.lower())
    db.create_collation("catalog_order", catalog_order)
    def tracks():
        for i in range(10000):
            track_id = f"{i:032x}"
            name = f"Тест {i:05d} · " + "Длинное название Long Track Name " * 4
            yield track_id, name, json.dumps({"Id":track_id,"Name":name,"Type":"Audio",
                "RunTimeTicks":2500000000}, ensure_ascii=False)
    try:
        with db:
            db.executemany("INSERT INTO tracks(id,title,artists,album,favorite,payload) VALUES(?,?,'','',0,?)", tracks())
    finally:
        db.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--temporary-server", action="store_true", required=True)
    parser.add_argument("--ui", action="store_true", help="Open the native test window and play quiet synthetic tracks")
    parser.add_argument("--ui-debug", action="store_true", help="Use the debug test build with --ui")
    parser.add_argument("--portable", type=Path, help="Test a local package directory's native runtime with --ui")
    parser.add_argument("--scale", choices=["1", "1.25", "1.5", "2"], default="1")
    args = parser.parse_args()
    if args.portable and (not args.ui or args.ui_debug):
        parser.error("--portable requires --ui in release mode")
    if args.ui:
        # Keep scale and test credentials out of build scripts and compiler inputs.
        build = subprocess.run(["cargo", "test", "--locked", "--profile", "dev" if args.ui_debug else "release", "-p", "audio-spike",
                                "--lib", "--no-run", "--message-format=json-render-diagnostics"],
                               stdout=subprocess.PIPE, check=True, encoding="utf-8")
        executables = [item["executable"] for item in map(json.loads, build.stdout.splitlines())
                       if item.get("executable") and item["target"]["name"] == "audio_spike"]
        (ui_test,) = executables
    with local_server() as server:
        server.library()
        env = {k:v for k,v in os.environ.items() if not k.upper().startswith("JF_")}
        env.update(LOCAL_TEST_PORT=str(server.https), LOCAL_TEST_CA=str(server.tmp / "root.pem"),
                   LOCAL_TEST_PASSWORD=server.password,
                   LOCAL_TEST_DIR=str(server.tmp / "client"), NO_PROXY=HOST)
        client = server.tmp / "client"
        if args.ui:
            if args.portable:
                from test_portable import extract_checked
                app = extract_checked(args.portable, server.tmp / "Проверка сборки")
                ui_test = shutil.copy2(ui_test, app)
                env["PATH"] = str(server.tmp)
            shots = TARGET / ("ui-" + args.scale)
            shots.mkdir(exist_ok=True)
            env.update(LOCAL_UI_SCREENSHOTS=str(shots), SLINT_SCALE_FACTOR=args.scale)
            for attempt in range(3):
                if attempt == 1:
                    server.request("POST", "/System/Shutdown")
                    server.proc.wait(timeout=10)
                    env["LOCAL_TEST_OFFLINE"] = "1"
                elif attempt == 2:
                    del env["LOCAL_TEST_OFFLINE"]
                    server.start()
                with subprocess.Popen([ui_test, "gui::tests::window_with_temporary_jellyfin",
                                       "--exact", "--ignored", "--nocapture"], env=env) as test:
                    if attempt == 2:
                        deadline = time.monotonic() + 85
                        while not (client / "seed-request").exists() and test.poll() is None:
                            if time.monotonic() > deadline:
                                raise RuntimeError("UI did not reach scroll test")
                            time.sleep(.1)
                        if test.poll() is None:
                            seed_scroll_fixture(client)
                            (client / "seed-ready").touch()
                    if test.wait(timeout=90):
                        raise RuntimeError("native UI integration failed")
                if attempt == 0:
                    likes = sum(bool(t.get("UserData", {}).get("IsFavorite")) for t in server.wait_for(3))
                    db_path, = (client / "data").glob("*/catalog.sqlite3")
                    db = sqlite3.connect(db_path.as_uri() + "?mode=ro", uri=True)
                    cached = db.execute("SELECT count(*) FROM tracks WHERE favorite=1").fetchone()[0]
                    db.close()
                    print(f"Favorite count at shutdown: server={likes}, cache={cached}")
                    if likes != 1 or cached != 1:
                        raise RuntimeError("favorite lost during playback")
            if any((client / "data").iterdir()) or any((client / "cache").iterdir()):
                raise RuntimeError("account data survived logout")
            print("PASS login, offline catalog, reconnect, SMTC, logout and process shutdown")
            raise SystemExit(0)
        cmd = ["cargo", "test", "--locked", "-p", "jellyfin-music-core", "--test",
               "local", "--", "--ignored"]
        with subprocess.Popen(cmd, env=env) as test:
            for marker in ("added", "removed"):
                deadline = time.monotonic() + 180
                while not (client / ("request-" + marker)).exists():
                    if test.poll() is not None or time.monotonic() >= deadline:
                        raise RuntimeError("local test did not reach " + marker)
                    time.sleep(.1)
                if marker == "added":
                    extra = server.add_track(4)
                    server.scan()
                    tracks = server.wait_for(4)
                    track = next(t["Id"] for t in tracks if t["IndexNumber"] == 1)
                    server.request("POST", "/UserFavoriteItems/" + track)
                    playlist = server.request("POST", "/Playlists", {
                        "Name": "External", "Ids": [track], "MediaType": "Audio", "IsPublic": False,
                        "UserId": server.request("GET", "/Users/Me")["Id"]})["Id"]
                else:
                    server.request("DELETE", "/Items/" + playlist)
                    server.request("DELETE", "/UserFavoriteItems/" + track)
                    extra.unlink()
                    extra.with_suffix(".lrc").unlink()
                    server.scan()
                    server.wait_for(3)
                (client / marker).touch()
            if test.wait(timeout=120):
                raise RuntimeError("local integration test failed")
