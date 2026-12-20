"""Assemble a local Windows candidate, license inventory and source materials.

Run from the checked-out source root after preparing MPV and Inter.
No user profile, credentials, PDBs, test client, benchmarks or media are packaged.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
import tomllib
import zipfile

from build_portable import ROOT, PROFILE, TARGET, build

CACHE = ROOT / "target/reference/pack"
CRT = {
    "msvcp140.dll": "0f885b509a685d2bbfa652fed26b5fb31d88fbdab0a978c641d1c7b8aa460aa9",
    "vcruntime140.dll": "d5e4d9a3e835fa679450145d6a7d94e36573a509317111904d9b3712c30d9066",
    "vcruntime140_1.dll": "1f2d41c4aa5db0bc33ebf7b66d72943a817d7ce6cbe880502a9403823633093f",
}
MPV = "0cdea144d82472c0fa7b74e6184d30cbea123d2bcad9f4f8dec9bded4fccb62a"
VULKAN = "9498883131ff5cf0519700bdcda52713c917b2355cc277af8fade5fd2fe45969"
INTER = "9883fdd4a49d4fb66bd8177ba6625ef9a64aa45899767dde3d36aa425756b11e"
NAME = "Jellyfin Music Client"
APP = "jellyfin-music.exe"
PACK = "jellyfin-music-0.1.0-windows-x64-local"
INPUTS = ROOT / "scripts/portable-inputs.json"


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def verified(path, expected):
    if path.is_symlink() or digest(path) != expected:
        raise ValueError(f"SHA256 mismatch for {path.name}")
    return path


RUNTIME = "vulkan-runtime-1.4.370.0.zip"


def fetch(runtime_only=False):
    CACHE.mkdir(parents=True, exist_ok=True)
    for name, spec in json.loads(INPUTS.read_text()).items():
        if runtime_only and name != RUNTIME:
            continue
        dest = CACHE / name
        if not dest.exists():
            with tempfile.TemporaryDirectory(dir=CACHE) as tmp:
                part = Path(tmp) / name
                subprocess.run(["curl.exe", "-q", "--proto", "=https", "--proto-redir", "=https",
                                "--retry", "2", "--max-time", "240", "-fsSL", spec["url"],
                                "-o", part], check=True)
                verified(part, spec["sha256"]).rename(dest)
        verified(dest, spec["sha256"])


def crt_dir():
    tool = Path(os.environ["ProgramFiles(x86)"]) / "Microsoft Visual Studio/Installer/vswhere.exe"
    vs = subprocess.check_output([tool, "-latest", "-products", "*", "-requires",
                                  "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
                                  "-property", "installationPath", "-utf8"], encoding="utf-8").strip()
    if not vs:
        raise RuntimeError("Visual Studio 2022 Build Tools not found")
    return Path(vs) / "VC/Redist/MSVC/14.44.35112/x64/Microsoft.VC143.CRT"


def entry_info(name):
    info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
    info.create_system = 0
    info.external_attr = 0x20
    info.compress_type = (zipfile.ZIP_STORED if name.endswith((".crate", ".zip", ".gz"))
                          else zipfile.ZIP_DEFLATED)
    return info


def add_file(archive, name, source):
    with archive.open(entry_info(name), "w") as out, source.open("rb") as stream:
        shutil.copyfileobj(stream, out)


def add_rust(archive, licenses):
    packages = json.loads(subprocess.check_output([
        "cargo", "metadata", "--offline", "--locked", "--format-version", "1",
        "--filter-platform", TARGET], cwd=ROOT))["packages"]
    active = subprocess.check_output([
        "cargo", "tree", "--offline", "--locked", "--target", TARGET, "-p", "audio-spike",
        "--edges", "normal,build", "--prefix", "none", "--format", "{p}"], cwd=ROOT).decode()
    active = {line.removesuffix(" (*)").removesuffix(" (proc-macro)") for line in active.splitlines()}
    checksums = {(p["name"], p["version"]):p["checksum"]
                 for p in tomllib.loads((ROOT / "Cargo.lock").read_text())["package"]
                 if "checksum" in p}
    inventory = []
    for package in sorted(packages, key=lambda p: (p["name"], p["version"])):
        name, version = package["name"], package["version"]
        if not package["source"] or f"{name} v{version}" not in active:
            continue
        root = Path(package["manifest_path"]).parent
        crate = root.parents[2] / "cache" / root.parent.name / (root.name + ".crate")
        sha = checksums[name, version]
        add_file(archive, "registry/" + crate.name, verified(crate, sha))
        paths = []
        for source in sorted(root.iterdir()):
            if source.is_file() and source.name.lower().startswith(
                    ("license", "licence", "copyright", "notice", "copying")):
                dest = licenses / "rust" / root.name / source.name
                dest.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(source, dest)
                paths.append(dest.relative_to(licenses).as_posix())
        if not paths:
            if "Slint" in package["license"]:
                paths = ["../LICENSE"]
            elif name in ("const-field-offset", "const-field-offset-macro", "vtable",
                          "vtable-macro", "khronos_api", "gl_generator"):
                paths = ["Apache-2.0.txt"]
            else:
                alias = {"skia-bindings":"skia-safe", "accesskit_windows":"accesskit_winit",
                         "accesskit_consumer":"accesskit_winit", "lyon_extra":"lyon_path",
                         "lyon_algorithms":"lyon_geom"}.get(name, name)
                paths = [f"upstream/{alias}.txt"]
        for path in paths:
            if not (licenses / path).is_file():
                raise RuntimeError(f"No notice for {name} {version}")
        inventory.append(dict(name=name, version=version, license=package["license"],
                              notices=paths, sha256=sha, repository=package["repository"]))
    if len(inventory) != len([line for line in active if " (" not in line]):
        raise RuntimeError("Cargo inventory incomplete")
    (licenses / "rust.json").write_text(json.dumps(inventory, ensure_ascii=False, indent=2)+"\n",
                                        encoding="utf-8")
    print("Registry packages including build dependencies", len(inventory))


def add_upstream(archive, licenses):
    texts = licenses / "upstream"
    texts.mkdir(parents=True)
    shutil.copyfile(INPUTS, licenses / INPUTS.name)
    shutil.copyfile(CACHE/"accesskit.txt", licenses/"Apache-2.0.txt")
    add_file(archive, "fonts/Inter-4.1.zip", verified(ROOT/"target/reference/inter.zip", INTER))
    for name in sorted(json.loads(INPUTS.read_text())):
        file = CACHE / name
        if name.endswith(".txt"):
            shutil.copyfile(file, texts/name)
        elif name.endswith(".tar.gz"):
            if name != "skia-binaries.tar.gz":
                add_file(archive, "upstream/"+name, file)
            if name not in ("skia-binaries.tar.gz", "ffmpeg.tar.gz", "mpv.tar.gz"):
                continue
            with tarfile.open(file) as tar:
                for entry in tar:
                    base = Path(entry.name).name
                    if not entry.isfile() or entry.name.count("/") != 1:
                        continue
                    if name == "skia-binaries.tar.gz" and base.endswith(".lib"):
                        expected = hashlib.sha256(tar.extractfile(entry).read()).hexdigest()
                        built = list((PROFILE / "build").glob(f"skia-bindings-*/out/skia/{base}"))
                        if not built or not all(digest(lib)==expected for lib in built):
                            raise RuntimeError(f"Unexpected Skia library {base}")
                    if base.startswith(("Copyright", "LICENSE", "COPYING")):
                        (texts / (name.split(".")[0]+"-"+base)).write_bytes(tar.extractfile(entry).read())


def add_project(archive):
    # Explicit, tracked paths. Untracked data and build products stay outside.
    if (ROOT / ".git").exists():
        tracked = subprocess.check_output(["git", "ls-files", "-z"], cwd=ROOT).decode().split("\0")
    else:
        tracked = (ROOT / "SOURCE_FILES.txt").read_text(encoding="utf-8").splitlines()
    included = []
    for item in sorted(tracked):
        if not item:
            continue
        path = ROOT / item
        if (item.startswith(("crates/", "scripts/", "assets/", "docs/", ".github/workflows/"))
                or item in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "LICENSE",
                            ".gitignore", ".gitattributes") or item.endswith(".md")):
            if (not path.resolve().is_relative_to(ROOT) or path.is_symlink()
                    or path.relative_to(ROOT).as_posix() != item or ".." in path.parts
                    or path.suffix not in (
                    ".md", ".rs", ".toml", ".lock", ".svg", ".slint", ".txt", ".json", ".yml",
                    ".cpp", ".py", ".ps1", ".sql", "")):
                raise RuntimeError(f"Check source path {item}")
            add_file(archive, "project/"+item, path)
            included.append(item)
    archive.writestr(entry_info("project/SOURCE_FILES.txt"), "\n".join(included)+"\n")


def verify_binary(path):
    data = path.read_bytes().lower()
    for prefix in (str(ROOT), str(Path.home())):
        for form in (prefix, prefix.replace("\\", "/")):
            if any(form.lower().encode(codec) in data for codec in ("utf-8","utf-16le")):
                raise RuntimeError(f"Local build path in {path.name}")


def install_native(native, terms=None):
    native.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(verified(ROOT/"target/native/libmpv-2.dll", MPV), native/"libmpv-2.dll")
    with zipfile.ZipFile(CACHE/RUNTIME) as vk:
        prefix = "VulkanRT-X64-1.4.370.0-Components/"
        if terms:
            (terms/"VulkanRT-License.txt").write_bytes(vk.read(prefix+"VulkanRT-License.txt"))
        (native/"vulkan-1.dll").write_bytes(vk.read(prefix+"x64/vulkan-1.dll"))
    verified(native/"vulkan-1.dll", VULKAN)


def assemble(dest):
    folder = dest / NAME
    native = folder / "native"
    terms = folder / "licenses"
    terms.mkdir(parents=True)
    for name in ("LICENSE", "THIRD_PARTY_NOTICES.md"):
        shutil.copyfile(ROOT / name, folder / name)
    shutil.copyfile(ROOT/"docs/portable.md", folder/"README.md")
    shutil.copyfile(ROOT/"assets/Inter-OFL.txt", terms/"Inter-OFL.txt")
    shutil.copyfile(ROOT/"assets/lucide/LICENSE", terms/"Lucide-LICENSE.txt")
    verify_binary(PROFILE/APP)
    shutil.copyfile(PROFILE/APP, folder/APP)
    install_native(native, terms)
    redist = crt_dir()
    for name, sha in CRT.items():
        shutil.copyfile(verified(redist/name, sha), folder/name)
    with zipfile.ZipFile(dest/(PACK+"-sources.zip"), "x") as archive:
        add_project(archive)
        add_upstream(archive, terms)
        add_rust(archive, terms)
    files = sorted(p for p in folder.rglob("*") if p.is_file())
    (folder/"SHA256SUMS").write_text("".join(
        f"{digest(p)}  {p.relative_to(folder).as_posix()}\n" for p in files), encoding="utf-8")
    with zipfile.ZipFile(dest/(PACK+".zip"), "x") as archive:
        for path in files+[folder/"SHA256SUMS"]:
            add_file(archive, path.relative_to(dest).as_posix(), path)
    (dest/"SHA256SUMS").write_text("".join(
        f"{digest(p)}  {p.name}\n" for p in sorted(dest.glob("*.zip"))), encoding="ascii")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--label")
    mode.add_argument("--test-runtime", action="store_true",
                      help="Prepare pinned runtime DLLs next to Cargo debug tests on CI")
    args = parser.parse_args()
    if args.test_runtime:
        fetch(runtime_only=True)
        install_native(ROOT / "target/debug/deps/native")
        raise SystemExit(0)
    if not re.fullmatch(r"[a-z0-9][a-z0-9_-]*", args.label):
        raise SystemExit("use a new alphanumeric label")
    output = ROOT / "target/packages" / args.label
    if output.exists():
        raise SystemExit("destination already exists")
    fetch()
    build()
    output.parent.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as temp:
        stage = Path(temp)/"stage"
        assemble(stage)
        stage.rename(output)
    print("Local test candidate", output)
