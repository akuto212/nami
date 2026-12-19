"""Exercise API retries, partial sync and revocation without an external server."""
import json
import os
import secrets
import subprocess
import tempfile
import threading
from pathlib import Path
from urllib.parse import urlsplit, parse_qs

from test_transport import TARGET, Fixture, Server, test_context, TOKEN, PREFIX

PASSWORD = secrets.token_hex(18)
USER = "a" * 32
LIBRARY = "b" * 32


class Api(Fixture):
    def respond(self, obj):
        return self.reply(200, json.dumps(obj).encode())

    def do_POST(self):
        if self.path == PREFIX + "/Users/AuthenticateByName":
            data = self.rfile.read(int(self.headers["Content-Length"]))
            if json.loads(data) != {"Username": "test", "Pw": PASSWORD}:
                return self.reply(400)
            return self.respond({"ServerId": "f" * 32, "User": {"Id": USER}, "AccessToken": TOKEN})
        if self.path.startswith(PREFIX + "/UserFavoriteItems/"):
            self.server.writes += 1
            return self.reply(503)
        self.send_error(404)

    def do_GET(self):
        if TOKEN not in self.headers.get("Authorization", "") or TOKEN in self.path:
            return self.reply(403)
        url = urlsplit(self.path)
        if url.path == PREFIX + "/UserViews":
            self.server.views += 1
            if self.server.views < 3:
                return self.reply(503)
            if self.server.views >= 5:
                return self.reply(401)
            return self.respond({"Items": [{"Id": LIBRARY, "Name": "Audio", "CollectionType": "music"},
                                            {"Id": "d" * 32, "Name": "Other", "CollectionType": "movies"}]})
        if url.path != PREFIX + "/Items":
            return self.send_error(404)
        params = parse_qs(url.query)
        if params["includeItemTypes"] == ["Playlist"]:
            return self.respond({"StartIndex": 0, "TotalRecordCount": 0, "Items": []})
        if params.get("parentId") != [LIBRARY] or params.get("userId") != [USER]:
            return self.reply(403)
        start = int(params["startIndex"][0])
        items = [{"Id": str(start + 1) * 32, "Name": "Local", "Type": "Audio",
                  "UserData": {"IsFavorite": False}}]
        if start == 1 and self.server.views == 4:
            items.clear()
        return self.respond({"StartIndex": start, "TotalRecordCount": 2, "Items": items})


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=TARGET) as folder, Server(("127.0.0.1", 0), Api) as server:
        server.socket = test_context(Path(folder)).wrap_socket(server.socket, server_side=True)
        server.case, server.views, server.writes, server.calls = "api", 0, 0, []
        thread = threading.Thread(target=server.serve_forever, args=(.02,))
        thread.start()
        try:
            env = dict(os.environ, MOCK_DIR=folder, MOCK_PORT=str(server.server_port),
                       MOCK_PASSWORD=PASSWORD, NO_PROXY="127.0.0.1")
            result = subprocess.run(["cargo", "test", "--locked", "-p", "jellyfin-music-core",
                                     "--test", "mock", "--", "--ignored", "--nocapture"],
                                    capture_output=True, timeout=180, env=env)
        finally:
            server.shutdown()
            thread.join()
        output = result.stdout + result.stderr
        if any(s in output for s in (PASSWORD.encode(), TOKEN.encode(), b"MediaBrowser", b"127.0.0.1")):
            raise RuntimeError("sensitive test output")
        if result.returncode or server.views != 5 or server.writes != 1 or server.calls:
            raise RuntimeError(f"unexpected result {result.returncode}, views={server.views}, writes={server.writes}")
        print("PASS HTTPS prefix, authentication, GET retry, no write retry, partial sync, 401, redaction")
