"""Build the x64 deliverables in an isolated Cargo target with portable diagnostics."""
import os
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[1]
TARGET = "x86_64-pc-windows-msvc"
BUILD = ROOT / "target" / "portable-build"
PROFILE = BUILD / TARGET / "release"


def build():
    if os.name != "nt":
        raise RuntimeError("Run on Windows x64")
    env = os.environ.copy()
    flags = [f"--remap-path-prefix={Path.home()}=/user",
             f"--remap-path-prefix={ROOT}=/source",
             "-Clink-arg=/PDBALTPATH:%_PDB%", "-Clink-arg=/Brepro"]
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(flags)
    subprocess.run(["cargo", "build", "--locked", "--release", "--target-dir", BUILD,
                    "--target", TARGET, "-p", "audio-spike", "--bins"], env=env, cwd=ROOT, check=True)


if __name__ == "__main__":
    build()
