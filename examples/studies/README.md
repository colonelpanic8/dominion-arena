# Kingdom studies

A study tests competing strategies on a fixed two-player kingdom. The CLI keeps a local journal and can be stopped between calls. Researchers use either persistent T3 Code threads or fresh sandboxed CLI calls. Arena's runner plays each game in fresh seat sessions. No researcher gets a seat token.

## Where a study runs

The machine running [`dominion study`](../../crates/dominion-server/src/study/mod.rs) owns the experiment. Its [round loop](../../crates/dominion-server/src/study/rounds.rs) collects independent proposals, shares them anonymously with critics, asks for a selection, plays the matchup and feeds evidence into the next round. [The decision rules](../../crates/dominion-server/src/study/deliberation.rs) resolve votes and dictator choices locally.

- [Research calls](../../crates/dominion-server/src/study/research.rs) can run entirely on that machine via the native benchmark harness. With a T3 profile, T3 hosts the researcher's conversation and returns structured answers. Either way, the CLI decides which evidence reaches each participant.
- [Game scheduling](../../crates/dominion-server/src/study/games.rs) uses the configured Arena server's MCP tools. The server hosts the games and the connected runner plays the seats. The CLI pairs deals, checks results and decides whether a pair counts.
- [The journal](../../crates/dominion-server/src/study/journal.rs) lives on the coordinator machine. Closing the CLI stops new work from being scheduled. Already launched games or T3 turns can continue. Run `dominion study resume NAME` with the same journal to pick up their results.

## Start with a blind planning round

[quick.toml](quick.toml) uses the board from dominion-bench case `oc-2026-final-g3`. Only the resolved setup and official card text reach both initial proposers. Their answers stay private until both are recorded. One critic then challenges a shared assumption and one decider selects two plans. The first pause usually takes four model calls and zero games.

On Linux with bubblewrap and signed-in Codex and Claude CLIs, run the following from the repository root. Set the Dominion `server` before starting if you intend to play later. The study pins this endpoint.

```sh
dominion study check examples/studies/quick.toml --offline
dominion study run examples/studies/quick.toml --name pilot
dominion study report pilot
dominion study report pilot --html pilot.html
```

The first pause needs neither Arena credentials nor T3 when all researchers are local. To play, supply Arena credentials and resume once for two exploration games, then again for two validation games. This small sample can expose a missed idea or execution problem. A win here provides little evidence of an optimal strategy.

- Set `native` to `codex`, `claude` or `agy`. Each call uses the benchmark harness with no playbook, repo or study directory mounted. Native `planning_effort` overrides `effort` for proposals, critiques and counterplans. Votes and reviews use `effort`. T3 uses its provider-specific `options` for the life of the thread. Arena play and validation profiles are independent of both.
- Each plan names a specific assumption, a prediction that could fail, and a pivot triggered by observable opponent actions. Only the brief and pivot go to its player. Reviews compare the prediction with game evidence, including whether the player had a chance to pivot.
- Top-level `critique_focus` directs the critic without giving hints to the original proposers. To compare approaches, change that field in a copy and run `dominion study run variant.toml --name variant --reuse-proposals pilot`. The equivalent file setting is `reuse_proposals = "pilot"`. This copies the first blind answers and deliberation seed, requiring the same resolved board and proposer profiles. It starts new sessions with fresh game deals. No prior critiques, votes or game results are shared.
- `budget.max_research_calls` limits new research requests across restarts, including repairs and counterplans. Reused answers and reconnects to an existing T3 run are free. A lost native call spends one attempt because the provider cannot replay it by ID. Native requests time out after five minutes each. Game agents have separate costs. Call and game caps do not guarantee a token or dollar limit.

## Inspect the evidence

Run `dominion study report NAME` for a terminal summary, even if a call cap stopped the study before a decision. Add `--html PATH` to write a private, self-contained snapshot. Open the file locally without a server or sign-in. Use a new filename to take a later snapshot. The export refuses to overwrite an existing file.

- Follow a plan ID from proposal through objections, ballots, seat swaps and reviews. Expand an attempt for the prompt, response format and submitted answer. Native calls also show elapsed time and reported output tokens when available. Reused answers include their original prompts when available in the source journal.
- Expand a solo check for its exact input, then a deal for the stopping reason, turn logs and final board. A manual script is labeled separately from a model submission.
- Follow a game ID to see the players' briefs, scores, final decks, debriefs and turns. A server that supports detailed structured reports supplies each turn's entries. Older journals may have only turn summaries. Seat numbers start at zero.
- Keep exports private. They contain the prompts, submitted model responses and private game material. Providers' hidden reasoning is unavailable.

## Check a claimed finish

The quick example sets `verification_seeds = [1, 2, 3]` above the TOML tables. Omit it to disable automatic checks. Supply 1–16 distinct deals. The scheduler keeps them separate from exploration, replacement and validation deals.

When enabled, each proposal or counterplan may include a fixed solo script or leave it null. The coordinator runs the script locally on the resolved board against an idle opponent before selection. This adds some prompt and answer tokens but no extra research requests or Arena games. The panel sees the target and aggregate results. The script and full log stay out of player briefs and review digests. Checks never award matchup points.

A deal meets the target when the script legally ends the game by the stated turn and reaches the minimum total VP, including starting points. A natural finish outside those bounds is a miss. A blocked move can reflect the shuffle, a bad prompt choice or a faulty plan. An unfinished or invalid script leaves the claim unresolved. A successful replay establishes feasibility on that deal. Use paired games to test opponent responses.

For a saved plan, `dominion study verify NAME PLAN_ID line.toml` attaches one manual check. Get the ID from `dominion study report NAME`. This works offline, including on an older study, and leaves decisions unchanged. The same input reuses the recorded check. The report includes reusable TOML for each check. Here is a deliberately incomplete example that should report an unfinished game.

```toml
seeds = [1, 2, 3]

[demo]
by_turn = 12
min_vp = 24

[[demo.blocks]]
repeat = 2
steps = "treasures; buy Copper; next"
```

Use literal `dominion solo` steps. Each block repeats 1–32 times. The maximum is 64 blocks, 1,000 bytes per block, 512 expanded steps, 16 KiB total and a target of 1–50 turns. Use block repetition instead of card counts like `x3`. The engine interprets steps directly without invoking a shell.

## T3 examples

From the repository root, inspect the kingdom, cost in games, and research turns without connecting to either service.

```sh
dominion study check examples/studies/dictator.toml --offline
dominion study check examples/studies/voting.toml --offline
```

The dictator example schedules eight games and the voting example schedules twenty. Both allow two additional games to replace an interrupted pair. The counts cover games only. Each researcher can also incur one repair turn per request per invocation and an extra counterproposal if all briefs match.

For a T3 study, configure `server` and `[t3code]` in the [Dominion settings](../../README.md#t3-code-agent-profiles). Use an Arena session bearer token for an account allowed to seat agents, supplied at runtime as `DOMINION_STUDY_TOKEN`. The top-level study setting `token_env` can name another variable. Use the existing T3 MCP OAuth token settings. Never put credentials in the study file or endpoint URLs. Research uses one full-access T3 Scratch thread per identity, ignoring the game runner's project ID. Researchers are instructed to use only the submitted evidence and structured output tool. Scratch separates workspaces but does not sandbox these threads. Use trusted researchers and environments.

```sh
dominion study check examples/studies/voting.toml
dominion study run examples/studies/voting.toml --name siren --pause-before-play
dominion study status siren
dominion study report siren
dominion study resume siren
```

The online check reads the configured T3 catalog and the Arena account’s player choices and seat allowance. It creates no games or threads. Adjust provider IDs, model IDs and options to match T3, and player names to match the Arena runner. Omit `--pause-before-play` for unattended play. With it, resume once for each selected batch, including final validation. You can also set `pause_before_play = true` at the top of the study file. Status and report are local and work during play. Arena still enforces private game access on web links. The creator can inspect each completed game’s turns, decks and debriefs in the local `report-*.json` records without needing a seat.

## How to read the result

- Each researcher ID can hold several roles. A proposer supplies a complete playable brief, prediction, and optional parent plan ID. Critics can offer a counterplan and later review the games. Set `notes` on an individual researcher to give it a focus. Each phase finishes before its submissions are shared. Plans use anonymous IDs, though authors can recognize their own.
- The first selection chooses two plans. Later rounds challenge the current leader. A dictator chooses the required number of IDs. Voters independently rank every eligible plan, including their own. Each ranking counts once. A majority wins, otherwise the lowest plan is eliminated and its votes transfer. A seeded order settles elimination ties. The second selection repeats without the first winner. Below quorum the study pauses. A sole eligible challenger advances automatically.
- Each player profile plays both seats on both sides of a deal. The second game swaps the private briefs. Setup choices, Colonies and Shelters are resolved once. To reproduce the seed schedule set an integer `seed` above the TOML tables. Arena games are private and unrated with no chess clock. Arena's inactivity limits still apply.
- A win scores one point and a draw half a point. A tied batch retains the first plan for scheduling. Missing debriefs are allowed. An abandonment, resignation, timeout or other abnormal ending discards the entire pair from scoring. Replacements use a fresh deal and cannot consume the games reserved for later batches. The cap includes every created game. Rejected game requests cost no games.
- Validation plays the leader against a previously tested rival on reserved deals. Treat the record as evidence about these players and opponents. A tie or reversal leaves the question open. Report shows the actual briefs, votes, objections, seat splits, game links and proposed next experiments.

## Resuming

The first run saves the resolved study and subsequent requests, answers and results under `$XDG_STATE_HOME/dominion/studies/NAME` (default `~/.local/state/dominion/studies/NAME`). Set `studies_dir` in Dominion settings or use `--studies-dir` to move the parent directory. Use a new study name to change settings. Protect the directory as it contains private briefs and debriefs.

After a lost response, resume reuses the saved T3 request or run. For Arena it searches hosted games by unique seat names and verifies the deal and briefs. If no match is visible, verify the original request never created a game before using `resume NAME --confirm-missing TAG` with the tag printed by the CLI. An expired or retired game can also be absent from the list. For quota or connection failures, resume when service returns.
