# Meeting AI (Rust) — contexte pour Claude

Réécriture en Rust de Meeting AI (dépôt Python `Meeting-AI`, branche
`phase1-foundation`, qui reste le produit jusqu'à M7). L'appli enregistre une
réunion (micro = « Moi », son du PC = « Autres »), la transcrit et rédige le
compte-rendu, tout sur le PC, IA intégrée (ni Python ni Ollama). Interface et
messages en français ; code, commentaires et docs en anglais.

Feuille de route : `docs/rust-roadmap.md` du dépôt Python (M0 → M7).
Constats et décisions : `docs/decisions.md`. Installation Windows :
`docs/setup-windows.md` (avec les erreurs déjà rencontrées et leur solution).

## Règles (leçons du projet)
- Ne pas pousser, publier ni installer sans l'accord de l'utilisateur.
- Même format de dossiers de réunion que l'appli Python (`session.json`,
  `session.lock`, `transcript.json`, `minutes.json`, pistes `*_speaker.*` /
  `*_mic.*`) : les deux applis lisent les réunions de l'autre.
- Les tests n'écrivent jamais dans les vrais dossiers : dossiers temporaires.
- Vérifier les tests par mutations, après une référence sans mutation au vert.
- Faire le vrai test de bout en bout avant d'annoncer qu'une étape est finie.

## Organisation
- `crates/core` : sessions, verrous, réglages (même `config.json` que Python),
  bibliothèque, édition, disque, journal.
- `crates/recorder` : enregistrement deux pistes (WASAPI), pause, moments,
  piste perdue qui revient, disque, arrêt auto, import.
- `crates/audio` : décodage Opus/WAV/FLAC/MP3 → 16 kHz mono, écriture Opus.
- `crates/summary` : compte-rendu avec llama.cpp (parties + fusion, flux, annulation).
- `spikes/` : asr-bench (whisper.cpp), llm-bench, capture, shell (Tauri).
- `scripts/run-m0.ps1` : toutes les mesures M0 sur le PC.

Commandes : `cargo test` (CPU) ; comme la CI :
`cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings`.

## Décisions prises avec l'utilisateur
- NVIDIA seul ; CUDA 13 (cartes RTX 20 / GTX 16 et plus, pilote ≥ 580).
- Deux machines de l'utilisateur :
  - **PC de bureau** (machine de développement depuis le 19 décembre) :
    RTX 5070 Ti 16 Go (Blackwell, sm_120 ; ggml le compile en 120a).
  - **Portable** : RTX 4070 Laptop 8 Go, Core Ultra 9 185H, 32 Go. Sert de
    référence « petite carte » : les modèles par défaut doivent tenir en 8 Go.
- UN modèle par tâche, sur lequel on se concentre (choix de l'utilisateur,
  19 décembre) : Whisper large-v3-turbo pour la transcription, Qwen3.5-9B
  Q4_K_M pour le compte-rendu (meilleur que Qwen2.5-7B sur notre réunion de
  test, voir decisions.md section 8), chargés l'un après l'autre. Pas de
  comparaison d'autres modèles ; `run-m0.ps1` ne mesure plus que ces deux-là.

## État (19 décembre 2026)
Fait : M1 core, M2 enregistreur (vrai WASAPI pas encore essayé), M4
compte-rendu. M3 (transcription) attend les mesures M0 : whisper.cpp ou
CTranslate2. M5 = brancher les pages.

M0 commencé sur le PORTABLE : tout y compile (voir `docs/setup-windows.md`,
Troubleshooting) ; la dernière exécution s'est arrêtée sur le VAD (corrigé
depuis). Correctifs désormais dans le code ou le script, utiles sur toute
machine :
- Visual Studio incomplet (le portable a un VS 2026 Community cassé à côté
  des Build Tools 2022) : le script prend une installation complète et
  charge son environnement.
- 8 compilations CUDA au plus (`NUM_JOBS`), sinon un `.obj` abîmé (LNK1136).
- libclang (bindgen de whisper-rs-sys) reçoit les dossiers d'en-têtes en
  `-I` (`BINDGEN_EXTRA_CLANG_ARGS`).
- Le VAD Silero tourne sur le CPU (sur CUDA, ggml s'arrête).
- Installer CUDA APRÈS les Build Tools (sinon CMake : « No CUDA toolset »).

Le PC de bureau repart de zéro (installation selon `docs/setup-windows.md`).
Chemins prévus : `%USERPROFILE%\meeting-ai-rs`, copie Python éventuelle
`%USERPROFILE%\Meeting-AI` (avec `Setup_Dev.bat` et `requirements-gpu.txt`
pour la comparaison). Réunion de test : copier
`%USERPROFILE%\MeetingAI\Enregistrements\meeting_2026-09-27_01-50-57` depuis
le portable (ancienne, courte, en WAV), ou mieux une vraie réunion de 20 à
60 min.

Prochaine étape, sur le PC de bureau :
`powershell -ExecutionPolicy Bypass -File scripts\run-m0.ps1 -Session "$env:USERPROFILE\MeetingAI\Enregistrements\meeting_2026-09-27_01-50-57"`
(+ `-PythonApp "$env:USERPROFILE\Meeting-AI"` si la copie Python est prête),
puis lire `results\summary.md` et les textes, remplir `docs/decisions.md`
(section 1) et décider du moteur de M3. Plus tard, refaire la mesure sur le
portable (8 Go) pour vérifier que les modèles y tiennent.
