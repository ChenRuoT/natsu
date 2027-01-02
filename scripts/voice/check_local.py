"""Exercise the real worker with a fake input device and an explicit synthetic WAV."""
import argparse
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import threading

from model import install

# Inject before executing worker.py. No real sounddevice import or fallback.
FAKE = """
import sys, threading, time, types, wave

synthetic = sys.argv.pop()
opens = 0

class FakeStream:
    def __init__(self, callback, blocksize, **kwargs):
        global opens
        opens += 1
        self.callback = callback
        self.size = blocksize
        self.closed = threading.Event()

    def __enter__(self):
        threading.Thread(target=self.pump, daemon=True).start()
        return self

    def pump(self):
        import numpy as np
        with wave.open(synthetic) as f:
            while not self.closed.wait(.04):
                data = f.readframes(self.size)
                if opens > 1 or not data:
                    data = bytes(self.size * 2)
                samples = np.frombuffer(data, dtype="<i2").astype(np.float32) / 32768
                self.callback(samples[:, None], len(samples), None, None)

    def __exit__(self, *args):
        self.closed.set()

def query(**kwargs):
    with wave.open(synthetic) as f:
        assert f.getnchannels() == 1 and f.getsampwidth() == 2
        return {"default_samplerate": f.getframerate()}

sys.modules["sounddevice"] = types.SimpleNamespace(query_devices=query, InputStream=FakeStream)
"""


def run(model, wav, cancel):
    source = FAKE + Path(__file__).with_name("worker.py").read_text(encoding="utf8")
    command = [sys.executable, "-I", "-u", "-c", source, model, "--microphone", wav]
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
        # A pipe or import deadlock must fail the test instead of hanging CI.
        watchdog = threading.Timer(25, child.stdin.close)
        watchdog.daemon = True
        watchdog.start()
        preview = False
        stopped = False
        events = []
        peak = 0
        for line in child.stdout:
            message = json.loads(line)
            kind = message["event"]
            events.append(kind)
            if kind == "recording" and len(events) == 5:
                assert events == ["runtime", "verifying", "loading", "device", "recording"]
                assert not stopped
            if kind == "recording":
                if cancel:
                    watchdog.cancel()
                    child.stdin.close()
                    child.wait(timeout=5)
                    assert not child.returncode
                    return
                peak = max(peak, message["level"])
                preview |= bool(message["text"])
                if message["seconds"] >= 6 and not stopped:
                    child.stdin.write(b"stop\n")
                    child.stdin.flush()
                    stopped = True
            if kind == "done":
                assert events[:5] == ["runtime", "verifying", "loading", "device", "recording"]
                assert preview and stopped and peak > 0 and message["text"]
                assert events[-2:] == ["transcribing", "done"]
                print(len(events), "events, final:", message["text"])
                # The second mock stream contains only silence. A fresh decoder
                # must not emit the previous utterance, even in a partial.
                child.stdin.write(b"start\n")
                child.stdin.flush()
                assert json.loads(child.stdout.readline())["event"] == "device"
                for _ in range(6):
                    warm = json.loads(child.stdout.readline())
                    assert warm["event"] == "recording" and not warm["text"]
                child.stdin.write(b"stop\n")
                child.stdin.flush()
                for line in child.stdout:
                    warm = json.loads(line)
                    assert not warm.get("text")
                    if warm["event"] == "done":
                        break
                assert warm["event"] == "done"
                print("Warm silent utterance passed")
                watchdog.cancel()
                child.stdin.close()
                child.wait(timeout=5)
                assert not child.returncode
                return
        raise AssertionError(events[-3:])


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("model", type=Path)
    parser.add_argument("synthetic_wav", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        target = Path(temp) / "model"
        try:
            install(io.BytesIO(b"truncated"), target)
        except ValueError:
            assert not target.exists()
        else:
            raise AssertionError("Accepted bad model")
    run(args.model, args.synthetic_wav, cancel=True)
    run(args.model, args.synthetic_wav, cancel=False)
