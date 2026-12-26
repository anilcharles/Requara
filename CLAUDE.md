# Requara

Web app, desktop app, server, CLI and website live in this repository. How to build and
test them: [CONTRIBUTING.md](CONTRIBUTING.md). Follow the checklists listed there that fit the
change.

## Before a change is done

Every change to a feature or to behaviour is checked by the `match-checker` subagent
([.claude/agents/match-checker.md](.claude/agents/match-checker.md)) before it is called
done. This is an explicit request to use that subagent.

- Run it once the change is complete, on the diff (commit range or PR). Don't tell it which
  places you think are affected.
- Fix what it reports, or say why it is right as it is. Run it again only on what you fixed.
- Put what it could not check in your final answer, in plain words.
- If `match-checker` isn't listed as an agent type, start a general-purpose subagent on
  Opus and tell it to follow that file.

Not needed for changes nobody can notice: dependency bumps, CI, tests only, refactors.

A change to the website (`site/`, or docs the site is built from) also goes through
[site/CHECKLIST.md](site/CHECKLIST.md) before it is called done.
