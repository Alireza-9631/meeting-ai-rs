# Meeting AI (Rust) — contexte pour Claude

Réécriture en Rust de Meeting AI (dépôt Python `Meeting-AI`, branche
`phase1-foundation`, qui reste le produit jusqu'à M7). L'appli enregistre une
réunion (micro = « Moi », son du PC = « Autres »), la transcrit et rédige le
compte-rendu, tout sur le PC, IA intégrée (ni Python ni Ollama). Interface et
messages en français et en anglais (section 45 : tout texte s'écrit dans les deux
langues, `tr`/`t!`/`w` en Rust, `ui/lang.js` pour la page) ; code, commentaires et docs en anglais.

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
- `crates/transcribe` : règles de transcription (VAD, lignes, fusion
  Moi + Autres, exports Python, annulation, pause, téléchargement du modèle).
  Le moteur whisper.cpp est dans `crates/whisper`.
- `crates/asr` : programme `meetingai-asr`, Cohere Transcribe 2 (transcribe.cpp,
  troisième copie de ggml) ; l'appli lui parle par `transcribe::remote`. Se compile
  avec `scripts/build-asr.ps1` (dossier LOCALAPPDATA ordinaire, sinon CMake échoue).
- `crates/speakers` : programme `meetingai-voices` (empreintes de voix, sherpa-onnx) ;
  `crates/turns` : programme `meetingai-turns` (Nemotron 3 : qui parle quand, transcribe.cpp
  sur le processeur), lancé par `meetingai-voices`, qui s'en passe s'il manque ou échoue
  (decisions.md section 51). Se compile avec `scripts/build-turns.ps1`.
- `crates/summary` : compte-rendu (parties + fusion, flux, annulation) et
  `remote` (le modèle dans un programme à part). llama.cpp est dans
  `crates/llama`, avec ce programme `meetingai-llm`.
- `crates/engine` : le moteur sans fenêtre (phases, commandes, événements,
  enregistrement → transcription → compte-rendu, reprise, import).
  `engine::api` : les commandes de la page (seuls les noms de `COMMANDS`
  passent) ; `cargo run -p engine --example page` montre la vraie page dans
  un navigateur, avec de faux périphériques et modèles.
- `crates/app` (paquet `meetingai`) : la fenêtre Tauri autour du moteur, les
  vrais périphériques (WASAPI) et Whisper ; `ui/` : la page (celle de
  l'appli Python, une seule commande Tauri `call`).
- **whisper.cpp, llama.cpp et transcribe.cpp ne vont jamais dans le même programme** (chacun sa
  copie de ggml : symboles en double). L'appli contient Whisper ; le modèle
  de compte-rendu tourne dans `meetingai-llm` (decisions.md section 11).
- `crates/update` : mises à jour (versions signées préparées à côté, essayées
  au démarrage suivant, retour à la précédente si échec) ; `crates/launcher` :
  `MeetingAI.exe`, le lanceur installé ; `tools/release` : clé de signature,
  archive signée, mentions de licences ; `installer/MeetingAI.iss` (Inno
  Setup) ; `scripts/build-release.ps1` fait tout (decisions.md section 16).
- `spikes/` : asr-bench (whisper.cpp), llm-bench, capture.
- `scripts/run-m0.ps1` : toutes les mesures M0 sur le PC ; `scripts/run-app.ps1` :
  compile l'appli avec CUDA, place les modèles et la lance.
- `tools/score` + `quality/` : test de qualité (faits attendus dans le
  compte-rendu, trouvés / manquants / faux) ; `run-m0.ps1 -Facts …`.

Commandes : `cargo test` (CPU ; la CI ne lance pas les tests de `meetingai`) ;
`node --test ui/tests/markdown.test.js ui/tests/lang.test.js ui/tests/look.test.js` (la page) ; comme la CI :
`cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings`.
La CI (Windows, Rust stable le plus récent) compile aussi le code
Windows seul (WASAPI), que la commande Linux ne voit pas : le vérifier avec
`cargo +stable clippy --target x86_64-pc-windows-msvc -p recorder -p capture -p meetingai-core -p audio -p score -p meetingai-launcher --all-targets -- -D warnings`
(toolchain et cible à jour : `rustup update`, `rustup target add x86_64-pc-windows-msvc`).

## Décisions prises avec l'utilisateur
- NVIDIA seul ; CUDA 13 (cartes RTX 20 / GTX 16 et plus, pilote ≥ 580).
- Deux machines de l'utilisateur :
  - **PC de bureau** (machine de développement depuis le 19 décembre) :
    RTX 5070 Ti 16 Go (Blackwell, sm_120 ; ggml le compile en 120a).
  - **Portable** : RTX 4070 Laptop 8 Go, Core Ultra 9 185H, 32 Go. Sert de
    référence « petite carte » : les modèles par défaut doivent tenir en 8 Go.
- Un modèle RECOMMANDÉ par tâche, d'autres possibles (choix de l'utilisateur,
  29 décembre, section 47 ; liste signée `crates/engine/src/models.json`, à joindre
  à chaque version publiée) : Whisper large-v3-turbo pour la transcription, Qwen3.5-9B
  Q4_K_M pour le compte-rendu (meilleur que Qwen2.5-7B sur notre réunion de
  test, voir decisions.md section 8), chargés l'un après l'autre. Pas de
  comparaison d'autres modèles ; `run-m0.ps1` ne mesure plus que ces deux-là.

## État (21 décembre 2026)
Fait : M1 core, M2 enregistreur, M4
compte-rendu, M3 transcription (whisper.cpp, decisions.md section 10 ;
essayée sur le PC le 20 décembre : 20,3 s pour 25 min, 165 lignes ;
compte-rendu tiré de cette transcription : 20/22 faits, 0 faux).
M5 fait : moteur (`crates/engine`) fait ; appli Tauri branchée
(`crates/app`) lancée sur le PC le 21 décembre (vrai WASAPI essayé : les deux
pistes transcrites) ; sans micro, seul le son du PC est enregistré. Page
Réglages écrite (modèles à installer/supprimer, noms, consigne, langue,
dossiers ; decisions.md section 13), essayée sur le PC le 21 décembre.
Assistant de premier lancement (périphériques, modèles, essai de 8 s) et
compte-rendu lisible (titres, listes, tableaux) écrits, section 14, essayés
sur le PC le 21 décembre. Annulation d'écho (haut-parleurs : le micro entend les
autres) avant Whisper, section 15, essayée sur le PC le 21 décembre (haut-
parleurs et casque). M6 fait (section 16) : mises à jour signées avec retour en
arrière, lanceur, installateur, licences ; installation 0.1.0, mise à jour
0.1.1 et retour en arrière (0.1.2 cassée écartée) essayés sur le PC le
21 décembre. 0.1.3 (tâches Q et S) publiée et installée le 22 décembre ; 0.1.4
(écoute sans écho Q9, voix séparées Q4) publiée le 22 décembre ; 0.1.5 (une
empreinte de voix par prise de parole, section 28) publiée le 23 décembre ; 0.1.6
(voix connues d'une réunion à l'autre, section 29) publiée le 23 décembre ; 0.1.7 (bouton
« Transcrire à nouveau ») publiée le 23 décembre ; 0.1.8 (copier,
export Word, section 30) publiée le 23 décembre ; 0.1.9 (supprimer,
chercher et questionner les réunions, sections 31 à 33) publiée le 23 décembre ; 0.2.0
(actions, textes tirés du compte-rendu, question à toutes les réunions, notes,
modèles, dossiers, sections 34 à 37) publiée le 23 décembre ; 0.3.0
(rappel d'appel, raccourcis, notifications, réunions à la suite, ouverture avec
Windows, calendrier, sections 38 à 40) publiée le 24 décembre ; 0.4.0
(préparer la prochaine réunion, chapitres, temps de parole, PDF, sauvegarde,
sections 41 et 42) publiée le 24 décembre, et sur GitHub (public, avec
installateur) le 25 décembre, section 43, sous licence AGPL 3 ; 0.4.1 (licence
dans l'appli, icône, section 44) publiée le 25 décembre ; 0.5.0 (interface
anglaise, section 45) publiée le 26 décembre ; 0.6.0 (nouvelle icône,
nouvelle présentation, section 46) publiée le 28 décembre. 0.7.0 (choix des
modèles, section 47 ; Cohere Transcribe 2 au choix pour la transcription,
section 49 ; Whisper reste le modèle par défaut) publiée le 30 décembre. 0.8.0 (Nemotron 3 pour
séparer les voix, section 51) publiée le 30 décembre. L'utilisateur
l'essaiera en réunion après les vacances. Signature du code
non faite (certificat payant). Idées : `docs/todo.md`.

M0 fait sur le PC DE BUREAU (19 décembre, réunion de 25 min en français) :
whisper.cpp large-v3-turbo 20,8 s en tout (73× temps réel), compte-rendu
Qwen3.5-9B en 9,6 s, annulation 113 ms (chiffres dans decisions.md,
sections 1 et 7). Le portable a servi à trouver
les erreurs d'installation. Correctifs désormais dans le code ou le script, utiles sur toute
machine :
- Visual Studio incomplet (le portable a un VS 2026 Community cassé à côté
  des Build Tools 2022) : le script prend une installation complète et
  charge son environnement.
- 8 compilations CUDA au plus (`NUM_JOBS`), sinon un `.obj` abîmé (LNK1136).
- libclang (bindgen de whisper-rs-sys) reçoit les dossiers d'en-têtes en
  `-I` (`BINDGEN_EXTRA_CLANG_ARGS`).
- Le VAD Silero tourne sur le CPU (sur CUDA, ggml s'arrête), sur UN fil
  (avec tous les cœurs : 131 s au lieu de 2,8 s pour 25 min).
- Installer CUDA APRÈS les Build Tools (sinon CMake : « No CUDA toolset »).

Le PC de bureau est installé (VS, CUDA 13, outils) et compile tout.
Réunion de test : `%USERPROFILE%\MeetingAI\Enregistrements\meeting_2026-12-19_13-00-00`
(copie d'un m4a de 25 min, piste unique `_speaker`, donc tout est « Autres »).

Q1 (test de qualité) fait : `quality/reunion-lerian-nti-25min.facts.json`
vérifié sur la transcription ; scores 82 % et 86 % (les deux donnent le
recrutement au président au lieu de Nicolas). À lancer avec
`run-m0.ps1 -Facts quality\reunion-lerian-nti-25min.facts.json`.
Prochaine étape : M7 en cours (section 17) : démarrage 0,4 s, mémoire au repos
516 Mo ; pas de comparaison avec Python (choix de l'utilisateur) ; deux semaines
d'usage réel avec l'appli installée, puis l'utilisateur décide du remplacement.
Plus tard, refaire M0 sur le portable (8 Go) pour vérifier que les modèles
y tiennent.
