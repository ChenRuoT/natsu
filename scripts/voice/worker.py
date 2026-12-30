"""Private, one-utterance worker. No audio files, logs, network or provider APIs."""
import hashlib
import json
import os
from pathlib import Path
import queue
import sys
import threading
import time

HASHES = {
    "decoder.onnx": "fd2ac10c5936a1411f7a68e669e8cfec882b17791dd2ca44ab9baf69bb8ab855",
    "encoder.int8.onnx": "7cbe8ee82e9124b30f7b4ca3df0d35b1e72ab7d45feed4143119b173e674de4e",
    "joiner.int8.onnx": "82e88dad29301e29144565cd3b7347fa163f07ddb30ea60346b7c4c536adf4ba",
    "tokens.txt": "ad0df596d9cc60c90795409549ccf7d1c4f901bdc060dd6b2b067d9ef2fddfaf",
}


def emit(event, **fields):
    print(json.dumps(dict(event=event, **fields)), flush=True)


class XAsr:
    def __init__(self, directory):
        import sherpa_onnx

        for name, expected in HASHES.items():
            with (directory / name).open("rb") as data:
                if hashlib.file_digest(data, "sha256").hexdigest() != expected:
                    raise ValueError(name)
        self.engine = sherpa_onnx.OnlineRecognizer.from_transducer(
            tokens=str(directory / "tokens.txt"),
            encoder=str(directory / "encoder.int8.onnx"),
            decoder=str(directory / "decoder.onnx"),
            joiner=str(directory / "joiner.int8.onnx"),
            num_threads=2,
        )
        self.stream = self.engine.create_stream()

    def decode(self):
        while self.engine.is_ready(self.stream):
            self.engine.decode_stream(self.stream)
        return self.engine.get_result(self.stream).strip()

    def feed(self, rate, samples):
        self.stream.accept_waveform(rate, samples)
        return self.decode()

    def finish(self, rate):
        import numpy as np

        self.stream.accept_waveform(rate, np.zeros(rate, dtype=np.float32))
        self.stream.input_finished()
        return self.decode()


def capture(engine, stopped):
    import numpy as np
    import sounddevice as sd

    blocks = queue.Queue(maxsize=40)
    failed = threading.Event()

    def callback(data, frames, timing, status):
        if status or blocks.full():
            failed.set()
            raise sd.CallbackAbort
        blocks.put_nowait(data[:, 0].copy())

    rate = int(sd.query_devices(kind="input")["default_samplerate"])
    elapsed = 0
    with sd.InputStream(samplerate=rate, channels=1, dtype="float32",
                        blocksize=rate // 20, callback=callback):
        start = time.monotonic()
        emit("recording", seconds=0, level=0, text="")
        while not stopped.is_set() and time.monotonic() - start < 300:
            samples = blocks.get(timeout=2)
            if failed.is_set():
                raise RuntimeError("Audio overflow")
            elapsed += len(samples)
            text = engine.feed(rate, samples)
            level = min(1., float(np.sqrt(np.mean(samples ** 2))) * 8)
            emit("recording", seconds=elapsed // rate, level=level, text=text)
    emit("transcribing")
    while not blocks.empty():
        engine.feed(rate, blocks.get_nowait())
    return rate


def main():
    stopped = threading.Event()

    def control():
        # The parent keeps stdin open through finalization. EOF also covers
        # a terminated Windows venv launcher whose child is still running.
        for command in sys.stdin:
            if command.strip() == "stop":
                stopped.set()
            else:
                break
        os._exit(0)

    threading.Thread(target=control, daemon=True).start()
    error = "model"
    try:
        engine = XAsr(Path(sys.argv[1]))
        if stopped.is_set():
            return
        error = "device"
        rate = capture(engine, stopped)
        error = "decode"
        emit("done", text=engine.finish(rate))
    except Exception:
        emit("error", reason=error)


if __name__ == "__main__":
    main()
    # All output is flushed. Avoid finalizing a blocked daemon stdin reader.
    os._exit(0)
