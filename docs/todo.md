# To do — speed and quality (19 December 2026)

From the M0 run on the desktop (25 min meeting: transcription 20.8 s,
minutes 9.6 s). State on 23 December: Quality and Speed are done and
published (0.1.6), except S3, measured and not worth building. Everyday use:
F1 is published in 0.1.8, F2, F3 and F4 in 0.1.9, F5 to F10 in 0.2.0, F11 to F14, F20 and F21 in 0.3.0, F15 to F19 in 0.4.0. What is left to do is in the beta, at the end.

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
  22 December (decisions.md sections 27 and 28), on
  both tracks: several people can sit around the laptop's mic. The user's own
  voice and voices known from one meeting to the next: B3. See below.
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

## Everyday use (23 December)

From a comparison with other meeting apps (G2's 839 reviews of people who
changed app, TechTarget, Zapier): the core is there, these are missing.

- [x] **F1. Copy and Word export**: done on 23 December (decisions.md section
  30). Published in 0.1.8.
- [x] **F2. Delete a meeting** from the app, and an optional clean-up of old
  audio (off unless asked): done on 23 December (decisions.md section 31).
  Published in 0.1.9.
- [x] **F3. Search inside the meetings**: transcripts and minutes, not only the
  title and date: done on 23 December (decisions.md section 32). Published in 0.1.9.
- [x] **F4. Ask questions about a meeting**, with links to the passages, using
  the summary model already installed: done on 23 December (decisions.md
  section 33). Published in 0.1.9.

From 23 December the user wants the app as rich as possible before trying it at
work after the holidays:

- [x] **F5. Actions of every meeting** on one page, to tick: done on 23 December
  (decisions.md section 34). Published in 0.2.0.
- [x] **F6. Follow-up e-mail, short summary, translated minutes**: done on 23
  December (decisions.md section 35). Published in 0.2.0.
- [x] **F7. Ask a question to all the meetings**, not only one.
- [x] **F8. Notes typed during the recording**, given to the minutes.
- [x] **F9. The user's own templates of minutes**, chosen for each meeting.
- [x] **F10. Folders or labels** to sort the meetings (by client, by project).

F7 to F10: done on 23 December (decisions.md sections 36 and 37). Published in 0.2.0.

Second list, chosen with the user on 24 December, in this order:

- [x] **F11. Do not miss a meeting**: when a call app (Teams, Zoom, Meet...) uses
  the microphone, offer to record.
- [x] **F12. Keyboard shortcuts and an icon near the clock**: start, stop, mark a
  moment without leaving the call.
- [x] **F13. Notification when the minutes are ready.**
  F11 to F13: done on 24 December (decisions.md section 38). Published in 0.3.0.
- [x] **F14. Calendar link**: title and participants from an `.ics` file: done on
  24 December (decisions.md section 40). Published in 0.3.0.
- [x] **F15. Prepare the next meeting**: last decisions and open tasks of a folder.
  Done on 24 December (decisions.md section 41). Published in 0.4.0.
- [x] **F16. Chapters**: a long meeting split by topic, click to play.
  Done on 24 December (decisions.md section 41). Published in 0.4.0.
- [x] **F17. PDF export.**
  Done on 24 December (decisions.md section 42). Published in 0.4.0.
- [x] **F18. Backup** of meetings, notes and settings to a drive.
  Done on 24 December (decisions.md section 42). Published in 0.4.0.
- [x] **F19. Speaking time** of each person.
  Done on 24 December (decisions.md section 42). Published in 0.4.0.
- [x] **F20. Open with Windows** (off by default), so that the reminder works
  without thinking of it.
- [x] **F21. Record while the last meeting is processed**: that one waits, then
  goes on by itself.
  F20 and F21: done on 24 December (decisions.md section 39). Published in 0.3.0.
- [x] **F22. English interface**, and minutes in English: done on 26 December
  (decisions.md section 45). Published in 0.5.0.
- [x] **F23. New icon and new look** of every page: done on 28 December
  (decisions.md section 46). Published in 0.6.0.
- [x] **F24. Choose the AI models** (list signed by us, menus in Réglages, files from a USB
  drive): done on 29 December (decisions.md section 47). Published in 0.7.0.
- [ ] **F25. The exam of a model** before it enters the list: French and English meeting,
  facts found, facts invented, speed, memory. Then the first candidates.
- [x] **F27. Cohere Transcribe 2 as a choice** for the transcription: done on 30 December
  (decisions.md sections 48 and 49). Published in 0.7.0. Whisper stays recommended. Left to try:
  the laptop (8 GB) and a real meeting in English.
- [x] **F28. Nemotron 3 to find who speaks**, with our fingerprints (decisions.md sections 50
  and 51): done on 30 December. Published in 0.8.0. Much better on quick replies, a little
  better on the real recordings. To check in a real meeting: who is « Intervenant 1, 2… ».
- [ ] **F26. Rare: a test meeting without its minutes.** `transcribing_again_goes_on_from_the_transcription`
  (crates/engine/tests/api.rs) waited 20 s for minutes that never came: 2 runs of 14 on 0.6.0,
  then none in 80. Find out whether a real meeting can stay stuck like this.

Left out: live text during the meeting (keeps the graphics card busy during
calls), cloud or a bot that joins calls (everything stays on the PC).

## Q4 — how speaker separation works

1. **Segmentation**: a small model finds where someone speaks and where the
   voice changes (pyannote segmentation 3.0).
2. **Voice fingerprint**: for each turn, a second model turns the timbre into
   a vector (WeSpeaker ResNet34-LM).
3. **Joining**: close fingerprints are the same person over the whole track →
   Intervenant 1, 2, 3. A threshold finds the number of people.
4. **Names**: a voice close enough to one already known takes its name (B3).
5. **Lines**: each Whisper line gets the speaker who talks most during it.

Both run on the processor through `sherpa-onnx`, in `meetingai-voices.exe`.
Each track is separated on its own, after the echo is taken out of the mic:
- "Moi" (microphone) can be several people around the laptop, not only the
  user: they are numbered like the others, with "(salle)" when there is also
  someone on the call.
- "Autres" (PC sound) are the people on the call.

Limits: people talking at the same time, very similar voices, very short
replies, poor audio, voices far from the mic. Expect some mistakes, hence
renaming and merging speakers on the page.

## Beta (from 22 December, two weeks of real meetings)

The user cannot test before going back to work after the holidays: the checks
below wait until then, and the two weeks of real meetings start then.

- [x] **B1. Two people under one name** (8 min recording of 22 December): each
  turn has its own fingerprint (decisions.md section 28). Published in 0.1.5.
- [ ] **B2. « Merci. » on a silent microphone** (same recording, 02:34):
  probably invented by Whisper, to confirm with the user. Not a phrase to remove
  everywhere: people do say it.
- [x] **B3. The user's own voice, and voices known from one meeting to the
  next** (decisions.md section 29). Published in 0.1.6.
- [x] **B8. « Transcrire à nouveau »** on a finished meeting: done on 23 December
  (end of section 29). Published in 0.1.7.

To check with the installed app:
- [x] **B4. Update to 0.1.6**: done on 23 December, from 0.1.4, no error in the log.
- [x] **B9. Update to 0.1.8**: done on 23 December, from 0.1.6, no error in the
  log.
- [ ] **B5. Record the user's voice** in Réglages with their own microphone.
- [ ] **B6. Transcribe the 22 December 22:50 recording again** (B8, or import its
  `_speaker.opus`): the two men must have different names (checks B1).
- [ ] **B7. A real meeting with several people**: log, names, minutes; then a
  second one with the same people, to see that they are recognised (checks B3).
  Also not checked: the same person on two microphones, very similar voices.
- [ ] **B10. Copy and Word export (F1)**: paste into an e-mail or Word, and save
  with « Exporter en Word ».
- [x] **B11. Speed of an answer (F4)** with the graphics card free: measured on 23
  December, 1 to 2 s and 2.6 s to load the model (39 to 86 s while a game held
  most of the card). No need to keep the model loaded.
- [ ] **B12. With 0.1.9: delete, search and ask on real meetings** (F2, F3, F4).
- [ ] **B13. After the holidays: actions, texts, questions to all, notes, templates
  and folders on real meetings** (F5 to F10).
- [ ] **B14. A real Teams or Zoom call** (F11 to F13): the reminder and its
  « Enregistrer » button, the menu near the clock, a click on « Le compte-rendu
  est prêt ».
- [ ] **B15. A real calendar export** (F14), and two meetings in a row (F21).
- [ ] **B16. « Ouvrir au démarrage de Windows »** (F20): tick it and restart the PC.
- [ ] **B17. Backup to a real external drive** (F18), and « Restaurer » from it.
- [ ] **B18. Chapters and preparation** (F15, F16) on real meetings of an hour or more.
- [ ] **B19. A real meeting in English** (F22), with « Langue parlée » on English or
  automatic detection: only a made-up conversation, read by one Windows voice, was tried.
