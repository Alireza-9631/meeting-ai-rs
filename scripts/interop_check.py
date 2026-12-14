"""Checks that the Rust core and the Python app share meetings both ways.

Run with the Python app's interpreter (it imports `meetingai.core`):

    <meeting-ai>/.venv/Scripts/python.exe scripts/interop_check.py \
        --python-app <meeting-ai> --cli target/debug/examples/core_cli(.exe)

Build the CLI first: cargo build -p meetingai-core --example core_cli
Works in a temporary folder; touches no real meeting and no settings.
On Windows it also proves the two lock styles (msvcrt byte lock in Python,
LockFileEx in Rust) see each other.
"""

import argparse
import json
import os
import subprocess
import sys
import tempfile
import time

ap = argparse.ArgumentParser()
ap.add_argument("--python-app", required=True)
ap.add_argument("--cli", required=True)
args = ap.parse_args()
sys.path.insert(0, os.path.abspath(args.python_app))

from meetingai.core import config, editing, library  # noqa: E402
from meetingai.core import session as S  # noqa: E402

CLI = os.path.abspath(args.cli)
failures = []


def rust(*a):
    out = subprocess.run([CLI, *map(str, a)], capture_output=True, text=True,
                         encoding="utf-8", check=True).stdout
    return json.loads(out)


def check(name, ok, detail=""):
    print(("ok    " if ok else "FAIL  ") + name + (f"  ({detail})" if not ok and detail else ""))
    if not ok:
        failures.append(name)


def py_list(root):
    return library.meetings(root)


SEGS = [{"start": 1.0, "end": 2.5, "speaker": "Moi", "text": "Bonjour à tous"},
        {"start": 3.0, "end": 4.0, "speaker": "Autres", "text": "Salut"},
        {"start": 65.0, "end": 66.0, "speaker": "Moi", "text": "On commence"}]
TEXT = "[00:01] Moi: Bonjour à tous\n[00:03] Autres: Salut\n[01:05] Moi: On commence\n"

with tempfile.TemporaryDirectory() as root:
    # ------------------------------------------------ Python makes, Rust reads
    s = S.Session.create(root, "meeting", "2026-01-02_03-04-05")
    with open(os.path.join(s.folder, "meeting_2026-01-02_03-04-05_speaker.opus"), "wb") as f:
        f.write(b"S" * 600)
    s.save_transcript(TEXT, SEGS)
    s.save_minutes("Compte-rendu\n", truncated=True)
    s.update(state="summarized", active=None, marks=[12.5], title="Réunion")
    s.release()
    s2 = S.Session.create(root, "meeting", "2026-01-03_00-00-00")   # interrupted
    with open(os.path.join(s2.folder, "x_mic.flac"), "wb") as f:
        f.write(b"M" * 900)
    s2.release()
    mid = os.path.basename(s.folder)

    keys = ("id", "ts", "status", "title", "size", "marks", "has_text", "has_minutes", "next_stage")
    py = [{k: m[k] for k in keys} for m in py_list(root)]
    rs = [{k: m[k] for k in keys} for m in rust("list", root)]
    check("Rust lists the Python meetings like Python does", py == rs, f"{py} != {rs}")

    v = rust("view", root, mid)
    py_s = library.find(root, mid)
    check("same segments", v["segments"] == editing.segments(py_s))
    check("same revision", v["rev"] == editing.revision(py_s), f"{v['rev']} vs {editing.revision(py_s)}")
    check("same tracks", v["tracks"] == editing.tracks(py_s))

    # ------------------------------------------------ Rust edits, Python reads
    v = rust("speaker", root, mid, v["rev"], "Moi", "Alireza")
    v = rust("texts", root, mid, v["rev"], "Bonjour", "Salut ça va", "On y va")
    v = rust("minutes", root, mid, v["rev"], "Points clés\n- un")
    v = rust("title", root, mid, "Point hebdo")
    py_s = library.find(root, mid)
    segs = editing.segments(py_s)
    check("Python reads the Rust edits",
          [(g["speaker"], g["text"]) for g in segs]
          == [("Alireza", "Bonjour"), ("Autres", "Salut ça va"), ("Alireza", "On y va")])
    check("Python sees the same text", py_s.transcript()[0] == v["transcript"])
    check("minutes kept 'truncated'", json.load(open(os.path.join(py_s.folder, S.MINUTES), encoding="utf-8"))["truncated"] is True)
    check("Python sees the title", py_s.data.get("title") == "Point hebdo")
    check("revision still the same in both", v["rev"] == editing.revision(py_s))
    check("original kept for Python", os.path.exists(os.path.join(py_s.folder, "transcript.original.json")))

    # Python edits after Rust, with Rust's revision
    try:
        editing.rename_speaker(py_s, "Autres", "Sara", v["rev"])
        check("Python accepts Rust's revision", True)
    except editing.EditError as e:
        check("Python accepts Rust's revision", False, e.code)
    check("Rust reads Python's edit", rust("view", root, mid)["speakers"] == ["Alireza", "Sara"])

    # ----------------------------------------------------------------- locks
    held = library.find(root, mid)
    assert held.claim()
    check("Rust sees Python's lock (busy)", rust("title", root, mid, "x") == "busy")
    held.release()
    busy = library.find(root, os.path.basename(s2.folder))          # interrupted one
    assert busy.claim()
    check("Rust lists a locked unfinished meeting as working",
          [m["status"] for m in rust("list", root) if m["id"] == os.path.basename(s2.folder)] == ["working"])
    busy.release()
    check("... and as interrupted once free",
          [m["status"] for m in rust("list", root) if m["id"] == os.path.basename(s2.folder)] == ["interrupted"])
    p = subprocess.Popen([CLI, "hold", root, mid, "3"], stdout=subprocess.PIPE, text=True)
    first = p.stdout.readline().strip()
    other = library.find(root, mid)
    check("Python sees Rust's lock", first == "HELD" and not other.claim())
    p.wait()
    check("lock free once Rust exits", other.claim())
    other.release()

    # -------------------------------------------------- Rust makes, Python reads
    rid = rust("create", root)
    r = library.find(root, rid)
    check("Python reads a Rust session", r is not None and r.state == "recorded" and r.audio()["mic"])
    check("Python lists it", rid in [m["id"] for m in py_list(root)])

    # -------------------------------------------------------------- settings
    cfg = os.path.join(root, "config.json")
    c = config.defaults()
    c.update(name_me="Ali", beam_size=3, mic_label="Jabra", custom_py={"x": 1})
    config.save(cfg, c)
    check("Rust reads Python settings without warning", rust("config", cfg) is None)
    back, warn = config.load(cfg)
    check("Python reads Rust-saved settings, nothing lost", warn is None and back == c,
          f"{warn} {[(k, c.get(k), back.get(k)) for k in set(c) | set(back) if c.get(k) != back.get(k)]}")

print("\nALL OK" if not failures else f"\n{len(failures)} FAILED")
sys.exit(1 if failures else 0)
