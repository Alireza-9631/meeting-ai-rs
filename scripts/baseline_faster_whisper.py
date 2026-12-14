# -*- coding: utf-8 -*-
"""M0 reference: today's engine (faster-whisper) on the same meeting.

Run it with the Python app's own environment, so it measures exactly what the
app does today:

    ..\\Meeting-AI\\.venv\\Scripts\\python.exe scripts\\baseline_faster_whisper.py ^
        --model ..\\Meeting-AI\\models\\whisper\\small --session <meeting folder> ^
        --out results\\fw-small-gpu

Writes <out>.txt (same format as asr-bench) and <out>.json (timings).
Settings mirror the app's defaults (meetingai/core/settings.py).
"""

import argparse
import glob
import json
import os
import sys
import time


def tracks(session):
    out = []
    for speaker, end in (("Autres", "_speaker"), ("Moi", "_mic")):
        found = sorted(p for p in glob.glob(os.path.join(session, "*" + end + ".*"))
                       if os.path.getsize(p) > 512)
        if found:
            out.append((speaker, found[-1]))
    return out


def gpu_dll_paths():
    """Same as the Python app (meetingai/asr/gpu.py): cuBLAS 12 comes from the
    torch package (requirements-gpu.txt). Without this, CUDA runs fail with
    "cublas64_12.dll is not found". Uses find_spec: importing torch is slow."""
    import importlib.util
    import os
    spec = importlib.util.find_spec("torch")
    if not spec or not spec.origin:
        print("[warn] torch not installed in this venv: no cuBLAS for the GPU "
              "(install requirements-gpu.txt in the Python app)")
        return
    torch_dir = os.path.dirname(spec.origin)
    dirs = [os.path.join(torch_dir, "lib")]
    nv = os.path.join(os.path.dirname(torch_dir), "nvidia")
    for root, _d, _f in os.walk(nv):
        if root.endswith("bin"):
            dirs.append(root)
    for d in dirs:
        if os.path.isdir(d):
            if hasattr(os, "add_dll_directory"):
                os.add_dll_directory(d)
            os.environ["PATH"] = d + os.pathsep + os.environ["PATH"]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--model", required=True, help="faster-whisper model folder")
    ap.add_argument("--session", required=True)
    ap.add_argument("--language", default="fr")
    ap.add_argument("--beam", type=int, default=2)
    ap.add_argument("--cpu", action="store_true")
    ap.add_argument("--out", default="results/fw")
    a = ap.parse_args()

    if not a.cpu and sys.platform == "win32":
        gpu_dll_paths()
    from faster_whisper import WhisperModel
    from faster_whisper.audio import decode_audio as fw_decode

    def decode_audio(path, sampling_rate):
        try:
            return fw_decode(path, sampling_rate=sampling_rate)
        except TypeError:
            # PyAV newer than faster-whisper expects: decode it here
            import av
            import numpy as np
            with av.open(path) as c:
                r = av.AudioResampler(format="flt", layout="mono", rate=sampling_rate)
                return np.concatenate([f.to_ndarray()[0] for fr in c.decode(audio=0)
                                       for f in r.resample(fr)]).astype(np.float32)

    t0 = time.perf_counter()
    if a.cpu:
        model = WhisperModel(a.model, device="cpu", compute_type="int8")
    else:
        model = WhisperModel(a.model, device="cuda", compute_type="float16")
    load = time.perf_counter() - t0

    segs, report = [], []
    for speaker, path in tracks(a.session):
        t = time.perf_counter()
        audio = decode_audio(path, sampling_rate=16000)
        dec = time.perf_counter() - t
        t = time.perf_counter()
        it, _ = model.transcribe(
            audio, language=None if a.language == "auto" else a.language,
            beam_size=a.beam, word_timestamps=True, vad_filter=True,
            vad_parameters=dict(min_silence_duration_ms=500, threshold=0.5,
                                speech_pad_ms=200),
            temperature=0.0, condition_on_previous_text=False,
            no_speech_threshold=0.6, log_prob_threshold=-1.0,
            compression_ratio_threshold=2.4, repetition_penalty=1.2)
        # same line splitting as the app: a new line after 1.5 s of silence
        txt, st, en, n = "", 0.0, 0.0, 0
        for s in it:
            for w in s.words or ():
                if txt and w.start - en > 1.5:
                    segs.append(dict(start=st, end=en, speaker=speaker, text=txt.strip()))
                    txt, n = "", n + 1
                if not txt:
                    st = w.start
                txt += w.word
                en = w.end
        if txt.strip():
            segs.append(dict(start=st, end=en, speaker=speaker, text=txt.strip()))
            n += 1
        sec = len(audio) / 16000
        took = time.perf_counter() - t
        report.append(dict(speaker=speaker, file=path, audio_seconds=sec,
                           decode_seconds=dec, transcribe_seconds=took,
                           realtime_factor=sec / max(took, 1e-9), segments=n))
        print(f"{speaker}: {sec:.0f}s in {took:.1f}s ({sec / max(took, 1e-9):.2f}x real time)")

    segs.sort(key=lambda s: s["start"])
    total = time.perf_counter() - t0
    longest = max((r["audio_seconds"] for r in report), default=0)
    os.makedirs(os.path.dirname(a.out) or ".", exist_ok=True)
    with open(a.out + ".txt", "w", encoding="utf-8") as f:
        for s in segs:
            t = int(s["start"])
            f.write(f"[{t // 60:02d}:{t % 60:02d}] {s['speaker']}: {s['text']}\n")
    with open(a.out + ".json", "w", encoding="utf-8") as f:
        json.dump({"report": dict(engine="faster-whisper (Python app)",
                                  gpu_used=not a.cpu, model=a.model,
                                  language=a.language, beam=a.beam,
                                  load_seconds=load, total_seconds=total,
                                  audio_seconds=longest,
                                  realtime_factor=longest / max(total, 1e-9),
                                  tracks=report),
                   "segments": segs}, f, ensure_ascii=False, indent=2)
    print(f"done: {longest:.0f}s of meeting in {total:.1f}s -> {a.out}.txt")


if __name__ == "__main__":
    main()
