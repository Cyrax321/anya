"""macOS speech-output compatibility for Anya's private voice environment.

Keep sounddevice for microphone capture; play synthesized speech with afplay.
"""
import atexit
import os
import subprocess
import sys
import tempfile
import threading


def install():
    if sys.platform != 'darwin' or not sys.argv[0].endswith('worker.py'):
        return
    import sounddevice as sd
    import soundfile as sf
    lock = threading.RLock()
    active = [None, None]

    def stop(ignore_errors=True):
        with lock:
            process, path = active
            active[:] = [None, None]
            if process and process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
            if path:
                try:
                    os.unlink(path)
                except FileNotFoundError:
                    pass

    def wait(ignore_errors=True):
        with lock:
            process = active[0]
        if process:
            code = process.wait()
            if code not in (0, -15, -9):
                raise RuntimeError('Native Mac audio playback failed with status %s' % code)

    def play(data, samplerate=None, mapping=None, blocking=False, loop=False, **kwargs):
        stop()
        fd, path = tempfile.mkstemp(prefix='anya-speech-', suffix='.wav')
        os.close(fd)
        try:
            sf.write(path, data, int(samplerate or 24000), subtype='PCM_16')
            with lock:
                active[:] = [subprocess.Popen(['/usr/bin/afplay', path], stdin=subprocess.DEVNULL,
                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL), path]
            if blocking:
                wait()
        except Exception:
            try:
                os.unlink(path)
            except FileNotFoundError:
                pass
            raise

    sd.play, sd.wait, sd.stop = play, wait, stop
    atexit.register(stop)
