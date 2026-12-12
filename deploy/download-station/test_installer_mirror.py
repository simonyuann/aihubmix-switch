import hashlib
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import installer_mirror as mirror


class InstallerMirrorTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name)
        self.stage = root / "staging"
        self.stage.mkdir()
        self.name = "AIHubMix-Switch_1.2.4_windows-x64-setup.exe"
        relative = "files/Windows/" + self.name
        self.live = root / "www" / relative
        self.live.parent.mkdir(parents=True)
        self.live.write_bytes(b"old")
        self.catalog = ("v1.2.4", {self.name: (relative, 3, hashlib.sha256(b"new").hexdigest())})
        self.enterContext(patch.object(mirror, "ROOT", root))
        self.enterContext(patch.object(mirror.shutil, "disk_usage")).return_value.free = 30 * 1024**3
        self.read = self.enterContext(patch.object(mirror, "catalog", return_value=self.catalog))
        self.run = self.enterContext(patch.object(mirror.subprocess, "run"))

    def source(self, data):
        def download(args):
            Path(args[args.index("-o") + 1]).write_bytes(data)
            return mirror.subprocess.CompletedProcess(args, 0)
        self.run.side_effect = download

    def test_rejects_corrupt_sources(self):
        self.source(b"bad")
        with self.assertRaisesRegex(ValueError, "verified source"):
            mirror.sync(self.stage)
        self.assertEqual(self.run.call_count, 2)
        self.assertEqual(self.live.read_bytes(), b"old")

    def test_release_changed(self):
        self.source(b"new")
        self.read.side_effect = [self.catalog, ("v1.2.5", {})]
        with self.assertRaisesRegex(RuntimeError, "release changed"):
            mirror.sync(self.stage)
        self.assertEqual(self.live.read_bytes(), b"old")

    def test_verified_routes_share_storage_and_avoid_redownload(self):
        self.source(b"new")
        mirror.sync(self.stage)
        mirror.sync(self.stage)
        self.assertEqual(self.run.call_count, 1)
        self.assertEqual(self.live.read_bytes(), b"new")
        for route in mirror.ROUTES:
            self.assertTrue((mirror.ROOT / "www" / route / "v1.2.4" / self.name).samefile(self.live))
