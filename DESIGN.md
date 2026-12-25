# Dominion Arena

Open the [visual reference](design/index.html) locally to see the artwork, colours
and controls using the web client's stylesheets. This guide applies to the client,
documentation and graphics. Keep it in the repository so people and agents use
the same rules.

## Identity

The centre card doubles as a castle with a diamond window. Describe AI play
in words, for example “Play Dominion with people and AI.” Label who controls
a seat explicitly, including when control changes.

| Use | Artwork | Colours |
| --- | --- | --- |
| First appearance, docs and announcements | [Full logo](crates/dominion-web/assets/dominion-arena.svg) | Brown tower and lettering, orange cards and Arena, on parchment |
| Lobby banner and light surfaces | [Castle](crates/dominion-web/assets/castle.svg) | `--brand-ink` and `--brand-orange` on `--parchment` |
| Dark header and game surfaces | [Reversed castle](crates/dominion-web/assets/castle-on-dark.svg) | `--text` and `--gold` |
| Browser tabs and icons under 24 px | [Favicon](crates/dominion-web/public/favicon.svg) | Solid parchment field, wider gaps and a larger diamond |

Leave at least one battlement's width around the mark. Keep the arch and window
transparent. Use the supplied lettering at larger sizes. In tight spaces, use
the castle alone. Give a standalone logo the accessible name “Dominion Arena”
and use empty alt text when the name appears beside it.

Use `BrandBanner` on the lobby and score rail. The narrow lobby shows just the
castle. Use `Wordmark` on parchment for the site header, About panel and game
loading screen. On a dark game surface the reversed castle can accompany the
game title or result. Keep it clear of cards and player indicators.

## Colour and type

[tokens.css](crates/dominion-web/assets/tokens.css) holds the values. The brand
colours belong on light surfaces. In the dark client, use these roles.

| Role | Tokens |
| --- | --- |
| Page, translucent panel, overlay, opaque surface | `--bg`, `--surface`, `--panel`, `--panel-2` |
| Names, body, captions, disabled text | `--text`, `--text-soft`, `--text-muted`, `--text-faint` |
| Current seat or selection, important numbers, frames | `--gold`, `--gold-pale`, `--gold-deep` |
| Focus and active toggles | `--ember`, `--copper` |
| Success and failure | `--good`, `--bad` with a label or icon |
| Players | `--seat-0` through `--seat-5` in seat order |

Use `--title` for display headings, `--ui` for controls and prose, `--num` for
scores, clocks and ratings. Preserve the fallbacks for clients without the asset
cache. Add a token for a reusable role. Keep one-off material shading local.
Keep the card faces and their type colours intact. Use the Arena palette for
controls, counts, and player indicators around the cards.

## Building a screen

Use the dark `--rail` for navigation. The selected tab gets an ember edge and
gold label. Pair navigation icons with their labels. Use `Fieldset` in the lobby
and `.panel` with an initial `h2` or `h3` elsewhere. Both use a diamond, a title
and a thin rule on one line. Let the painting show between panels. Buttons share
`--gold-face`, `--copper-face` and `--stone-face` across the site.

Start with `--ui-size` for text and `--control-height` for actions. Use `--gap`
between related controls and `--inset` for panel padding and the space between
groups. Keep the main action beside its status. Wrap toolbars and forms before
shrinking labels. Put each `Switch` inside a label so the text toggles it too.

Let short lists and chat grow with their contents. Give long lists a scroll
area and keep their actions reachable. On narrow screens, stack details below
the list as in History, or move filters above the grid as in Cardlists. Keep
wide data rows and their headings in one horizontal scroll area. Preserve card
proportions and the game table's computed layout when tightening its controls.

On a series' page each side keeps its seat colour and its half of the page. A coach's
brief is a letter on `--parchment`, sealed in that colour until it can be read. Keep
paper for briefs, and set everything said about them on the dark surface.

| Intent | Lobby | Other Arena pages |
| --- | --- | --- |
| One main action per panel | `.lb-button.lb-gold` | `button.primary` |
| Row or secondary action | `.lb-button.lb-copper` | `button.copper` |
| Equal choices | `.lb-button.lb-stone` | Plain buttons |
| Persistent choice or filter | `Oval` | `button.toggle`, grouped in `.seg` when exclusive |
| Small inline action | `Oval` | `button.link` |

Reuse [Fieldset, OptionRow and Switch](crates/dominion-web/src/lobby/mod.rs)
for options. Use [PaneTabs](crates/dominion-web/src/lobby/history.rs) for switching
views within a panel. A fieldset accepts them in `after_title`. The Tables list keeps
its open layout. Lists share `.lb-list-head`, `.lb-list` and `.lb-caption`.
Use [Face and SeatIcon](crates/dominion-web/src/lobby/who.rs) for player identity.
Use `who::caption`, `who::agent_title` and `effort_title` for agent labels.
Use [Lean](crates/dominion-web/src/lobby/assessments.rs) where a model's view of its own
game sits beside its name: right of the notch it thinks it is ahead, left of it behind.
Its colours are the `.standing-*` classes, as on the transcript's chart: `--good` ahead,
`--bad` behind. The arrowhead, the position or the word says the same without colour.
Pair a status `.dot` with words. Give controls a visible focus state and expose
the selected state to assistive technology.

## At the table

Use the seat colour for the stripe on each player bar and for names in the log.
Use slate for the log, player bars and prompt. Copper marks the current turn.
Keep stack counts near a fifth of the card width, with a thin gold edge and
extra room on small piles. The gold plus marks an available purchase or gain.
Use gold for the primary action and stone for ending the phase when autoplay
is available.

Keep the play row clear of the kingdom and the status bar. Reduce the stagger
between cards when space is tight. Keep the prompt legible while cards move.
Use the same board measurements and hand orientation for placement and motion.
A stack of identical cards moving together gets one animation with a count.
Keep separate slots and reveals distinct. Respect reduced motion. In portrait,
put the log and its tabs below the board.

## Changing the system

Change the shared component or token first. Keep this guide and the visual
reference in step when a rule changes. Standalone SVGs carry their own fills.
When editing the favicon, export its 16, 32 and 48 px sizes to `favicon.ico`
and its 180 px size on opaque parchment to `apple-touch-icon.png` beside it.
Run `cargo test -p dominion-web --test style` to check those fills and CSS
against the palette. Inspect both light and dark treatments, the 16 px icon
and the affected screen at narrow and wide widths.
