## Agent skills

### Issue tracker

Issues live in GitHub Issues for FredeAlexandre/greffier, managed with the `gh` CLI. See `docs/agents/issue-tracker.md`.

### Triage labels

Uses the five default labels: needs-triage, needs-info, ready-for-agent, ready-for-human and wontfix. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: one `GLOSSARY.md` and `docs/adr/` at the repo root. See `docs/agents/domain.md`.

### Shared Mac

Agents run in parallel on the user's own Mac, while they use it. Before running the app, its tests or its engines, read `docs/agents/isolation.md`.
