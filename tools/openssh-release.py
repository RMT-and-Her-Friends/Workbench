"""Adapt OpenSSH Ed25519 repository secrets to the existing signing tools."""
import os
from pathlib import Path
import subprocess
import sys

from cryptography.hazmat.primitives import serialization as fmt
from cryptography.hazmat.primitives.asymmetric.ed25519 import (
    Ed25519PrivateKey, Ed25519PublicKey,
)


def normalize(env, mode):
    public = env.get("RELEASE_PUBLIC_KEY", "").strip()
    if public.startswith("ssh-ed25519"):
        try:
            key = fmt.load_ssh_public_key(public.encode())
            if not isinstance(key, Ed25519PublicKey):
                raise ValueError()
            env["RELEASE_PUBLIC_KEY"] = key.public_bytes(
                fmt.Encoding.PEM, fmt.PublicFormat.SubjectPublicKeyInfo
            ).decode("ascii")
        except (TypeError, ValueError):
            sys.exit("Invalid OpenSSH Ed25519 public key")

    if mode == "pin":
        env.pop("RELEASE_PRIVATE_KEY", None)
        return
    private = env.get("RELEASE_PRIVATE_KEY", "").strip()
    if private.startswith("-----BEGIN OPENSSH PRIVATE KEY-----"):
        try:
            key = fmt.load_ssh_private_key(private.encode(), password=None)
            if not isinstance(key, Ed25519PrivateKey):
                raise ValueError()
            env["RELEASE_PRIVATE_KEY"] = key.private_bytes(
                fmt.Encoding.PEM, fmt.PrivateFormat.PKCS8, fmt.NoEncryption()
            ).decode("ascii")
        except (TypeError, ValueError):
            sys.exit("Expected an unencrypted OpenSSH Ed25519 private key")


if __name__ == "__main__":
    mode = sys.argv[1] if len(sys.argv) > 1 else "verify"
    if mode not in ("verify", "pin", "sign"):
        sys.exit("Expected verify, pin or sign")
    env = os.environ.copy()
    try:
        normalize(env, mode)
    except Exception:
        sys.exit("Unsupported OpenSSH key format")
    verify = mode == "verify"
    script = Path(__file__).with_name("release-keys.mjs" if verify else "actions-sign.mjs")
    args = [] if verify else sys.argv[1:]
    sys.exit(subprocess.run(["node", str(script), *args], env=env).returncode)
