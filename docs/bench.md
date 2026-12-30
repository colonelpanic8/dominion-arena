# Benchmarks

`dominion bench` runs [dominion-bench](https://github.com/colonelpanic8/dominion-bench)'s
two benchmarks, asking models the way the runner does: Antigravity (`agy`), Codex and
Claude Code each in its bubblewrap sandbox, OpenAI and Anthropic directly (`--backend
agy|codex|claude|openai|anthropic`, or `dry-run` to ask nothing). It reads the bench from
`--bench-dir` (default `$DOMINION_BENCH`, else `~/projects/dominion-bench`) and the
playbook from `--playbook` (default `$DOMINION_PLAYBOOK`, else
`~/projects/dominion-playbook`); the native sandbox's PATH and hosts come from
`sandbox_path` and `network_allow`.

```sh
dominion bench kingdom check|list|render CASE|sandbox [--rev REV] DIR CASE...
# Blind analyses of cases or an ad-hoc kingdom at each playbook revision, side by side:
dominion bench kingdom eval --backend agy --model gemini-4-neon-high \
  --rev HEAD --rev WORKTREE --id lackeys --kingdom "Lackeys,Rope,..." --landscapes "City Gate" \
  [--mode inline|agent] [--samples N] [--concurrency N] [--out DIR] [CASE...]

dominion bench decision inspect ARCHIVE      # the decisions in an agent's archive
dominion bench decision capture ARCHIVE --decision '#15' --id CASE --best "Buy Torturer" ...
dominion bench decision show CASE [--diff] [--mode clean] [--playbook-rev HEAD]
dominion bench decision run [CASE...] --backend codex --samples 5 --playbook-rev WORKTREE \
  [--mode exact|clean] [--strip-thinking] [--strip-analyst] [--out report.json] [--archives DIR]
dominion bench decision compare base.json candidate.json
```

`kingdom eval` builds a sandbox per run holding only the revision's `AGENTS.md`,
`context`, `skills` and `data` and the kingdom's brief, never a key. Inline mode sends the
analysis files, the brief and its card ratings in one message; agent mode starts the agent
in the sandbox to read it and run the ratings lookup (native backends only). Each analysis
lands in `OUT/<revision>/<kingdom>-sN.md` with its record and exchange, and `summary.md`
lays them side by side under the revisions' diff.

A decision case keeps the exact prefix the agent saw and the game state then. `--playbook`
/ `--playbook-rev` patch the playbook's sections of the brief and every playbook file the
agent read (through `.agents/skills` or `.claude/skills` too) at the lines it read; a file
the revision lacks reads as an error. `run` replays each case (`exact`: the prefix, to a
CLI as one transcript or to an API as its own conversation with the original tools;
`clean`: a history-free prompt from the state) and grades the answers by the case's
rubric.
