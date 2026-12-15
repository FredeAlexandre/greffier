---
name: greffier
description: Find what was said in the user's recordings (recorded meetings and solo sessions; réunions, sessions, enregistrements) with the `greffier` command line, and act on them as the Greffier app does. Use when the user asks what was said, decided or to be done in a meeting, refers to a meeting by day or topic ("la réunion de mardi", "on a parlé de X"), refers to a session where they recorded themself working ("ma session de ce matin"), or wants a recording imported, processed, renamed or its speakers, transcription or actions corrected.
---

# Greffier

Greffier records the user's meetings, and sessions where they work alone and comment, and keeps each recording as open files in their recordings folder: a summary (brief, timestamped topics, decisions, actions), a transcription split into timestamped utterances by speaker, and a sheet. `greffier help` gives the exact syntax of every command; read it once per session before the first command.

The command line speaks English: commands, options, messages and JSON keys. Recording content (titles, summaries, transcripts, speaker names) is in the language it was recorded in; quote it as is.

## Finding what was said

1. **Locate.**
   - A recording named by its day: `greffier show 2026-11-20` gives its outline (brief, timestamped topics, decisions); `greffier list --date 2026-11-20` first if that day has several.
   - A topic: `greffier search <words>` returns, per recording (most recent first), the summary lines, then the utterances, each with its timestamp. Search in the recordings' language, the word stem (`bookmark`, not `bookmarks`), two or three distinctive words rather than a sentence; quote an exact phrase (`'"fiscal year"'`). On a broad topic, start with `--in summary`; narrow with `--since`/`--date`/`--speaker` when the last line says results were left out, and look for the recording whose title carries the topic.
   - A session, where the user is alone ("ma session", "je me suis enregistré"): `--kind session` on `list` and `search` leaves the meetings out, `--kind meeting` the sessions. `list` marks a session with `session` before its title; `--json` always says `kind`.
   - Done when you hold a recording identifier (`2026-11-20-0939`) and a timestamp for each part of the question.
2. **Read a window**, when the outline does not answer already. `greffier show <id> --transcription --from <t-2min> --to <t+3min>` around each timestamp found. A whole transcription runs to tens of thousands of tokens: always give `--from`/`--to`, and widen the window rather than drop it. A decision can sit in the brief rather than in the decisions list; `--summary` gives the full summary. Done when the passage answers the question in the speakers' own words.
3. **Answer with sources.** Cite each fact with its recording and timestamp: "Revue de release (2026-11-20-0939), 1:25:40, Jérôme: …". Say when a speaker's name ends with ` ?`: it is the summary's guess, not a confirmed name.

## Acting on recordings

Writing commands (`import`, `process`, `redo`, `rename`, `speaker`, `correct`, `resolve`, `check-action`, `pin`, `unpin`, `stop`, `delete`) are carried out by the Greffier app, which the command line starts without a window if it is not running; reading commands never start it.

- **Processing spends the user's Claude usage** (the review and the summary run `claude`) and lasts minutes to an hour: run `import`, `process` or `redo` (`transcription`, `review` or `summary`) only when the user asked for it.
- **Follow processing** with `greffier status <id>`. `--wait` blocks until the end, so give it a `--timeout` shorter than your command time limit and poll `status` after exit code 4.
- **Name things as `show` numbers them**: speakers from `show <id> --speakers`, utterances from `show <id> --transcription --numbers`, actions from `--actions`, passages to check from `--passages` (settled with `resolve <id> <passage> accept|keep|reopen|correct <text…>`). Read the view right before changing it.
- **Importing a session**: `import` adds a meeting unless given `--kind session`; pass it when the user recorded themself alone.
- **Trimming is the user's**: `import` never trims; if the user wants a long recording trimmed (a capture left running), import with `--no-process` and tell them to use « Recadrer… » in Greffier's window, then process. `process` refused with "Greffier proposes an end for this recording…" (or "still looking for the meeting's end") means a trim waits for the user in the window (trim, or keep the whole recording): tell them, do not retry.
- **Pin** a recording the user wants kept at hand (`greffier pin <id>`): it stays first in Greffier's sidebar, which otherwise lists only the last two weeks and what waits for the user; `unpin` removes it. `list --json` and `show --json` say `pinned`.
- **`delete`** moves the recording to the Mac trash: run it only on the user's explicit request, then with `--yes`.

Exit codes: 0 done, 1 refused (the message says why), 2 wrong usage (check `greffier help`), 3 Greffier out of reach, 4 `--timeout` elapsed while processing goes on.
