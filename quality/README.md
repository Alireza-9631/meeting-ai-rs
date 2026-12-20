# Quality test (todo Q1)

One facts file per test meeting: what its minutes must say (decisions, tasks
with owner and deadline, dates, figures) and what they must not say
(misspelled names, wrong roles). `tools/score` checks a text against it.

    cargo run -p score -- quality/<meeting>.facts.json results/llm-qwen3.5-9b.md results/m4-minutes.md

`run-m0.ps1 -Facts quality\<meeting>.facts.json` does it after the minutes
and adds a "Quality" table to `results\summary.md`.

How a fact matches: a list of word groups; every group needs one of its
words, on one line (`"scope": "line"`, default: owner and deadline in the
same table row) or anywhere (`"scope": "doc"`). Case, accents and
punctuation are ignored (but `%` is kept); words are whole words, `recrut*`
is a prefix. Keep groups strict enough that a wrong text cannot match by
chance (check each new fact on a text where it should fail).

## Files

- `reunion-lerian-nti-25min.facts.json`: the 25 min French meeting used for
  M0 on the desktop (`meeting_2026-12-19_13-00-00`). **Draft**: written from
  two Qwen3.5-9B minutes, not from the audio. The facts marked "à vérifier"
  (owners of T3 and T4, Marc's role, the spelling of Kildekijhart) must be
  checked against the transcript or the recording before the scores count.

First scores (Qwen3.5-9B, `/no_think`, 19 December): llm-bench 16/18 and
1 wrong ("Josphine"); M4 17/18 and 1 wrong (Marc called president).
