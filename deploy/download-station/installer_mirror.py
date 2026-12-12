"""Mirror the current NAS catalog into the cloud origin's existing file routes."""
from concurrent.futures import ThreadPoolExecutor
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
from urllib.request import build_opener, ProxyHandler

ROOT = Path("/srv/aihub/download/origin")
NAS = "http://127.0.0.1:28177"
GITHUB = "https://github.com/simonyuann/aihubmix-switch/releases/download"
ROUTES = ("github-updates/gh-2dfe2a292f49bc85", "updates/aihubmix-switch")
PLATFORMS = {
    "Windows": r"windows-x64-(?:setup|portable)\.exe",
    "macOS": r"macos-(?:arm64|x64)\.(?:app\.tar\.gz|dmg)",
    "Linux": r"linux-x64\.(?:AppImage|deb)",
}


def read(path):
    with build_opener(ProxyHandler({})).open(NAS + path, timeout=20) as response:
        if response.url != NAS + path:
            raise ValueError("unexpected redirect")
        data = response.read(1024 * 1024 + 1)
        if len(data) > 1024 * 1024:
            raise ValueError("oversized mirror metadata")
        return data


def catalog():
    data = json.loads(read("/api/aihubmix"))
    tag = data["version"]
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag):
        raise ValueError("invalid version")
    prefix = f"AIHubMix-Switch_{tag[1:]}_"
    sums = {}
    for line in read("/files/SHA256SUMS.txt").decode().splitlines():
        sha, name = line.split()
        if not re.fullmatch("[0-9a-f]{64}", sha) or name in sums:
            raise ValueError("invalid checksum list")
        sums[name] = sha
    files = {}
    for item in data["assets"]:
        name, size = item["name"], item["size"]
        platform = item["url"].split("/")[2]
        if (item["url"] != f"/files/{platform}/{name}" or name in files
                or not re.fullmatch(re.escape(prefix) + PLATFORMS[platform], name)
                or not isinstance(size, int) or not 0 < size <= 512 * 1024**2):
            raise ValueError("invalid installer")
        files[name] = (item["url"][1:], size, sums[name])
    if not files:
        raise ValueError("empty catalog")
    return tag, files


def valid(path, size, sha):
    if not path.is_file() or path.is_symlink() or path.stat().st_size != size:
        return False
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest() == sha


def fetch(tag, name, relative, dest, size, sha):
    for url in (f"{GITHUB}/{tag}/{name}", f"{NAS}/{relative}"):
        result = subprocess.run([
            "curl", "-fsS", "--noproxy", "*", "--connect-timeout", "10",
            "--max-time", "900", "--max-filesize", str(size), "-o", str(dest),
            *(["-L", "--proto", "=https"] if url.startswith("https:") else []), url,
        ])
        if result.returncode == 0 and valid(dest, size, sha):
            dest.chmod(0o644)
            return
    raise ValueError(f"no verified source for {name}")


def sync(stage):
    tag, files = catalog()
    public = ROOT / "www"
    pending = {}
    for name, (relative, size, sha) in files.items():
        if not valid(public / relative, size, sha):
            pending[name] = (relative, size, sha)
    if shutil.disk_usage(stage).free < sum(x[1] for x in pending.values()) + 12 * 1024**3:
        raise RuntimeError("disk reserve reached")
    with ThreadPoolExecutor(max_workers=3) as pool:
        jobs = [pool.submit(fetch, tag, name, rel, stage / name, size, sha)
                for name, (rel, size, sha) in pending.items()]
        for job in jobs:
            job.result()
    if pending and (tag, files) != catalog():
        raise RuntimeError("release changed during download")
    # Hard links let the homepage and both updater routes share a verified inode.
    for name, (relative, _, _) in files.items():
        dest = public / relative
        if name in pending:
            dest.parent.mkdir(parents=True, exist_ok=True)
            (stage / name).replace(dest)
        if name.endswith(".dmg"):
            continue
        for route in ROUTES:
            alias = public / route / tag / name
            if alias.exists() and alias.samefile(dest):
                continue
            alias.parent.mkdir(parents=True, exist_ok=True)
            os.link(dest, stage / "alias")
            (stage / "alias").replace(alias)
    print(f"{tag}: verified={len(files)} downloaded={len(pending)}")


if __name__ == "__main__":
    base = ROOT / "staging"
    with (base / "installers.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        with tempfile.TemporaryDirectory(dir=base) as temp:
            sync(Path(temp))
