# To do — speed and quality (19 December 2026)

From the M0 run on the desktop (25 min meeting: transcription 20.8 s,
minutes 9.6 s). Speed is already good, so quality comes first. Suggested
order: Q1, then Q2 + Q3, then Q4.

## Quality

- [x] **Q1. Quality test.** `tools/score`, `quality/` (22 facts and 4
  forbidden for the 25 min meeting, checked against the transcript),
  `run-m0.ps1 -Facts`. First scores: 82 % and 86 %; both minutes give the
  recruitment to the chair instead of Nicolas.
- [ ] **Q2. Glossary of names and words.** Whisper's initial prompt
  (participants, companies, jargon) and the same list in the summary prompt.
  In the app: a per-meeting "Participants / vocabulaire" field and a global
  list. Seen: "Josphine", "Kildekijhart".
- [ ] **Q3. Participants, roles, date and title in the summary prompt.**
  Seen: Marc called both "Président" and "Secrétaire".
- [ ] **Q4. Speakers: Intervenant 1, 2, 3, renamable (diarization)**, on
  both tracks: several people can sit around the laptop's mic. See below.
- [ ] **Q5. Check pass after the minutes**: a second call checks each task
  and decision against the transcript (about 10 s on the 5070 Ti).
  Temperature 0.2–0.3 so two runs give the same minutes.
- [ ] **Q6. Qwen thinking mode on 16 GB cards**: measure with Q1, thinking
  on against off (maybe on for big cards, off for 8 GB). Note (20 Dec):
  `/no_think` does not stop Qwen3.5; until then the M0/M4 runs probably
  thought. Thinking is now really off (empty thinking block, decisions.md
  section 12): re-run the quality test first.
- [ ] **Q7. Filter Whisper's invented phrases** ("Sous-titrage …", "Merci
  d'avoir regardé") and repeated lines on silence or music.
- [ ] **Q8. Echo between the tracks**: without a headset the mic also hears
  the others. Seen on the desktop PC (21 December): the webcam mic gave the
  same sentence as the PC sound, about 0.1 s later. Echo cancellation
  (AEC3) before Whisper written (decisions.md section 15); to check on the
  PC with speakers and with a headset. Later: clean the mic file too, so
  playback has no echo.

## Speed

- [ ] **S1. Transcribe during the recording**: the transcript is ready at
  Stop, only the summary is left.
- [ ] **S2. Flash attention** in whisper.cpp and llama.cpp: faster, less GPU
  memory (8 GB laptop, long meetings). Measure.
- [ ] **S3. Preload the summary model** while transcription finishes, on
  cards with room for both (not 8 GB).
- [ ] **S4. Greedy transcription (beam 1)**: faster, small quality cost;
  only if speed is needed, checked with Q1.

## Q4 — how speaker separation works

1. **Segmentation**: a small model finds where someone speaks and where the
   voice changes (pyannote segmentation-3.0).
2. **Voice fingerprint**: for each piece, a speaker-embedding model turns
   the timbre into a vector (WeSpeaker ResNet34 or 3D-Speaker CAM++).
3. **Clustering**: close vectors are the same person → Intervenant 1, 2, 3.
   The number of speakers is found by a threshold, or given by the user.
4. **Alignment**: each Whisper line gets the speaker who talks most during
   its time span.

In our app, BOTH tracks are separated, each on its own:
- "Moi" (microphone) can be several people sitting around the laptop, not
  only the user. Its speakers are numbered like the others, and can be
  shown as "dans la salle" on the page.
- "Autres" (PC sound) are the people on the call.
- The same voice cannot be on both tracks, except through echo: without a
  headset the mic hears the call from the laptop speakers. A mic speaker
  whose fingerprint matches an "Autres" speaker is echo and is dropped
  (this also covers Q8).
- Optional: the user records a few seconds of their voice once, and is then
  named automatically among the mic speakers.
- Voices far from the laptop's mic are quieter: expect more mistakes there
  than on the call audio.

Later, a voice renamed "Nicolas" can be recognised in the next meetings,
with its fingerprint stored on the PC only.

Rust options (to measure): `sherpa-onnx` 2.0 (official Rust wrapper,
offline diarization, CPU or CUDA), `pyannote-rs`, `speakrs`. Check each
model's licence before shipping.

Limits: people talking at the same time, very similar voices, turns shorter
than about 1 s, poor audio. Expect some mistakes, hence renaming and
merging speakers on the page.
