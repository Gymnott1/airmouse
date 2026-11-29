#!/usr/bin/env python3
"""Download the hand-tracking models and ONNX Runtime that AirMouse needs.

Files land in models/ and third_party/onnxruntime/lib/ next to this repo.
Every download is checked against a known SHA-256 before it is used.
Uses only the Python standard library. Safe to run again: files that are
already present and correct are skipped.
"""
import hashlib
import json
import os
import platform
import shutil
import sys
import tempfile
import urllib.error
import urllib.request
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
MODELS = os.path.join(ROOT, "models")
ORT_DIR = os.path.join(ROOT, "third_party", "onnxruntime", "lib")

HF = "https://huggingface.co/opencv"
MODEL_FILES = [
    (
        f"{HF}/palm_detection_mediapipe/resolve/main/palm_detection_mediapipe_2023feb.onnx",
        "palm_detection_mediapipe_2023feb.onnx",
        "78ff51c38496b7fc8b8ebdb6cc8c1abb02fa6c38427c6848254cdaba57fcce7c",
    ),
    (
        f"{HF}/handpose_estimation_mediapipe/resolve/main/handpose_estimation_mediapipe_2023feb.onnx",
        "handpose_estimation_mediapipe_2023feb.onnx",
        "db0898ae717b76b075d9bf563af315b29562e11f8df5027a1ef07b02bef6d81c",
    ),
]

ORT_VERSION = "1.32.0"
ORT_ARCH = {"x86_64": "x86_64", "amd64": "x86_64", "aarch64": "aarch64", "arm64": "aarch64"}
UA = {"User-Agent": "airmouse-fetch-deps"}


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def download(url, dest, expected):
    print(f"  downloading {os.path.basename(dest)} ...", flush=True)
    req = urllib.request.Request(url, headers=UA)
    fd, tmp = tempfile.mkstemp(dir=os.path.dirname(dest), suffix=".part")
    try:
        with urllib.request.urlopen(req, timeout=60) as r, os.fdopen(fd, "wb") as out:
            total = int(r.headers.get("Content-Length") or 0)
            done = 0
            while True:
                chunk = r.read(1 << 20)
                if not chunk:
                    break
                out.write(chunk)
                done += len(chunk)
                if total:
                    print(f"\r    {done * 100 // total:3d}%  {done >> 20} / {total >> 20} MB", end="", flush=True)
        if total:
            print()
        got = sha256(tmp)
        if got != expected:
            raise SystemExit(f"checksum mismatch for {url}\n  expected {expected}\n  got      {got}")
        os.chmod(tmp, 0o644)
        os.replace(tmp, dest)
    finally:
        if os.path.exists(tmp):
            os.remove(tmp)


def fetch_models():
    os.makedirs(MODELS, exist_ok=True)
    for url, name, digest in MODEL_FILES:
        dest = os.path.join(MODELS, name)
        if os.path.exists(dest) and sha256(dest) == digest:
            print(f"  {name}: ok")
            continue
        download(url, dest, digest)


def fetch_onnxruntime():
    lib = f"libonnxruntime.so.{ORT_VERSION}"
    if os.path.exists(os.path.join(ORT_DIR, lib)):
        print(f"  {lib}: ok")
        return
    arch = ORT_ARCH.get(platform.machine().lower())
    if not arch:
        raise SystemExit(f"no ONNX Runtime build for CPU type '{platform.machine()}'")
    # The official Python wheel ships the plain C library; take it from there.
    meta_url = f"https://pypi.org/pypi/onnxruntime/{ORT_VERSION}/json"
    with urllib.request.urlopen(urllib.request.Request(meta_url, headers=UA), timeout=60) as r:
        meta = json.load(r)
    wheels = [u for u in meta["urls"] if u["filename"].endswith(".whl") and "manylinux" in u["filename"] and arch in u["filename"]]
    if not wheels:
        raise SystemExit(f"no ONNX Runtime {ORT_VERSION} wheel for {arch} on PyPI")
    w = wheels[0]
    os.makedirs(ORT_DIR, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=ORT_DIR) as tmp:
        whl = os.path.join(tmp, w["filename"])
        download(w["url"], whl, w["digests"]["sha256"])
        with zipfile.ZipFile(whl) as z:
            for name in (lib, "libonnxruntime_providers_shared.so"):
                with z.open(f"onnxruntime/capi/{name}") as src, open(os.path.join(ORT_DIR, name), "wb") as dst:
                    shutil.copyfileobj(src, dst)
                os.chmod(os.path.join(ORT_DIR, name), 0o755)
    link = os.path.join(ORT_DIR, "libonnxruntime.so")
    if os.path.lexists(link):
        os.remove(link)
    os.symlink(lib, link)
    print(f"  {lib}: installed")


def main():
    print("==> hand-tracking models")
    fetch_models()
    print(f"==> ONNX Runtime {ORT_VERSION}")
    fetch_onnxruntime()


if __name__ == "__main__":
    try:
        main()
    except urllib.error.URLError as e:
        sys.exit(f"download failed: {e}. Check your internet connection and try again.")
