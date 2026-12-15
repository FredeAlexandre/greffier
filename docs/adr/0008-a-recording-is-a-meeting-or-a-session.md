# A recording is a meeting or a session, by the voices it holds

Greffier is used outside meetings too: the user records themself working and commenting, then asks an agent, through the command line, to fetch that recording and use it in a thread. Treated as a meeting, such a recording would be diarized, get a summary of decisions and actions that do not exist, and mix with the meetings in the sidebar and the overview. So what Greffier records is now a **recording**, and each recording has a **kind**: a **meeting** (the user talks with other people) or a **session** (the user is alone). A session is transcribed with a single speaker, the user, and reviewed, and it has no summary: its reviewed transcription, its markers and its media are what the user and their agents use.

## Considered options

- **Kinds by purpose** (meeting, interview, demo, bug repro, voice memo, talk listened to): rejected. Greffier cannot tell at capture time whether the user is going to reproduce a bug, give a demo or think aloud, and nothing in the capture or the processing differs between them; the purpose belongs to what the agent does with the recording afterwards. What does change the processing is whether the user is alone: with others, speakers are diarized, named and merged, and decisions and actions are attributed; alone, none of it applies. An interview is a meeting, a voice memo is a session without the screen, a talk listened to is a meeting the user does not speak in. Which sources are captured stays a capture option, not a kind.
- **Keeping `Meeting` as the name of the whole and giving it a kind**: rejected, `meeting.kind == Session` says the opposite of what it means.
- **Session, capture, séance or take for the whole**: rejected. *Session* is the user's own word for the solo kind, *capture* already names the act of recording in the code (the `capture` crate), and nobody says *séance* or *prise*. *Recording* (*Enregistrement*) is the user's word ("m'enregistrer") and the interface's ("Enregistrer").

## Consequences

- *Recording* stops meaning the act and the file. The act is the **capture** (`Status::Capturing`, `CaptureInterrupted`; the interface still says « Enregistrement en cours »), the file is the **media** (`Role::Media`), as imports already call it. These words are freed first, then `Meeting` becomes `Recording` (`RecordingId`, `recordings()`…), so that `recording` never means three things at once in the code.
- The agent's review and summary sessions become **agent sessions** (`AgentSessions`), so that *session* names the kind alone.
- This amends ADR 0001: the meetings folder becomes the **recordings folder**, still one subfolder per recording named `YYYY-MM-DD HHhMM - Title`. In it, the sheet's suffix becomes `fiche.md` (its role, like `bilan.md` and `transcription.md`, whatever the kind) and the media's `média.mp4`. The sheet gains `nature: reunion | session` and its `sessions:` key becomes `sessions_claude:`. A sheet without `nature` is a meeting; Greffier reads the old file names and keys and renames them when it loads a recording.
- A session's title is not proposed by a summary.
- The command line names a recording (`greffier show <recording>`), its JSON says `recordings` and `recording` with a `kind` key, `list` and `search` take `--kind meeting|session`, and the socket protocol moves to version 5 (version 4 added `pin`).
- Where sessions are shown in the window, and whether each kind gets its own subfolder, are left to a later decision.
