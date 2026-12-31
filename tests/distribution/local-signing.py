"""Run the real release wrapper with a throwaway key in an isolated source copy."""
import base64
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from cryptography.hazmat.primitives import serialization as fmt
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

root = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(root / "tools" / "release"))
from local_signing import read_key, save_key


def test(parent):
    checkout = parent / "source"
    checkout.mkdir()
    for name in ("Cargo.toml", "Cargo.lock", "build.rs", "LICENSE", "README.md", "package.json"):
        shutil.copyfile(root / name, checkout / name)
    for name in ("tools", "src", "tests", "crates", "ui", "packs", "docs", "sdk"):
        shutil.copytree(root / name, checkout / name,
                        ignore=shutil.ignore_patterns("__pycache__", "*.pem", "*.key", "*.dpapi", ".git"))
    key = Ed25519PrivateKey.generate()
    pub = key.public_key()
    raw = key.private_bytes(fmt.Encoding.PEM, fmt.PrivateFormat.OpenSSH, fmt.NoEncryption())
    read_key(raw, pub)
    try:
        read_key(raw, Ed25519PrivateKey.generate().public_key())
    except ValueError:
        print("PASS mismatched keys rejected", flush=True)
    else:
        raise AssertionError("Accepted mismatched pair")
    pin = pub.public_bytes(fmt.Encoding.Raw, fmt.PublicFormat.Raw)
    (checkout / "tools/release/workbench-release.pub").write_bytes(base64.b64encode(pin))
    profile = parent / "profile"
    saved = profile / "RMT/WorkbenchSigning/release.ed25519.dpapi"
    save_key(key, saved)
    assert b"PRIVATE KEY" not in saved.read_bytes()
    env = dict(os.environ, LOCALAPPDATA=str(profile))
    script = str(checkout / "tools" / "本地打包.cmd")

    def run(*args, ok=True):
        result = subprocess.run([script, *args], env=env, cwd=checkout, timeout=2400)
        assert (result.returncode == 0) == ok, "Unexpected result from packaging script"

    run("--offline", "--smoke", "--no-open")
    [package] = (checkout / "dist/local").glob("*signed-*/*.zip")
    run("--verify", str(package))
    print("PASS offline signed build and separate verification", flush=True)
    data = bytearray(package.read_bytes())
    data[100] ^= 1
    package.write_bytes(data)
    Path(str(package) + ".sha256").write_text(hashlib.sha256(data).hexdigest() + "  " + package.name)
    run("--verify", str(package), ok=False)
    print("PASS modified package rejected after SHA-256 recomputation", flush=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="rmt-sign-test-") as temp:
        test(Path(temp))
