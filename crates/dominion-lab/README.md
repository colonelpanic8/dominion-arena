# Dominion Lab

Run local two-player experiments from a CLI or a T3 researcher. Write just enough
policy to reach a question. When a policy runs out, the case stops on the actual
engine choice. Group similar gaps, patch a rule, or play alternative answers
from the same prefix. A complete script can play either seat through game end.
No Arena account, model call, server, socket or live opponent is involved.

## First experiment

Build from the workspace root with `cargo build --release --locked -p dominion-lab`.
Use the resulting `target/release/dominion-lab` on your PATH. Save this
mechanics example as `deals.toml`.

```toml
name = "opening"
seed = 101
count = 4
swap = true

[board]
cards = ["Village", "Smithy"]
landscapes = []
colonies = false
shelters = false
setup_seed = 9

[play]
turns = 5
steps = 200
policies = [
  'if s.play("Copper") >= 0 { return s.play("Copper"); } ask("buy")',
  'if s.play("Copper") >= 0 { return s.play("Copper"); } ask("buy")'
]
```

Run `dominion-lab simulate deals.toml`, then `dominion-lab inspect opening --case 0`.
Each copy of the opening stopped after playing its Coppers. Read
[the policy interface](POLICIES.md) or run `dominion-lab policy-help`.
Give a new, immutable name to each change. JSON and TOML have the same fields.
A dash accepts JSON on standard input.

```sh
dominion-lab resume - <<'JSON'
{"name":"patch","parent":"opening","group":"buy","play":{"rules":["if s.coins >= 3 { s.buy(\"Silver\") }",""]}}
JSON
dominion-lab pending-decisions patch
dominion-lab timeline patch --case 0 --find Silver
dominion-lab inspect patch --case 0 --at 0 --full
```

Rules apply to roles, which follow the swap. The update lets role 0 handle a
purchase of Silver when affordable. Other cases still ask. `resume` retains
completed rows and rows outside the selected group. `fork` selects only the
matching open positions, or rewinds a single case by specifying `case` and
`at`, even in a finished game. Indices begin at zero. `at: 20` means replay
20 answers, then decide the 21st.

```sh
dominion-lab fork - <<'JSON'
{"name":"play","parent":"opening","case":0,"at":0,"samples":8,"sample_seed":51,"first":"s.play(\"Copper\")"}
JSON
dominion-lab fork - <<'JSON'
{"name":"pass","parent":"opening","case":0,"at":0,"samples":8,"sample_seed":51,"first":"s.act(\"end-phase\")"}
JSON
dominion-lab compare play pass --role 0
dominion-lab export play --events --answers > play.jsonl
```

These branches intentionally end in more questions. Expect eight unknown
pairs. Measure a prespecified interim outcome or extend both children before
drawing conclusions about wins. To stop a whole batch at the first interesting
point in each game, supply a condition such as
`play.breakpoint = 's.role == 0 && s.coins >= 5'`. A labelled breakpoint can
divide the cases into branches.

## Check a policy's actual moves

A strategy can lose because of a mistake in its implementation. Inspect
what was played before changing the strategy. For example, on a board with
Coffers, look for spending after the last Buy. Some kingdoms can use those
coins, so check the actual options before calling this a mistake.

```sh
dominion-lab audit patch --role 0 --when 's.buys == 0 && picks.len() == 1 && s.action(picks[0]) == "spend-coffers"'
```

This small example has no Coffers. To practice with a choice that did occur,
find the first Copper in each case, then rewind two of those choices together.

```sh
dominion-lab audit opening --when 'picks.len() == 1 && picks[0] == s.play("Copper")'
dominion-lab fork - <<'JSON'
{"name":"skip","parent":"opening","positions":[{"case":0,"at":0},{"case":1,"at":0}],"first":"s.act(\"end-phase\")"}
JSON
```

Audit replays saved answers in pages of 1–100 cases. Follow `next_from` with
`--from` until null. It returns the number of matching moves and the first
match per case in `positions`. Use this array in two sibling forks with the
same parent, changing just `first`. The forks follow parent order. A case
can appear only once in the list. Select positions by the available
information before the decision for a prospective test. Selecting by the
recorded answer identifies opportunities in that particular policy.

## MCP

Configure the absolute path to the binary with argument `mcp` as a local
stdio server. The MCP `simulate`, `resume`, `fork`, `inspect`, `timeline`, `audit` and
`compare` tools use the same request fields as the CLI. Send objects directly.
Scripts travel inline. `policy_help` gives the language reference, `run_spec`
shows scripts and limits, and `results` pages through case records.
`list_runs`, `pending_decisions`, `pause` and `continue_run` let an observer
track and interrupt a batch. Scripts cannot invoke a researcher. A coordinator
reads the gaps and supplies new rules.

Only use trusted scripts on a local machine. Operation and size limits bound
ordinary mistakes. There is no hostile-code isolation. The coordinator can
read both players' private decisions. Never expose the process on a public
endpoint or put private position data in a public report.

## Reproducibility and scoring

- Specify the full board. `board.setup` maps card names to arrays of card
  names. Unspecified setup choices, including Shelters and Colonies, are fixed
  once using `setup_seed`. Deal seeds are consecutive. `swap` plays the same
  deal twice, switching policies between seats. Role 0 starts only in the first.
- Each case stores the ordered legal answers, the hidden-sample markers and a
  summary. A branch without `samples` preserves the exact world. With
  `samples`, the agent table permutes cards inside the deciding seat's hidden
  knowledge pools and reseeds future randomness. The deciding view must stay
  unchanged. This works at a reaction as well as at a turn. It does not infer
  a probability distribution from opponent behavior. Opponents continue to
  respond using their own views. Future shuffles may consume randomness
  differently after a decision changes.
- `compare` requires identical ordered matching keys covering setup, deal,
  seat assignment, and for forks the exact prefix and sample markers.
  A normal win scores one, a tie half. Only normal Province, Colony or pile
  endings score. Unknowns contribute zero to the lower bound and one to the
  upper bound. These bounds describe missing outcomes. Estimate sampling
  uncertainty separately, clustering swapped seats by deal and repeated
  branches by their shared starting position as appropriate.
- A batch marked complete has recorded every scheduled case. Check
  `statuses` before treating it as a set of finished games. A limit stops
  before the next decision over budget. The turn may already have started.
  Row VP and owned-card counts are diagnostics. `export` emits one JSON
  object per case. The deck, VP and turn arrays use physical seats.
  `role_seats` and `role_points` give the physical seat and result of each
  policy role. Summaries label both `role0` and `role1`. `--events` adds the
  engine's events, `--log` adds the public log as displayed by `inspect`,
  and `--answers` includes private choices. These options can be combined.
- Keep the original build and `dominion-lab plan NAME` with the records.
  Inspect and fork reconstruct a table by replay. Rules, option ordering and
  RNG behavior can change across engine releases. Keep unrelated builds in
  separate state directories.

## Storage and recovery

A private directory per run under `$XDG_STATE_HOME/dominion-lab` (default
`~/.local/state/dominion-lab`) holds an immutable plan and a file per saved
case. The plan is published before work starts. An exclusive writer lock and
synced atomic case writes let readers observe progress. Keep parents until
every child batch is complete. `dominion-lab pause NAME` stops workers between
cases. `dominion-lab continue NAME` clears that pause and fills only missing
cases using the original plan. After a crash, an interrupted case starts
again from its saved input. Completed cases are never replaced.

Optional settings in `$XDG_CONFIG_HOME/dominion-lab/config.toml` (default
`~/.config/dominion-lab/config.toml`) or `--config PATH` are `state` (directory),
`jobs` (default 4), `seconds` (CLI time slice, unlimited by default) and
`mcp_seconds` (default 20). Override with `--state`, `--jobs` and `--seconds`.
A time slice finishes running cases. Use `continue` when `complete` is false.
Per request the maximum is 4,096 rows after expansion, 100 turns per player
and 5,000 answers including inherited history.
