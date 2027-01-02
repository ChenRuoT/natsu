"""Private, local dictation worker. No audio files, logs, network or provider APIs."""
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

        emit("verifying")
        for name, expected in HASHES.items():
            with (directory / name).open("rb") as data:
                if hashlib.file_digest(data, "sha256").hexdigest() != expected:
                    raise ValueError(name)
        emit("loading")
        self.engine = sherpa_onnx.OnlineRecognizer.from_transducer(
            tokens=str(directory / "tokens.txt"),
            encoder=str(directory / "encoder.int8.onnx"),
            decoder=str(directory / "decoder.onnx"),
            joiner=str(directory / "joiner.int8.onnx"),
            num_threads=2,
        )
        self.stream = None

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
    emit("device")
    if sys.argv[2:] == ["--mock"]:
        # Never load PortAudio on the diagnostic path.
        emit("recording", seconds=0, level=0, text="")
        for _ in range(100):
            if stopped.wait(.05):
                emit("transcribing")
                return 16000
            engine.feed(16000, np.zeros(800, dtype=np.float32))
            emit("recording", seconds=0, level=0, text="")
        raise TimeoutError()
    if sys.argv[2:] != ["--microphone"]:
        raise ValueError("Explicit device selection required")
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


def commands():
    if sys.platform != "win32":
        yield from sys.stdin
        return

    # A blocking CRT read holds the stdin descriptor lock. Loading NumPy's
    # native extension can need that lock. Only read bytes already in the pipe.
    import ctypes
    import msvcrt

    pipe = ctypes.c_void_p(msvcrt.get_osfhandle(0))
    available = ctypes.c_ulong()
    pending = b""
    while ctypes.windll.kernel32.PeekNamedPipe(
        pipe, None, 0, None, ctypes.byref(available), None
    ):
        if not available.value:
            time.sleep(.02)
            continue
        chunk = os.read(0, min(available.value, 128))
        if not chunk:
            return
        pending += chunk
        while b"\n" in pending:
            line, pending = pending.split(b"\n", 1)
            yield line.decode("ascii")


def main():
    stopped = threading.Event()
    resume = threading.Event()

    def control():
        # The parent keeps stdin open through finalization. EOF also covers
        # a terminated Windows venv launcher whose child is still running.
        try:
            for command in commands():
                if command.strip() == "stop":
                    stopped.set()
                elif command.strip() == "start":
                    stopped.clear()
                    resume.set()
                else:
                    break
        finally:
            os._exit(0)

    threading.Thread(target=control, daemon=True).start()
    error = "runtime"
    try:
        emit("runtime")
        import numpy
        import sherpa_onnx
        error = "model"
        engine = XAsr(Path(sys.argv[1]))
        while True:
            # Keep only the recognizer. Each request owns a new decoder,
            # input stream and audio queue. Done is the handoff boundary.
            error = "decode"
            engine.stream = engine.engine.create_stream()
            error = "device"
            rate = capture(engine, stopped)
            error = "decode"
            text = engine.finish(rate)
            engine.stream = None
            emit("done", text=text)
            del text
            resume.wait()
            resume.clear()
    except Exception:
        emit("error", reason=error)


if __name__ == "__main__":
    main()
    # All output is flushed. Avoid finalizing a blocked daemon stdin reader.
    os._exit(0)
