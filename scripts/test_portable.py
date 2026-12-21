"""Verify locally produced archives, then test only a temporary extraction."""
import argparse
import json
import os
from pathlib import Path
import posixpath
import shutil
import subprocess
import tempfile
import time
import zipfile

from package_windows import APP, CRT, MPV, NAME, PACK, PROFILE, digest, verified


def checksums(file, expected):
    lines = file.read_text(encoding="utf-8").splitlines()
    hashes = {path:sha for sha, path in (line.split("  ", 1) for line in lines)}
    if set(hashes) != expected or len(hashes) != len(lines):
        raise ValueError("File inventory mismatch")
    for path, sha in hashes.items():
        verified(file.parent/path, sha)


def extract_checked(package, dest):
    checksums(package/"SHA256SUMS", {PACK+".zip", PACK+"-sources.zip"})
    with zipfile.ZipFile(package/(PACK+".zip")) as archive:
        entries = archive.namelist()
        if len(set(entries)) != len(entries) or any(
                not name.startswith(NAME+"/") or ".." in name.split("/") or "\\" in name
                or ":" in name for name in entries):
            raise ValueError("Unexpected archive paths")
        archive.extractall(dest)
    app = dest/NAME
    paths = {p.relative_to(app).as_posix() for p in app.rglob("*") if p.is_file()}
    checksums(app/"SHA256SUMS", paths-{"SHA256SUMS"})
    root = {APP, "LICENSES.txt", "README.md", "SHA256SUMS",
            "native-audio/libmpv-2.dll", *CRT}
    if paths != root:
        raise ValueError("Unexpected runtime files")
    verified(app/APP, digest(PROFILE/APP))
    for dll, sha in CRT.items():
        verified(app/dll, sha)
    verified(app/"native-audio/libmpv-2.dll", MPV)
    return app


def read_notices(app):
    data = (app/"LICENSES.txt").read_bytes()
    data.decode("utf-8")
    notices = {}
    seen = set()
    for section in data.split(b"\n\n" + b"=" * 78 + b"\n")[1:]:
        paths, body = section.split(b"\n\n", 1)
        if not paths or not body.strip() or body in seen:
            raise ValueError("Empty or duplicate notice")
        seen.add(body)
        for path in paths.decode().splitlines():
            if not path or path in notices:
                raise ValueError("Invalid notice reference")
            notices[path] = body
    if MPV.encode() not in notices["licenses/libmpv/BUILDINFO.txt"]:
        raise ValueError("Missing MPV build information")
    for component in ("mpv", "ffmpeg", "libass", "libplacebo", "fribidi", "harfbuzz",
                      "freetype", "zlib", "mingw-w64-runtime", "gcc-runtime"):
        if not any(p.startswith(f"licenses/libmpv/licenses/{component}/") for p in notices):
            raise ValueError("Missing native notices for " + component)
    print("PASS", len(notices), "notice references,", len(seen), "distinct texts")
    return notices


def test_sources(package, app):
    notices = read_notices(app)
    crates = json.loads(notices["licenses/rust.json"])
    with zipfile.ZipFile(package/(PACK+"-sources.zip")) as src:
        files = set(src.namelist())
        if len(files) != len(src.namelist()) or src.testzip():
            raise ValueError("Invalid source archive")
        for notice, source in {"LICENSE": "LICENSE", "THIRD_PARTY_NOTICES.md": "THIRD_PARTY_NOTICES.md",
                               "licenses/Inter-OFL.txt": "assets/Inter-OFL.txt",
                               "licenses/Lucide-LICENSE.txt": "assets/lucide/LICENSE",
                               "licenses/portable-inputs.json": "scripts/portable-inputs.json"}.items():
            if notices[notice] != src.read("project/"+source):
                raise ValueError("Notice content mismatch for " + notice)
        for entry in crates:
            if not entry["notices"] or not all(posixpath.normpath("licenses/"+path) in notices
                                               for path in entry["notices"]):
                raise ValueError("Missing license for " + entry["name"])
        expected = {f'registry/{e["name"]}-{e["version"]}.crate' for e in crates}
        if expected != {p for p in files if p.startswith("registry/")}:
            raise ValueError("Registry sources mismatch")
        manifest = "project/SOURCE_FILES.txt"
        if not {"project/Cargo.lock", "project/scripts/package_windows.py", manifest,
                "project/LICENSE", "project/docs/portable.md"}.issubset(files):
            raise ValueError("Missing project files")
        project = {"project/"+item for item in src.read(manifest).decode().splitlines()}
        if project | {manifest} != {p for p in files if p.startswith("project/")}:
            raise ValueError("Project inventory mismatch")
        print("PASS both checksums, archive CRC, notices and", len(expected), "Rust sources")


def check_pe(binary):
    vswhere = Path(os.environ["ProgramFiles(x86)"])/"Microsoft Visual Studio/Installer/vswhere.exe"
    tools = subprocess.check_output([vswhere, "-latest", "-products", "*", "-utf8", "-find",
                                    r"VC\Tools\MSVC\*\bin\Hostx64\x64\dumpbin.exe"],
                                    encoding="utf-8").splitlines()
    info = subprocess.check_output([tools[-1], "/headers", "/loadconfig", binary])
    if b"8664 machine" not in info or b"0A00 Dependent Load Flag" not in info:
        raise ValueError("Unexpected PE architecture or DLL policy")
    imports = subprocess.check_output([tools[-1], "/dependents", binary.parent/"native-audio/libmpv-2.dll"])
    if b"vulkan-1.dll" in imports.lower():
        raise ValueError("Unexpected Vulkan runtime dependency")


def isolated_environment(cwd):
    env = {k:v for k,v in os.environ.items() if not k.upper().startswith(("JF_", "LOCAL_TEST_"))}
    env.update(PATH=str(cwd), LOCALAPPDATA=str(cwd/"profile"))
    return env


def test_startup(app, cwd):
    # Only launch the packaged EXE. The UI integration suite tests graceful exit.
    config = cwd/"profile/nami/config/settings.toml"
    with subprocess.Popen([app/APP], cwd=cwd, env=isolated_environment(cwd)) as process:
        try:
            deadline = time.monotonic() + 8
            while not config.is_file() and time.monotonic() < deadline and process.poll() is None:
                time.sleep(.1)
            time.sleep(3)
            if not config.is_file() or process.poll() is not None:
                raise RuntimeError("Packaged application did not start with a fresh profile")
            print("PASS fresh profile created, packaged process alive after 3s")
        finally:
            if process.poll() is None:
                process.terminate()
                process.wait(timeout=10)


def test_probe(app, cwd):
    exe = Path(shutil.copy2(PROFILE/"nami-probe.exe", app))
    check_pe(exe)
    env = isolated_environment(cwd)

    def run():
        return subprocess.run([exe, "--probe"], capture_output=True, env=env, cwd=cwd, timeout=15)

    for name in ("libmpv-2.dll", "vulkan-1.dll"):
        (cwd/name).write_bytes(b"invalid")
    result = run()
    if result.returncode or b"API=2.6 paused=yes" not in result.stdout+result.stderr:
        raise RuntimeError("Probe failed in portable layout")
    for dll in (app/"native-audio").glob("*.dll"):
        with dll.open("r+b") as f:
            original = f.read(1)
            f.seek(0)
            f.write(bytes([original[0] ^ 1]))
        result = run()
        if not result.returncode or b"SHA-256 mismatch" not in result.stderr+result.stdout:
            raise RuntimeError("Corruption not rejected for " + dll.name)
        with dll.open("r+b") as f:
            f.write(original)
    print("PASS x64, load flags, Cyrillic, spaces, isolated PATH, MPV probe, DLL corruption")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--startup", action="store_true", help="Briefly launch the packaged GUI in a new profile")
    parser.add_argument("package", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        cwd = Path(tmp)
        app = extract_checked(args.package, cwd/"Музыка и тест")
        test_sources(args.package, app)
        check_pe(app/APP)
        if args.startup:
            test_startup(app, cwd)
        test_probe(app, cwd)
