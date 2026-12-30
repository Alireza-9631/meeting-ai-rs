"use strict";
// The page in French or in English. The French text is the key: it stays in
// index.html and app.js, its English is here. {0}, {1}… are filled in.
// ui/tests/lang.test.js checks that no text is missing.
(root => {
  const EN = {
    // menu
    "Navigation": "Navigation", "Accueil": "Home", "Enregistrer": "Record", "enregistrement en cours": "recording",
    "Actions": "Actions", "Réglages": "Settings", "Démarrage…": "Starting…", "Audio traité sur ce PC": "Audio processed on this PC",
    "Version {0}": "Version {0}", "version {0}": "version {0}",
    // home
    "Vos réunions": "Your meetings", "Importer un audio": "Import audio", "Nouvel enregistrement": "New recording",
    "Les données sont conservées. Reprenez quand vous voulez.": "The data is kept. Resume whenever you like.",
    "Elle sera installée au prochain démarrage. Vos réunions sont conservées.": "It will be installed at the next start. Your meetings are kept.",
    "La version {0} est prête": "Version {0} is ready", "Redémarrer maintenant": "Restart now",
    "Rechercher dans vos réunions : titre, date, paroles, compte-rendu": "Search your meetings: title, date, spoken words, minutes",
    "Rechercher dans vos réunions": "Search your meetings", "Dossier": "Folder",
    "Préparer la prochaine réunion": "Prepare the next meeting",
    "Poser une question à toutes vos réunions": "Ask a question about all your meetings",
    "Poser une question à vos réunions": "Ask your meetings a question",
    "Poser une question aux réunions du dossier « {0} »": "Ask a question about the meetings in the folder “{0}”",
    "Demander": "Ask", "Annuler": "Cancel", "À transcrire": "To transcribe", "À résumer": "To summarise",
    "Compte-rendu prêt": "Minutes ready", "À reprendre": "To resume", "En cours": "In progress",
    "Réunion du {0}": "Meeting of {0}", "{0} Mo": "{0} MB", "{0} Ko": "{0} KB", "{0} Go": "{0} GB",
    "{0} moment marqué": "{0} moment marked", "{0} moments marqués": "{0} moments marked",
    "Tous les dossiers": "All folders", "[réunion supprimée]": "[deleted meeting]", " : ": ": ", "{0} à {1}": "{0} at {1}",
    "D'après le dernier compte-rendu du dossier « {0} ». Les tâches sont celles de la page Actions.": "Based on the latest minutes in the folder “{0}”. The tasks are those of the Actions page.",
    "D'après les {1} derniers comptes-rendus du dossier « {0} ». Les tâches sont celles de la page Actions.": "Based on the {1} latest minutes in the folder “{0}”. The tasks are those of the Actions page.",
    "Réponse d'après {0} réunions sur {1}, les plus proches de la question": "Answer based on {0} meetings out of {1}, the closest to the question",
    "Réponse d'après les {0} réunions": "Answer based on the {0} meetings", "Réponse d'après une réunion": "Answer based on one meeting",
    " du dossier « {0} »": " in the folder “{0}”",
    "Compte-rendu : ": "Minutes: ", "{0} autre passage": "{0} more passage", "{0} autres passages": "{0} more passages",
    "{0} réunion": "{0} meeting", "{0} réunions": "{0} meetings",
    "Une réunion interrompue": "One interrupted meeting", "{0} réunions interrompues": "{0} interrupted meetings",
    "Reprendre": "Resume", "Reprendre : {0}": "Resume: {0}", "Ignorer": "Ignore", "Ignorer : {0}": "Ignore: {0}",
    "Ignorer cette réunion ?": "Ignore this meeting?", "Elle ne sera plus signalée. Ses fichiers sont conservés.": "It will no longer be listed here. Its files are kept.",
    "Retour": "Back", "Aucun résultat": "No results", "Enregistrez votre première réunion": "Record your first meeting",
    "Essayez d'autres mots.": "Try other words.", "Ou importez un fichier audio. Tout reste sur votre PC.": "Or import an audio file. Everything stays on your PC.",
    // actions
    "Copier la liste": "Copy the list", "Actions à montrer": "Actions to show", "À faire": "To do", "Faites": "Done", "Toutes": "All",
    "Responsable": "Owner", "Tous les responsables": "All owners", "Sans responsable": "No owner",
    "{0} à faire sur {1}": "{0} to do out of {1}", "Rien dans cette liste": "Nothing in this list", "Aucune action pour l'instant": "No actions yet",
    "Changez les choix ci-dessus.": "Change the choices above.",
    "Les tâches notées dans vos comptes-rendus apparaîtront ici.": "The tasks written in your minutes will appear here.", "Liste copiée": "List copied",
    // record
    "Vérifiez les périphériques, puis commencez.": "Check the devices, then start.", "Titre (facultatif)": "Title (optional)",
    "Point budget, comité…": "Budget review, committee…", "Depuis le calendrier": "From the calendar",
    "Choisir un fichier .ics…": "Choose an .ics file…", "Changer de fichier…": "Change file…", "Retirer": "Remove",
    "Choisir une réunion…": "Choose a meeting…", "Maintenant": "Now", "Sans titre": "Untitled",
    "Le fichier est lu sur ce PC, jamais envoyé. Il ne suit pas les changements faits ensuite dans votre calendrier.": "The file is read on this PC, never sent. It does not follow later changes in your calendar.",
    "Impossible de lire « {0} » : il a été déplacé, ou n'est plus un calendrier.": "Cannot read “{0}”: it was moved, or is no longer a calendar.",
    "D'après « {0} ».": "From “{0}”.", "Aucune réunion dans les deux semaines qui viennent dans « {0} ».": "No meetings in the next two weeks in “{0}”.",
    "Votre micro": "Your microphone", "Le son des autres": "The others' sound", "Langue parlée": "Spoken language", "Après la réunion": "After the meeting",
    "Garder l'enregistrement, ne rien lancer": "Keep the recording, start nothing", "Demander avant chaque étape": "Ask before each step",
    "Transcrire et résumer automatiquement": "Transcribe and summarise automatically", "Modèle de compte-rendu": "Minutes template",
    "Dossier (facultatif)": "Folder (optional)", "Client, projet…": "Client, project…", "Participants et noms (facultatif)": "Participants and names (optional)",
    "Participants, avec leur rôle": "Participants, with their role", "Marc Dubois, secrétaire de séance ; Nicolas Petit, DRH": "Mark Davis, meeting secretary; Nicola Price, HR director",
    "Autres noms et mots à bien écrire": "Other names and words to spell correctly", "Clients, produits, sigles": "Clients, products, acronyms",
    "Ils servent au compte-rendu. Vous pourrez les modifier ensuite dans la réunion.": "They are used for the minutes. You can change them later in the meeting.",
    "Aucun micro trouvé : seul le son du PC sera enregistré. Branchez un micro puis « Actualiser les périphériques » pour vous enregistrer aussi.": "No microphone found: only the PC sound will be recorded. Plug in a microphone, then “Refresh devices” to record yourself too.",
    "La sortie et le micro sont le même casque : Windows coupera le son des autres. Choisissez le micro du PC.": "The output and the microphone are the same headset: Windows will cut the others' sound. Choose the PC's microphone.",
    "Le modèle de compte-rendu n'est pas installé : l'enregistrement et la transcription fonctionnent, mais pas le compte-rendu.": "The minutes model is not installed: recording and transcription work, but not the minutes.",
    "Installer": "Install", "Prévenez les participants avant d'enregistrer.": "Tell the participants before you record.",
    "Commencer": "Start", "Actualiser les périphériques": "Refresh devices", "Enregistrement en cours": "Recording",
    "Moi": "Me", "Autres": "Others", "Piste perdue": "Track lost", "Pause": "Pause", "Marquer": "Mark", "Terminer": "Finish", "Vos notes": "Your notes",
    "Décisions, chiffres, noms : ils serviront au compte-rendu": "Decisions, figures, names: they will be used for the minutes",
    "Sauvegarde continue, récupérable après un plantage.": "Saved continuously, recoverable after a crash.", "Annuler l'enregistrement": "Cancel the recording",
    "Traitement": "Processing", "Enregistrement": "Recording", "Transcription": "Transcript", "Compte-rendu": "Minutes",
    "Annuler le traitement": "Cancel the processing", "Enregistrer une autre réunion": "Record another meeting",
    "Le traitement attend la fin de l'enregistrement, puis reprend tout seul.": "The processing waits for the end of the recording, then resumes by itself.",
    "Notes enregistrées": "Notes saved", "Notes non enregistrées": "Notes not saved", "En pause": "Paused", "En attente": "Waiting",
    "Aucun périphérique détecté": "No device detected", "Détection automatique": "Automatic detection",
    "Annuler l'enregistrement ?": "Cancel the recording?", "La capture s'arrête et rien n'est lancé. L'audio déjà enregistré est conservé.": "The capture stops and nothing is started. The audio already recorded is kept.",
    "Arrêter": "Stop", "Continuer": "Continue", "Moment marqué à {0}": "Moment marked at {0}", "Ce fichier n'est pas un calendrier .ics.": "This file is not an .ics calendar.",
    // meeting
    "Supprimer la réunion": "Delete the meeting", "Détails": "Details", "Exporter en Word": "Export to Word", "Exporter en PDF": "Export to PDF",
    "Renommer": "Rename", "Lire": "Play", "Position dans l'enregistrement": "Position in the recording", "Vitesse de lecture": "Playback speed",
    "1×": "1×", "1,25×": "1.25×", "1,5×": "1.5×", "2×": "2×", "Chargement de l'audio…": "Loading the audio…", "Chapitres": "Chapters",
    "Poser une question sur cette réunion": "Ask a question about this meeting", "Préparer un texte à partir du compte-rendu": "Write a text from the minutes",
    "Préparer…": "Write…", "E-mail de suivi": "Follow-up e-mail", "Résumé court": "Short summary", "Version française": "French version", "Version anglaise": "English version",
    "Version espagnole": "Spanish version", "Version allemande": "German version", "Copier le compte-rendu": "Copy the minutes", "Copier": "Copy", "Modifier": "Edit",
    "Copier la transcription": "Copy the transcript", "Transcrire à nouveau": "Transcribe again", "Retranscrire": "Transcribe again", "Temps de parole": "Speaking time",
    "Cliquez dans le texte pour le corriger. Une ligne vidée est retirée.": "Click in the text to correct it. A line left empty is removed.",
    "Cette réunion est en cours de traitement. Réessayez quand il sera terminé.": "This meeting is being processed. Try again when it is finished.",
    "Document non enregistré. S'il est ouvert dans Word, fermez-le puis réessayez.": "Document not saved. If it is open in Word, close it and try again.",
    "PDF non enregistré. S'il est ouvert dans une autre fenêtre, fermez-le puis réessayez.": "PDF not saved. If it is open in another window, close it and try again.",
    "La réunion n'a pas pu être supprimée. Fermez ses fichiers s'ils sont ouverts, puis réessayez.": "The meeting could not be deleted. Close its files if they are open, then try again.",
    "La réunion a changé entre-temps : la page a été rechargée.": "The meeting changed in the meantime: the page was reloaded.",
    "Ce texte n'est pas accepté.": "This text is not accepted.", "Cette réunion est introuvable.": "This meeting cannot be found.", "Impossible d'enregistrer sur le disque.": "Cannot save to the disk.",
    "Pas encore de compte-rendu.": "No minutes yet.", "Copier : {0}": "Copy: {0}", "Retirer la réponse : {0}": "Remove the answer: {0}",
    "Réponse peut-être incomplète.": "This answer may be incomplete.", "Voir la transcription à {0}": "Show the transcript at {0}",
    "Relisez avant d'envoyer : une erreur est toujours possible.": "Read it through before sending: a mistake is always possible.",
    "Rédiger le compte-rendu": "Write the minutes", "Transcrire": "Transcribe", "Pas encore de transcription.": "No transcript yet.", "Écouter à partir de {0}": "Listen from {0}",
    "Intervenants": "Speakers", "Renommer l'intervenant {0}": "Rename the speaker {0}", "Renommer l'intervenant": "Rename the speaker",
    "Nom affiché dans la transcription": "Name shown in the transcript", "Remplace « {0} » partout. Un nom déjà présent réunit les deux.": "Replaces “{0}” everywhere. A name already present joins the two.",
    "Intervenant renommé": "Speaker renamed", "Moments marqués": "Marked moments", "Écouter le moment marqué à {0}": "Listen to the moment marked at {0}",
    "Refaire les chapitres": "Redo the chapters", "Découper en chapitres": "Divide into chapters", "Compte-rendu enregistré": "Minutes saved", "Transcription enregistrée": "Transcript saved",
    "Copie impossible": "Cannot copy", "Compte-rendu copié": "Minutes copied", "Texte copié": "Text copied", "Transcription copiée": "Transcript copied",
    "Enregistré : {0}": "Saved: {0}", "Participants : {0}": "Participants: {0}", "Supprimer « {0} » ?": "Delete “{0}”?",
    "L'audio, la transcription et le compte-rendu vont dans la Corbeille de Windows. Les fichiers déjà exportés dans le dossier des comptes-rendus restent, ainsi que les voix connues.": "The audio, the transcript and the minutes go to the Windows Recycle Bin. Files already exported to the minutes folder stay, and so do the known voices.",
    "Supprimer": "Delete", "Garder": "Keep", "Réunion mise à la Corbeille": "Meeting moved to the Recycle Bin", "Transcrire à nouveau ?": "Transcribe again?",
    "La nouvelle transcription remplace celle-ci, puis le compte-rendu est refait selon vos réglages. Les noms donnés aux intervenants sont à redonner, sauf les voix connues. Un texte que vous avez corrigé reste dans le dossier de la réunion.": "The new transcript replaces this one, then the minutes are written again according to your settings. The names given to the speakers must be given again, except known voices. A text you have corrected stays in the meeting's folder.",
    "Celui des Réglages": "The one in Settings", "Détails enregistrés": "Details saved", "L'audio de cette réunion ne peut pas être lu.": "The audio of this meeting cannot be played.",
    "Découpage en cours : quelques secondes": "Finding the chapters: a few seconds", "Renommer la réunion": "Rename the meeting", "Titre": "Title",
    "Laissez vide pour revenir à la date.": "Leave empty to go back to the date.", "Réunion renommée": "Meeting renamed",
    "Détails de la réunion": "Meeting details", "Le modèle, les noms et les notes servent au prochain compte-rendu. La transcription ne change pas.": "The template, the names and the notes are used for the next minutes. The transcript does not change.",
    "Enregistrer et refaire le compte-rendu": "Save and rewrite the minutes", "Reconnaître cette voix dans les prochaines réunions": "Recognise this voice in future meetings",
    // questions
    "Cette action a échoué. Réessayez.": "This action failed. Try again.", "Enregistrement terminé": "Recording finished", "Transcription terminée": "Transcription finished",
    "Lancer la transcription maintenant ?": "Start the transcription now?", "Rédiger le compte-rendu maintenant ?": "Write the minutes now?", "Rédiger": "Write", "Plus tard": "Later",
    "Abandonner les modifications ?": "Discard the changes?", "Les réglages modifiés ne sont pas enregistrés.": "The changed settings are not saved.",
    "Le texte modifié n'est pas enregistré.": "The changed text is not saved.", "Abandonner": "Discard",
    "Un enregistrement est en cours": "A recording is in progress", "Un traitement est en cours": "Work is in progress",
    "Si vous fermez, le travail s'arrête. Vous pourrez le reprendre à la prochaine ouverture.": "If you close, the work stops. You can resume it the next time you open the app.", "Fermer quand même": "Close anyway",
    // first launch
    "Bienvenue dans Meeting AI": "Welcome to Meeting AI", "Étape {0} sur {1}": "Step {0} of {1}", "Vos périphériques": "Your devices", "Les modèles d'IA": "The AI models", "Un essai de 8 secondes": "An 8-second test",
    "Meeting AI enregistre vos réunions, les transcrit et rédige le compte-rendu. Tout se fait sur ce PC : rien n'est envoyé sur Internet, sauf le téléchargement des modèles d'IA, une seule fois.": "Meeting AI records your meetings, transcribes them and writes the minutes. Everything happens on this PC: nothing is sent over the Internet, except to download the AI models, once.",
    "Choisir votre micro et le son du PC.": "Choose your microphone and the PC sound.", "Télécharger les deux modèles d'IA (": "Download the two AI models (", "environ 6,5 Go": "about 6.5 GB",
    "Faire un essai de 8 secondes.": "Do an 8-second test.", "Votre micro (« Moi »)": "Your microphone (“Me”)", "Le son des autres (« Autres »)": "The others' sound (“Others”)",
    "Aucun micro trouvé : seul le son du PC sera enregistré. Branchez un micro puis « Actualiser » pour vous enregistrer aussi.": "No microphone found: only the PC sound will be recorded. Plug in a microphone, then “Refresh” to record yourself too.",
    "La sortie et le micro sont le même casque : Windows coupera le son du casque pendant l'enregistrement. Choisissez plutôt le micro interne du PC.": "The output and the microphone are the same headset: Windows will cut the headset's sound during the recording. Choose the PC's built-in microphone instead.",
    "Le son des autres est ce que vous entendez : choisissez la sortie où passent vos réunions (haut-parleurs ou casque).": "The others' sound is what you hear: choose the output your meetings go through (speakers or headset).",
    "Actualiser": "Refresh", "Suivant": "Next", "Tout télécharger": "Download all",
    "Les modèles viennent de Hugging Face. Vous pouvez fermer l'appli : le téléchargement reprendra où il s'est arrêté.": "The models come from Hugging Face. You can close the app: the download will resume where it stopped.",
    "Cliquez sur « Essayer », puis parlez normalement et faites jouer un son sur le PC (une vidéo, par exemple). Rien n'est gardé.": "Click “Try”, then speak normally and play a sound on the PC (a video, for example). Nothing is kept.",
    "Essayer": "Try", "Recommencer": "Try again", "{0} à télécharger": "{0} to download", "déjà installés": "already installed", "Reprendre le téléchargement": "Resume the download",
    "L'essai a échoué.": "The test failed.", "Aucune parole reconnue.": "No speech recognised.", "« {0} »": "“{0}”",
    "Pas de micro : seul le son du PC sera enregistré.": "No microphone: only the PC sound will be recorded.",
    "Votre micro n'a presque rien entendu : vérifiez qu'il est branché, choisi et pas coupé.": "Your microphone heard almost nothing: check that it is plugged in, chosen and not muted.",
    "Votre micro fonctionne. Il a entendu :": "Your microphone works. It heard:", "Aucun son du PC entendu : vérifiez la sortie choisie et que le son n'est pas coupé.": "No PC sound heard: check the chosen output and that the sound is not muted.",
    "Le son du PC est bien enregistré. Il a entendu :": "The PC sound is recorded properly. It heard:", "Tout est prêt": "Everything is ready",
    // settings
    "Tout reste sur ce PC.": "Everything stays on this PC.", "Un enregistrement ou un traitement est en cours : les réglages se modifient ensuite.": "A recording or some processing is in progress: settings can be changed afterwards.",
    "Langue": "Language", "Langue de l'appli": "App language", "Français": "Français", "English": "English", "Langue des comptes-rendus": "Language of the minutes",
    "Les réunions déjà faites ne changent pas. La langue parlée se choisit plus bas, dans Transcription.": "Existing meetings do not change. The spoken language is chosen further down, under Transcription.",
    "Modèles d'IA": "AI models", 
    "Télécharger": "Download", "Les modèles viennent de Hugging Face ; seul le fichier est demandé. Un téléchargement coupé reprend où il s'est arrêté.": "The models come from Hugging Face; only the file is requested. An interrupted download resumes where it stopped.",
    "Nom de votre piste": "Name of your track", "Nom du son du PC": "Name of the PC sound", "Arrêt automatique": "Automatic stop", "minutes (0 = jamais)": "minutes (0 = never)",
    "Prévenir si la sortie et le micro sont le même casque": "Warn if the output and the microphone are the same headset", "Transcrire dès l'enregistrement, pour moins attendre à la fin": "Transcribe during the recording, to wait less at the end",
    "Distinguer les voix (Intervenant 1, Intervenant 2…), à renommer dans la réunion": "Tell the voices apart (Speaker 1, Speaker 2…), to be renamed in the meeting", "Reconnaître les voix déjà nommées dans les prochaines réunions": "Recognise voices already named in future meetings",
    "Audio des réunions terminées": "Audio of finished meetings", "Toujours garder": "Always keep", "Supprimer après 30 jours": "Delete after 30 days", "Supprimer après 90 jours": "Delete after 90 days", "Supprimer après 6 mois": "Delete after 6 months", "Supprimer après 1 an": "Delete after 1 year",
    "La transcription et le compte-rendu restent. L'audio va dans la Corbeille de Windows au démarrage de l'appli. Sans audio, plus d'écoute ni de nouvelle transcription.": "The transcript and the minutes stay. The audio goes to the Windows Recycle Bin when the app starts. Without audio, no more listening and no new transcription.",
    "Les périphériques se choisissent sur la page Enregistrer.": "Devices are chosen on the Record page.", "Pendant vos appels": "During your calls",
    "Proposer d'enregistrer quand Teams, Zoom ou un navigateur utilise le micro": "Offer to record when Teams, Zoom or a browser uses the microphone", "Me prévenir quand le compte-rendu est prêt ou qu'une réponse est attendue": "Tell me when the minutes are ready or an answer is expected",
    "Raccourcis partout dans Windows": "Shortcuts everywhere in Windows", "Raccourcis partout dans Windows : {0}": "Shortcuts everywhere in Windows: {0}", "{0} commence ou termine": "{0} starts or stops", "{0} marque un moment": "{0} marks a moment",
    "D'autres logiciels occupent une combinaison de touches. Utilisez l'icône près de l'horloge.": "Other programs use one of the key combinations. Use the icon near the clock.",
    "D'autres logiciels occupent ces combinaisons de touches. Utilisez l'icône près de l'horloge.": "Other programs use these key combinations. Use the icon near the clock.",
    "Rester ouvert près de l'horloge quand je ferme la fenêtre": "Stay open near the clock when I close the window", "Ouvrir Meeting AI au démarrage de Windows": "Open Meeting AI when Windows starts",
    "Ces rappels fonctionnent tant que Meeting AI est ouvert, même fenêtre fermée si la dernière case est cochée.": "These reminders work as long as Meeting AI is open, even with the window closed if it stays near the clock.",
    "Modèle de consigne": "Instruction template", "Consigne": "Instruction", "Garder comme modèle…": "Keep as a template…", "Supprimer ce modèle": "Delete this template", "Noms et mots habituels": "Usual names and words", "Collègues, clients, produits, sigles": "Colleagues, clients, products, acronyms",
    "Enregistrer les réglages": "Save the settings", "Annuler les modifications": "Undo the changes", "Voix connues": "Known voices",
    "Une empreinte de la voix, gardée sur ce PC seulement, sert à nommer la personne dans les prochaines réunions. Prévenez les personnes concernées. Supprimer une voix d'ici ne change pas les réunions déjà transcrites.": "A fingerprint of the voice, kept on this PC only, is used to name the person in future meetings. Tell the people concerned. Deleting a voice here does not change meetings already transcribed.",
    "Micro": "Microphone", "Enregistrer ma voix": "Record my voice", "Enregistrer ma voix à nouveau": "Record my voice again", "Dossiers": "Folders", "Enregistrements": "Recordings", "Comptes-rendus": "Minutes", "Changer…": "Change…",
    "Les réunions déjà enregistrées restent dans l'ancien dossier.": "Meetings already recorded stay in the old folder.", "Sauvegarde": "Backup",
    "Copie vos réunions (audio, transcription, compte-rendu, notes), vos réglages et les voix connues dans le dossier choisi, sur un disque externe par exemple. Seul ce qui a changé est recopié, et rien n'est jamais effacé de la sauvegarde. Les fichiers Word et PDF exportés n'y sont pas. Elle n'est pas chiffrée : gardez ce disque en lieu sûr.": "Copies your meetings (audio, transcript, minutes, notes), your settings and the known voices to the chosen folder, on an external disk for example. Only what has changed is copied again, and nothing is ever deleted from the backup. Exported Word and PDF files are not in it. It is not encrypted: keep that disk in a safe place.",
    "Choisir…": "Choose…", "Sauvegarder maintenant": "Back up now", "Restaurer…": "Restore…", "Premier lancement": "First launch", "Refaire l'essai des périphériques": "Test the devices again", "À propos et licence": "About and licence",
    "Copyright © 2026 Alireza. Logiciel libre sous licence GNU AGPL 3, fourni sans aucune garantie. Vous pouvez l'utiliser gratuitement, le modifier et le redistribuer selon les termes de cette licence. Pour utiliser son code dans un produit à code fermé, il faut une licence commerciale.": "Copyright © 2026 Alireza. Free software under the GNU AGPL 3 licence, provided without any warranty. You may use it free of charge, modify it and redistribute it under the terms of that licence. Using its code in a closed-source product requires a commercial licence.",
    "Lire la licence": "Read the licence", "Code source": "Source code", "Licence commerciale": "Commercial licence", "Composants tiers": "Third-party components", "« Code source » et « Licence commerciale » ouvrent GitHub dans votre navigateur.": "“Source code” and “Commercial licence” open GitHub in your browser.", "Ouverture impossible.": "Cannot open it.",
    "Personnalisée": "Custom", "Un enregistrement ou un traitement est en cours : réessayez ensuite.": "A recording or some processing is in progress: try again afterwards.",
    "Modèle non enregistré : choisissez un autre nom, et une consigne non vide.": "Template not saved: choose another name, and an instruction that is not empty.", "Garder comme modèle": "Keep as a template", "Nom du modèle": "Template name",
    "Vous pourrez le choisir pour chaque réunion. Un modèle du même nom est remplacé.": "You can choose it for each meeting. A template with the same name is replaced.", "Modèle « {0} » enregistré": "Template “{0}” saved", "Supprimer le modèle « {0} » ?": "Delete the template “{0}”?",
    "Les réunions qui l'utilisent le gardent. La consigne reste affichée.": "Meetings that use it keep it. The instruction stays on screen.", "Modèle supprimé": "Template deleted",
    "Le nom de votre piste doit faire 1 à {0} caractères.": "The name of your track must be 1 to {0} characters long.", "Le nom du son du PC doit faire 1 à {0} caractères, différent du vôtre.": "The name of the PC sound must be 1 to {0} characters long, and different from yours.",
    "La consigne ne peut pas être vide.": "The instruction cannot be empty.", "La liste de noms et de mots est trop longue.": "The list of names and words is too long.", "L'arrêt automatique est un nombre de minutes entre 0 et {1}.": "The automatic stop is a number of minutes between 0 and {1}.",
    "Langue inconnue.": "Unknown language.", "Choix inconnu.": "Unknown choice.", "Valeur invalide.": "Invalid value.", "Windows a refusé ce changement.": "Windows refused this change.", "Ces réglages n'ont pas pu être enregistrés.": "These settings could not be saved.",
    "Rien à enregistrer": "Nothing to save", "Réglages enregistrés": "Settings saved", "Aucun dossier choisi": "No folder chosen", "Dossier introuvable : branchez le disque, puis revenez sur cette page.": "Folder not found: plug in the disk, then come back to this page.",
    "Dernière sauvegarde : {0}.": "Last backup: {0}.", "Pas encore de sauvegarde dans ce dossier.": "No backup in this folder yet.", " Attention : il est sur le même disque que vos réunions, une panne ferait perdre les deux.": " Warning: it is on the same disk as your meetings; a failure would lose both.",
    "{0} réunion copiée": "{0} meeting copied", "{0} réunions copiées": "{0} meetings copied", "rien de nouveau à copier": "nothing new to copy", "{0} déjà ici": "{0} already here",
    "{0} en cours d'utilisation, non copiée": "{0} in use, not copied", "{0} en cours d'utilisation, non copiées": "{0} in use, not copied",
    "{0} dossier qui n'est pas une réunion, laissé de côté": "{0} folder that is not a meeting, left out", "{0} dossiers qui ne sont pas des réunions, laissés de côté": "{0} folders that are not meetings, left out",
    "{0} fichier en échec": "{0} file failed", "{0} fichiers en échec": "{0} files failed", "Restauration terminée : {0}": "Restore finished: {0}", "Sauvegarde terminée : {0}": "Backup finished: {0}",
    "Choisissez un dossier en dehors de celui des enregistrements": "Choose a folder outside the recordings folder", "Restaurer les réunions ?": "Restore the meetings?", "Restaurer": "Restore",
    "Les réunions de la sauvegarde qui ne sont plus sur ce PC reviennent, y compris celles que vous avez supprimées. Celles qui sont ici ne changent pas.": "The meetings in the backup that are no longer on this PC come back, including those you deleted. Those already here do not change.",
    "Supprimer la voix de {0}": "Delete the voice of {0}", "Supprimer la voix de « {0} » ?": "Delete the voice of “{0}”?", "Cette personne ne sera plus reconnue dans les prochaines réunions.": "This person will no longer be recognised in future meetings.", "Voix supprimée": "Voice deleted", "votre voix": "your voice",
    "Aucune pour l'instant. Renommez un intervenant dans une réunion, ou enregistrez votre voix.": "None yet. Rename a speaker in a meeting, or record your voice.",
    "Parlez normalement, seul, sans vous arrêter, pendant 16 secondes : lisez un texte à voix haute, par exemple.": "Speak normally, alone, without stopping, for 16 seconds: read a text aloud, for example.", "La reconnaissance des voix est désactivée dans les réglages ci-dessus.": "Voice recognition is turned off in the settings above.",
    "Votre voix sera reconnue": "Your voice will be recognised", "Votre voix n'a pas été enregistrée.": "Your voice was not recorded.", "Dossier changé": "Folder changed",
    "{0} %": "{0}%",
    "Téléchargement : {0} % ({1} sur {2})": "Downloading: {0}% ({1} of {2})", "Installé ({0})": "Installed ({0})", "Interrompu à {0} % : il reprendra où il s'est arrêté ({1}).": "Interrupted at {0}%: it will resume where it stopped ({1}).", "Non installé : {0} à télécharger.": "Not installed: {0} to download.",
    "Un autre téléchargement ou un traitement est en cours.": "Another download or some processing is in progress.",
    "Le modèle est utilisé en ce moment : réessayez ensuite.": "The model is in use right now: try again afterwards.", "Le modèle n'a pas pu être supprimé entièrement.": "The model could not be deleted entirely.",
    "Modèle de transcription installé": "Transcription model installed", "Modèle de compte-rendu installé": "Minutes model installed", "Téléchargement annulé : il reprendra où il s'est arrêté.": "Download cancelled: it will resume where it stopped.", "Le téléchargement a échoué.": "The download failed.",
    // the choice of a model
    "Modèle de transcription": "Transcription model",
    "Modèle pour les comptes-rendus": "Model for the minutes",
    " (votre fichier)": " (your file)",
    " (recommandé)": " (recommended)",
    ", à télécharger": ", to download",
    "Fichier que vous avez ajouté. Il n'a pas été essayé avec cette appli : relisez bien le résultat.": "A file you added. It has not been tested with this app: check the result carefully.",
    "Mémoire graphique : {0} Go": "Graphics memory: {0} GB",
    "Langues : {0}": "Languages: {0}",
    "Licence : {0}": "Licence: {0}",
    "Trop gros pour la carte graphique de ce PC : il sera très lent, ou ne démarrera pas.": "Too big for this PC's graphics card: it will be very slow, or will not start.",
    "La détection de la voix manque : du texte peut être inventé pendant les silences. Ajoutez aussi le fichier ggml-silero-v5.1.2.bin.": "The voice detection is missing: text may be invented during silences. Add the file ggml-silero-v5.1.2.bin too.",
    "Ce modèle ne connaît pas la langue parlée choisie : {0}. Choisissez un autre modèle ou une autre langue.": "This model does not know the spoken language you chose: {0}. Choose another model or another language.",
    "Il sera utilisé une fois installé. En attendant : {0}.": "It will be used once installed. Until then: {0}.",
    "Ajouter depuis un fichier…": "Add from a file…",
    "Pour un PC sans accès à Hugging Face : copiez les fichiers sur une clé USB, puis choisissez-les ici.": "For a PC that cannot reach Hugging Face: copy the files to a USB drive, then choose them here.",
    "Choisissez les fichiers…": "Choose the files…",
    "Copie de {0} : {1} %": "Copying {0}: {1}%",
    "Vérification de {0}…": "Checking {0}…",
    "{0} servira à partir de maintenant": "{0} will be used from now on",
    "Supprimer {0} ?": "Delete {0}?",
    "La copie faite par l'appli sera supprimée. Pour l'utiliser de nouveau, il faudra rajouter le fichier.": "The app's copy will be deleted. To use it again, you will have to add the file again.",
    "Il faudra le télécharger de nouveau pour l'utiliser.": "You will have to download it again to use it.",
    "Ajouté : {0}": "Added: {0}",
    "Déjà sur ce PC : {0}": "Already on this PC: {0}",
    "Copie annulée": "Copy cancelled",
    "Le fichier n'a pas été ajouté.": "The file was not added.",
    // the app's own templates (their French names are kept on disk)
    "Compte-rendu complet": "Full minutes", "Résumé court (10 lignes)": "Short summary (10 lines)", "Actions uniquement": "Actions only", "Décisions & risques": "Decisions & risks", "Traduction anglaise": "English translation", "Q/R technique": "Technical Q&A",
  };

  let english = false;
  const has = fr => Object.prototype.hasOwnProperty.call(EN, fr);
  // The text in the language of the page.
  function t(fr, ...args) {
    if (english && !has(fr)) console.error("no English for: " + fr);
    return (english && has(fr) ? EN[fr] : fr).replace(/\{(\d)\}/g, (all, n) => n in args ? String(args[n]) : all);
  }
  // One or several: French counts 0 and 1 as one, English only 1.
  const many = (n, one, more) => t((english ? n !== 1 : n > 1) ? more : one, n);
  // `make` in another language than the page (what is exported follows the minutes).
  function within(lang, make) {
    const was = english;
    english = lang === "en";
    try { return make(); } finally { english = was; }
  }
  // The texts written in index.html, once, before anything is drawn.
  function page(doc) {
    doc.documentElement.lang = english ? "en" : "fr";
    if (!english) return;
    const swap = s => { const k = s.trim(); return has(k) ? s.replace(k, () => EN[k]) : s; };
    const walk = doc.createTreeWalker(doc.body, 4);  // text
    while (walk.nextNode()) if (walk.currentNode.data.trim()) walk.currentNode.data = swap(walk.currentNode.data);
    // a word with two meanings has its English on its element
    for (const n of doc.querySelectorAll("[data-en]")) n.textContent = n.dataset.en;
    for (const n of doc.querySelectorAll("[placeholder], [aria-label], [title]"))
      for (const a of ["placeholder", "aria-label", "title"]) if (n.hasAttribute(a)) n.setAttribute(a, swap(n.getAttribute(a)));
  }
  const Lang = { EN, t, many, within, page, has, set: l => { english = l === "en"; }, code: () => english ? "en" : "fr" };
  if (typeof module !== "undefined") module.exports = Lang;
  else root.Lang = Lang;
})(typeof window === "undefined" ? {} : window);
