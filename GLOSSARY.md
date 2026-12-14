# Greffier

Greffier records the Mac's screen and sound, during a work meeting or while the user works alone and comments, transcribes and reviews what was said, and writes a meeting's summary, so that the user and their agents can revisit it and find again what was said, done, decided and to be done.

The app's UI and the files it writes stay in French: each term gives its French UI label. The command line speaks English and uses the English terms below (options, messages, JSON keys).

## Recording and files

**Recording** (UI: *Enregistrement*):
What Greffier captured in one go, a meeting or a session, with everything derived from it: media, transcription, review, and a meeting's summary.
_Avoid_: meeting (for any recording), capture, item, entry

**Kind** (UI: *Nature*):
What a recording is, set when it is captured or imported, according to the voices it holds: a meeting or a session. It decides how the recording is processed and where it is shown.
_Avoid_: type, category

**Meeting** (UI: *Réunion*):
The kind of a recording where the user talks with other people.
_Avoid_: call, conversation

**Session** (UI: *Session*):
The kind of a recording where the user is alone and comments what they do or think; it has no summary.
_Avoid_: shadow session, solo, demo, repro, memo

**Capture** (UI: *Enregistrement en cours*):
The act of recording the screen, the Mac audio and the microphone, from the start to the stop.
_Avoid_: recording (for the act)

**Media** (UI: *Média*):
A recording's video and audio file, or audio alone.
_Avoid_: recording, video (when talking about the complete file)

**Recordings folder** (UI: *Dossier d'enregistrements*):
The folder chosen by the user where Greffier keeps all the recordings, one subfolder per recording, as files readable outside the app.
_Avoid_: meetings folder, library, vault, database

**Sheet** (UI: *Fiche*):
A recording's entry file: its properties (kind, date, duration, status…), and for a meeting its brief, its main actions, and the links to the other files.
_Avoid_: meeting note, page

**Identifier** (command line: `identifier`):
A recording's short, stable name for the command line and agents, taken from its folder's date and time (`2026-11-20-0939`), with `-2`, `-3`… when several recordings start in the same minute.
_Avoid_: id, slug, key

**Title** (UI: *Titre*):
A recording's one-line name ("Revue de release"), editable; a meeting's is proposed by its summary.
_Avoid_: subject, name

**Marker** (UI: *Repère*):
An instant marked by the user during the capture, to find it again later on the timeline.
_Avoid_: bookmark

**Trim** (UI: *Recadrer*, *Recadrage*):
Cutting off the part of a media that does not belong to the recording, before the recording is processed. Greffier's window cuts the end (a capture left running after the meeting or the session ended); the core takes any range of the media to keep.
_Avoid_: crop, cut, truncate

**Pin** (UI: *Épingler*, *Épinglées*; command line: `pin`, `pinned`):
A mark the user puts on a meeting to keep it first in the sidebar whatever its date; the sheet's `epinglee: true`.
_Avoid_: favourite, star, bookmark

**Import** (UI: *Importer*):
Adding a recording from existing files (video or audio only, with or without a transcription, with or without a meeting's summary); processing resumes at the first missing stage.
_Avoid_: migration

## Processing

**Processing** (UI: *Traitement*):
The chain of stages that turns a media into a reviewed transcription, and a meeting's into a summary too.
_Avoid_: pipeline, job

**Stage** (UI: *Étape*):
A link in the processing: Transcription, Review, and for a meeting Summary.

**Transcription** (UI: *Transcription*):
A recording's text, split into timestamped utterances attributed to speakers; also the stage that produces it.
_Avoid_: subtitles, verbatim

**Utterance** (UI: *Réplique*):
A continuous passage from a single speaker in the transcription, with its start and end timestamps.
_Avoid_: segment, line

**Speaker** (UI: *Locuteur*):
A distinct voice in a recording (SPEAKER_00, SPEAKER_01…), which can be given a name. A meeting's speakers are detected, and two of them can turn out to be the same voice and be merged; a session has one, the user.
_Avoid_: person, participant

**Speaker count** (UI: *Nombre de locuteurs*):
The number of voices expected in a meeting, given before processing to diarize the speakers better; "détecté" (detected) if it is not given.
_Avoid_: people, participants

**Lexicon** (UI: *Lexique*):
The list of proper names, trade words and known transcription errors with their correct form, used by the transcription and the review and enriched at each recording.
_Avoid_: dictionary, glossary

## Review and correction

**Review** (UI: *Relecture*, *Relecture IA*):
The automatic stage where an AI fixes the certain errors in the transcription, changes speakers when the conversation proves it and flags doubtful passages.
_Avoid_: AI review (except in the UI), revision, proofreading

**Relisten** (UI: *Réécoute*):
The re-transcription of a doubtful passage, isolated from the media, so that the review can settle it.

**Passage to check** (UI: *À vérifier*):
A passage the review could not settle, even after relistening, and that the user must listen to.
_Avoid_: doubt, highlighted passage

**Correction** (UI: *Correction*):
A change made by hand by the user to the transcription or the speakers.
_Avoid_: review, edit

## Summary

A session has no summary: its reviewed transcription is what the user and their agents use.

**Summary** (UI: *Bilan*):
The written synthesis of a meeting: brief, named speakers, topics covered, decisions, actions and open questions, with timestamps.
_Avoid_: recap, minutes, notes

**Topic** (UI: *Sujet*):
A point covered during a meeting, timestamped at its start in the summary; the topics form the timeline's chapters.
_Avoid_: theme, chapter, title

**Decision** (UI: *Décision*):
A choice agreed on during the meeting, recorded and timestamped in the summary.

**Action** (UI: *Action*):
A thing to do coming out of the meeting, in the form "who — what — deadline", which can be checked off in the summary.
_Avoid_: task, todo

## Agents

**Agent session** (UI: *Session Claude*):
A run of the Claude agent on a recording, for its review or its summary, kept so that it can be resumed.
_Avoid_: session (alone)
