"""Explicit download or offline import. Only install the four model data files."""
import argparse
import hashlib
import shutil
import tarfile
import tempfile
import urllib.request
from pathlib import Path

NAME = "sherpa-onnx-x-asr-480ms-streaming-zipformer-transducer-zh-en-int8-2026-06-05"
URL = f"https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/{NAME}.tar.bz2"
SIZE = 134369642
SHA256 = "14919f03b74d9001fc8f2689c2ab1ea42c436db269e8c809144492f41612bfff"
FILES = ("encoder.int8.onnx", "decoder.onnx", "joiner.int8.onnx", "tokens.txt")


def install(source, destination, progress=lambda total: None):
    if destination.exists():
        raise FileExistsError(destination)
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=destination.parent) as tmp:
        archive = Path(tmp) / "archive"
        digest = hashlib.sha256()
        with archive.open("wb") as output:
            while block := source.read(1024 * 1024):
                if output.tell() + len(block) > SIZE:
                    raise ValueError("Archive too large")
                digest.update(block)
                output.write(block)
                progress(output.tell())
            if output.tell() != SIZE or digest.hexdigest() != SHA256:
                raise ValueError("Incorrect model size or SHA-256")
        model = Path(tmp) / "model"
        model.mkdir()
        with tarfile.open(archive, "r:bz2") as package:
            for name in FILES:
                member = package.getmember(f"{NAME}/{name}")
                if not member.isfile():
                    raise ValueError(name)
                with package.extractfile(member) as data, (model / name).open("wb") as out:
                    shutil.copyfileobj(data, out)
        progress(SIZE)
        model.rename(destination)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("destination", type=Path)
    parser.add_argument("--interactive", action="store_true")
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--archive", type=Path)
    group.add_argument("--download", action="store_true")
    args = parser.parse_args()
    with (args.archive.open("rb") if args.archive else urllib.request.urlopen(URL, timeout=60)) as stream:

        def progress(total):
            if args.interactive:
                print(total, flush=True)
                if input() != "next":
                    raise InterruptedError()

        install(stream, args.destination, progress)
