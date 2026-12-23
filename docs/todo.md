# To do — speed and quality (19 December 2026)

From the M0 run on the desktop (25 min meeting: transcription 20.8 s,
minutes 9.6 s). Speed is already good, so quality comes first. Suggested
order: Q1, then Q2 + Q3, then Q4.

## Quality

- [x] **Q1. Quality test.** `tools/score`, `quality/` (22 facts and 4
  forbidden for the 25 min meeting, checked against the transcript),
  `run-m0.ps1 -Facts`. First scores: 82 % and 86 %; both minutes give the
  recruitment to the chair instead of Nicolas.
- [x] **Q2. Glossary of names and words**: done on 22 December, for the
  minutes only; given to Whisper, the names made it skip and invent text
  (decisions.md section 20). First idea: Whisper's initial prompt
  (participants, companies, jargon) and the same list in the summary prompt.
  In the app: a per-meeting "Participants / vocabulaire" field and a global
  list. Seen: "Josphine", "Kildekijhart".
- [x] **Q3. Participants, roles, date and title in the summary prompt**: done
  on 22 December, no more mistakes about people in five seeds (section 20).
  Seen: Marc called both "Président" and "Secrétaire".
- [x] **Q4. Speakers: Intervenant 1, 2, 3, renamable (diarization)**: done on
  22 December (decisions.md section 27). Later: the user's own voice, and voices
  known from one meeting to the next. On
  both tracks: several people can sit around the laptop's mic. See below.
- [x] **Q5. Check pass after the minutes**: done on 22 December, as two drafts
  merged, on a graphics card only: 1 to 3 points more, fewer mistakes, 13 to
  25 s more (decisions.md section 21). The
  check itself does little. First idea: a second call checks each task
  and decision against the transcript (about 10 s on the 5070 Ti).
  Temperature 0.2–0.3 so two runs give the same minutes.
- [x] **Q6. Qwen thinking mode on 16 GB cards**: measured on 22 December,
  stays OFF on every card. Five seeds each on the 25 min meeting: off
  16–21 facts of 22 (mean 83 %) in about 10 s, on 11–14 (mean 55 %) in
  29–52 s (decisions.md section 18). One run proves little: the same
  settings give 73 to 95 % depending on the seed, so compare Q2, Q3 and Q5
  over five seeds.
- [x] **Q7. Filter Whisper's invented phrases** ("Sous-titrage …", "Merci
  d'avoir regardé") and repeated lines on silence or music: done on 22
  December (`crates/transcribe/src/clean.rs`, decisions.md section 19).
  Add a phrase to its list when a real meeting shows a new one.
- [x] **Q8. Echo between the tracks**: without a headset the mic also hears
  the others. Echo cancellation (AEC3) before Whisper, tried on the PC on
  speakers and with a headset (decisions.md section 15).
- [x] **Q9. Playback without echo**: done on 22 December (decisions.md
  section 26). Was: the files keep the echo (only Whisper's
  copy is cleaned); write a cleaned mic file too, if playback needs it.

## Speed

- [x] **S1. Transcribe during the recording**: done on 22 December (decisions.md
  section 24), 13 s left instead of 47 for two tracks of 25 min. Was: ready at
  Stop, only the summary is left.
- [x] **S2. Flash attention**: already on in both engines, measured on
  22 December (decisions.md section 22): transcription 25 % faster with it,
  nothing to change. Was: in whisper.cpp and llama.cpp, faster, less GPU
  memory (8 GB laptop, long meetings). Measure.
- [ ] **S3. Preload the summary model**: measured on 22 December, not built:
  saves only 2.5 s (decisions.md section 23). Idea: while transcription finishes, on
  cards with room for both (not 8 GB).
- [x] **S4. Greedy transcription (beam 1)**: done with S1 (section 24), as good
  as beam 2 within the noise and always repeatable. Was: small quality cost;
  only if speed is needed, checked with Q1.

- [x] **S5. Warn when another program fills the graphics card**: done on
  22 December (decisions.md section 25). Was: with a game
  holding about 11 GB of 16, the minutes took 450 s instead of 9 s and the
  app said nothing. Check the free GPU memory before loading the model.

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

## Beta (from 22 December)

- [x] **B1. Two people under one name** (8 min recording of 22 December): each
  turn has its own fingerprint (decisions.md section 28). Published in 0.1.5 on
  23 December; still to check on a real meeting.
- [ ] **B2. « Merci. » on a silent microphone** (same recording, 02:34):
  probably invented by Whisper, to confirm with the user. Not a phrase to remove
  everywhere: people do say it.
- [x] **B3. The user's own voice, and voices known from one meeting to the
  next**: done on 23 December (decisions.md section 29). Published in 0.1.6; the
  user's voice is still to try with their microphone.
