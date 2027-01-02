"""Offline regression checks for the model installer."""
import hashlib
import io
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest.mock import patch

import model


class ModelInstallTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.target = Path(folder.name) / "model"
        data = io.BytesIO()
        with tarfile.open(fileobj=data, mode="w:bz2") as archive:
            for name in (*model.FILES, "test_onnx.py", "../unexpected"):
                entry = tarfile.TarInfo(f"{model.NAME}/{name}")
                entry.size = 4
                archive.addfile(entry, io.BytesIO(b"mock"))
        self.archive = data.getvalue()
        pins = patch.multiple(
            model, SIZE=len(self.archive), SHA256=hashlib.sha256(self.archive).hexdigest()
        )
        pins.start()
        self.addCleanup(pins.stop)

    def test_allowlist_and_no_overwrite(self):
        model.install(io.BytesIO(self.archive), self.target)
        self.assertEqual(set(model.FILES), {p.name for p in self.target.iterdir()})
        self.assertFalse((self.target.parent / "unexpected").exists())
        with self.assertRaises(FileExistsError):
            model.install(io.BytesIO(self.archive), self.target)

    def test_reject_wrong_size_or_hash(self):
        for data in (self.archive[:-1], self.archive + b"x", bytes(len(self.archive))):
            with self.assertRaises(ValueError):
                model.install(io.BytesIO(data), self.target)
            self.assertEqual([], list(self.target.parent.iterdir()))

    def test_cancel_before_publish(self):
        def cancel(_):
            raise InterruptedError()

        with self.assertRaises(InterruptedError):
            model.install(io.BytesIO(self.archive), self.target, cancel)
        self.assertEqual([], list(self.target.parent.iterdir()))


if __name__ == "__main__":
    unittest.main()
