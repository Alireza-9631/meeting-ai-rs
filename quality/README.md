# Quality test (todo Q1)

One facts file per test meeting: what its minutes must say (decisions, tasks
with owner and deadline, dates, figures) and what they must not say
(misspelled names, wrong roles). `tools/score` checks a text against it.

    cargo run -p score -- quality/<meeting>.facts.json results/llm-qwen3.5-9b.md results/m4-minutes.md

`run-m0.ps1 -Facts quality\<meeting>.facts.json` does it after the minutes
and adds a "Quality" table to `results\summary.md`.

How a fact matches: a list of word groups; every group needs one of its
words, on one line (`"scope": "line"`, default: owner and deadline in the
same table row) or anywhere (`"scope": "doc"`), and none of the words in
`"none"` may be there. Case, accents and
punctuation are ignored (but `%` is kept); words are whole words, `recrut*`
is a prefix. Keep groups strict enough that a wrong text cannot match by
chance (check each new fact on a text where it should fail).

## Files

- `reunion-lerian-nti-25min.facts.json`: the 25 min French meeting used for
  M0 on the desktop (`meeting_2026-12-19_13-00-00`): 22 facts, 4 forbidden.
  Checked on 20 December against the whisper.cpp transcript. People: a chair
  (« président », never named), Marc (secretary of this meeting, commercial
  side), Nicolas (HR director); Joséphine (financial director) absent.
  The departing employee's name is not reliable in the transcript
  (Kildekijhart / Hilde Gerhards / Kierhart), so no fact depends on it.

Scores of the 19 December minutes (Qwen3.5-9B, `/no_think`):

| minutes | found | wrong |
|---|---|---|
| llm-bench | 18/22 (82 %) | "Josphine"; recruitment given to the chair |
| M4 | 19/22 (86 %) | Marc called chair; Nicolas called sales director; recruitment given to the chair |

Both put the recruitment on the chair, while Nicolas offers to launch it
himself: who says what is lost in a single-track transcript (todo Q3, Q4).
