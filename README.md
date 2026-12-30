<img src="ui/icon.svg" alt="" width="96" height="96">

# Meeting AI

**Records your meetings, writes down who said what, and drafts the minutes. Everything runs on your own PC.**

[![Latest release](https://img.shields.io/github/v/release/Alireza-9631/meeting-ai-rs)](https://github.com/Alireza-9631/meeting-ai-rs/releases/latest)
[![CI](https://github.com/Alireza-9631/meeting-ai-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/Alireza-9631/meeting-ai-rs/actions/workflows/ci.yml)
[![Support on Ko-fi](https://img.shields.io/badge/Ko--fi-Support%20this%20project-FF5E5B?logo=ko-fi&logoColor=white)](https://ko-fi.com/alireza74353)

[**Download for Windows**](https://github.com/Alireza-9631/meeting-ai-rs/releases/latest) ·
[**Support the project on Ko-fi**](https://ko-fi.com/alireza74353) ·
[En français](#en-français)

![A meeting in Meeting AI: minutes, chapters and transcript](docs/images/meeting.png)

*A made-up meeting, in the English interface.*

Meeting AI is a Windows app written in Rust. It records your microphone and the
sound of the PC as two separate tracks, so it works with Teams, Zoom, Meet or
any other call app, and with people sitting around the table. No bot joins the
call. When you stop, it transcribes the meeting, tells the voices apart and
writes the minutes with AI models that run on your NVIDIA graphics card: no
account, no subscription, no cloud service.

**The app is in English and in French.** The language of the screen and the language
of the minutes are two separate settings. It is a beta: check the minutes before you
send them.

## What it does

**Record**
- Microphone and PC sound on two tracks, with pause and marked moments.
- A reminder when a call app starts using the microphone, keyboard shortcuts, and
  an icon near the clock.
- Notes typed during the meeting, used for the minutes.
- Title and participants taken from a calendar file (`.ics`).
- Import of an existing audio file.
- A recording that was interrupted can be picked up again.

**Transcribe**
- Whisper large-v3-turbo, starting while you are still recording. Cohere Transcribe 2 can be chosen instead.
- AI models are chosen in the settings; a model file can be added from a USB drive.
- People are told apart, can be renamed, and can be recognised in later meetings.
- Echo from the speakers is removed before transcription.
- Text can be corrected; click a line to listen to it.

**Write the minutes**
- Decisions, tasks with owner and deadline, and open points, with Qwen3.5-9B.
- Your own templates and a list of names and words to spell correctly.
- Follow-up e-mail, short summary and translated minutes.
- Chapters for longer meetings, and speaking time for each person.

**Find things again**
- Search in every transcript and all minutes.
- Ask a question about one meeting or all of them, with links to the passages.
- One page with the tasks of every meeting.
- Folders by client or project, and preparation of the next meeting from the last ones.

**Keep and share**
- Export to Word and PDF, or copy.
- Backup to a folder or an external drive, and restore.

## Privacy

Recordings, transcripts and minutes stay on your PC. The app goes online for two
things only: downloading the AI models from Hugging Face, and looking for a new
version on this GitHub page. No meeting content is sent in either case.

Backups are plain copies, not encrypted: keep the drive somewhere safe. Depending
on your country and your company, you may need everyone's consent before
recording. Please ask first.

## What you need

| | |
|---|---|
| System | Windows 10 (1809 or newer) or Windows 11, 64-bit |
| Graphics card | NVIDIA RTX 20 or newer (GTX 16 also starts, see below) |
| Graphics memory | 8 GB is the target, but only 16 GB is tested so far; less than 8 GB (all GTX 16 cards) is likely too little for the minutes |
| NVIDIA driver | 580 or newer |
| Disk | about 8 GB for the app and its models |
| Other | Microsoft Edge WebView2, already part of most Windows PCs |

On an RTX 5070 Ti, a 25-minute meeting was transcribed in about 20 seconds and a
draft of the minutes written in about 10.

## Install

1. Download `MeetingAI-rs-Setup-x.y.z.exe` from the
   [latest release](https://github.com/Alireza-9631/meeting-ai-rs/releases/latest).
2. Run it. No administrator rights are needed. The installer is **not
   code-signed**, so Windows SmartScreen may warn you about an unknown publisher.
   You can compare the file with the SHA-256 given in the release notes.
3. At the first start, the app helps you choose your microphone and downloads the
   AI models (about 6.6 GB, once).

New versions are offered inside the app. Each one is signed, checked before it is
used, and undone automatically if it does not start.

The `.zip` and `latest.json` files of a release are for these updates: you do not
need to download them.

## Known limits

- Windows and NVIDIA only.
- Voices can be mixed up when people talk at the same time, sound alike or are
  far from the microphone. Speaking time depends on this too.
- AI makes mistakes: in our test meeting, some tasks went to the wrong person.
- The backup runs only when you start it.

## Support the project

Meeting AI is free to download. If it saves you time, you can help its
development with a donation:

### [☕ ko-fi.com/alireza74353](https://ko-fi.com/alireza74353)

Reporting a problem in the
[issues](https://github.com/Alireza-9631/meeting-ai-rs/issues) helps too. Please
do not attach real recordings, transcripts or minutes: issues are public.

## En français

**Meeting AI enregistre vos réunions, les transcrit en séparant les voix et
rédige le compte-rendu, entièrement sur votre PC.**

- Micro et son du PC enregistrés séparément : Teams, Zoom, Meet ou réunion en salle.
- Compte-rendu avec décisions, actions, responsables et échéances ; chapitres et
  temps de parole.
- Recherche et questions sur toutes vos réunions, export Word et PDF, sauvegarde.
- Aucun contenu de réunion n'est envoyé sur Internet : seuls le téléchargement des
  modèles d'IA et la recherche de mises à jour utilisent la connexion.

Il faut Windows 10 ou 11 et une carte NVIDIA (GTX 16, RTX 20 ou plus récente,
pilote 580 ou plus). [Téléchargez l'installateur](https://github.com/Alireza-9631/meeting-ai-rs/releases/latest),
puis laissez l'appli télécharger ses modèles (environ 6,6 Go) au premier
démarrage. L'installateur n'étant pas signé, Windows peut afficher un
avertissement.

L'appli existe en français et en anglais. C'est une version bêta : relisez le compte-rendu avant de l'envoyer, et demandez
l'accord des participants avant d'enregistrer.

Licence : logiciel libre sous [AGPL 3](LICENSE), gratuit à la maison et au travail.
Pour utiliser le code dans un produit à code fermé, il faut une
[licence commerciale payante](LICENSE-COMMERCIAL.md).

**Pour soutenir le projet : [ko-fi.com/alireza74353](https://ko-fi.com/alireza74353). Merci !**

## For developers

| path | what it is |
|---|---|
| `crates/app`, `ui/` | the Tauri window and its page |
| `crates/engine` | the engine without a window: recording, transcription, minutes, questions |
| `crates/core` | meetings on disk, settings, editing, search, backup |
| `crates/recorder`, `crates/audio` | two-track recording (WASAPI), import, decoding, Opus |
| `crates/transcribe`, `crates/whisper` | transcription rules, and whisper.cpp |
| `crates/asr` | the `meetingai-asr` program: Cohere Transcribe 2, with transcribe.cpp |
| `crates/speakers` | telling voices apart (sherpa-onnx), in its own program |
| `crates/turns` | who speaks when (Nemotron 3 Diarization, transcribe.cpp), in its own program |
| `crates/summary`, `crates/llama` | minutes and questions, and llama.cpp in its own program |
| `crates/update`, `crates/launcher` | signed updates with rollback |
| `tools/`, `scripts/`, `installer/` | quality score, release tools, installer |

```sh
cargo test --workspace --exclude meetingai     # no graphics card needed
node --test ui/tests/markdown.test.js
cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings
cargo run -p engine --example page             # the page in a browser, with fake devices and models
```

```powershell
.\scripts\run-app.ps1                          # builds the app with CUDA and starts it
```

Windows set-up: [docs/setup-windows.md](docs/setup-windows.md). Design decisions
and measurements: [docs/decisions.md](docs/decisions.md). To do:
[docs/todo.md](docs/todo.md).

## Licence

Copyright (C) 2026 Alireza. Meeting AI is **open source**, under the
[GNU Affero General Public License, version 3](LICENSE), with an
[exception for the NVIDIA and WebView2 libraries](COPYRIGHT.md).

- **The app is free at home and at work.**
- **The code is free to use, change and share.** If you distribute your version, or
  let others use it over a network, you must offer them its source code under the
  same licence.
- **To use the code in a closed-source product, you need a
  [paid commercial licence](LICENSE-COMMERCIAL.md).**

This is a summary; the licence text is what counts. The libraries and AI models
used keep their own licences, listed in `THIRD-PARTY-NOTICES.txt` in the installed
app and in [licences/](licences/).
