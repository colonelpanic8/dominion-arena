//! The graphical table, laid out and behaving like dominion.games' game screen: player
//! bars and basic piles on the left, the kingdom with the play row under it, the status
//! bar and buttons, your hand at the bottom and the log beside or below the board. Each zone is a box
//! measured from the window ([`layout`]). It draws the [`board`](super::board) model and
//! answers through the [`interaction`](super::interaction) model: every target of the
//! open decision has one [`Spot`] where it is clicked.

mod fates;
pub mod layout;
pub mod model;
mod motion;
mod pieces;
mod players;
mod prompt;
mod score;
mod side;
mod sound;
mod supply;

use super::board::{Board, Stack, board};
use super::counts::DecksSort;
use super::interaction::{
    Interaction, TorturerChoice, TreasureRun, interaction, tone, torturer_choice,
};
use super::state::{Selection, answers_on_click};
use super::{use_game, wording};
use crate::app::{Cards, Settings};
use crate::assets::Assets;
use crate::platform;
use dioxus::prelude::*;
use dominion_protocol::{AgentDecision, Answer, Cost};
pub use model::Spot;
pub use motion::{before_change, reset_motion, wait_for_motion};
pub use pieces::seat_class;
use std::collections::HashMap;
use std::rc::Rc;

const CSS: &str = include_str!("../../../assets/table.css");

/// The open decision of the seat shown, placed on the table.
#[derive(Debug, PartialEq)]
pub struct Ui {
    pub decision: AgentDecision,
    pub inter: Interaction,
    pub spots: Vec<Spot>,
    pub by_spot: HashMap<Spot, usize>,
    pub click_answers: bool,
    torturer: Option<TorturerChoice>,
    /// The seat's cards looked at or revealed, in the order they were taken.
    pub look_order: Vec<String>,
}

/// How a card on the table takes part in the open decision.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mark {
    /// The index of the target clicked there.
    pub target: Option<usize>,
    /// How many options the target stands for.
    pub options: usize,
    /// The positions in the answer of the target's options picked so far.
    pub picked: Vec<usize>,
    pub ordered: bool,
    /// What a click does, for the border's colour: see [`tone`].
    pub tone: &'static str,
    /// The option index for an individual copy of a grouped target.
    pub option: Option<u32>,
}

impl Ui {
    pub fn mark_target(&self, sel: &Selection, t: usize) -> Mark {
        let target = &self.inter.targets[t];
        let picked = sel.positions(&target.options);
        // Once the picks are complete, only the picked cards keep their colour.
        let full = !self.click_answers
            && sel.picks().len() >= self.inter.max as usize
            && picked.is_empty();
        Mark {
            target: Some(t),
            options: target.options.len(),
            picked,
            ordered: self.inter.ordered,
            tone: if full {
                ""
            } else {
                tone(&self.decision, target)
            },
            option: None,
        }
    }

    /// Copy `k` of target `t`'s cards, drawn alone.
    pub fn mark_copy(&self, sel: &Selection, t: usize, k: usize) -> Mark {
        let m = self.mark_target(sel, t);
        let option = self.inter.targets[t].options[k];
        let picked: Vec<_> = sel.position(option).into_iter().collect();
        let full = !self.click_answers
            && sel.picks().len() >= self.inter.max as usize
            && picked.is_empty();
        Mark {
            options: 1,
            picked,
            tone: if full {
                ""
            } else {
                tone(&self.decision, &self.inter.targets[t])
            },
            option: Some(option),
            ..m
        }
    }

    pub fn mark(&self, sel: &Selection, spot: &Spot) -> Mark {
        if let Some(&t) = self.by_spot.get(spot) {
            return self.mark_target(sel, t);
        }
        // dominion.games outlines the card an ability is on, in the hand or in play, as
        // well as offering the ability's button.
        if let Spot::Hand(card) | Spot::InPlay(card) = spot
            && let Some(t) = (0..self.spots.len()).find(|&t| {
                self.spots[t] == Spot::Ability
                    && self.inter.targets[t].card.as_deref() == Some(card.as_str())
            })
        {
            return self.mark_target(sel, t);
        }
        Mark::default()
    }

    /// The Ways a click on target `t` may play its card with, each on its own button.
    pub fn ways_of(&self, t: Option<usize>) -> Vec<String> {
        match t.and_then(|t| self.inter.targets.get(t)) {
            Some(target) if self.click_answers && target.takes_way => self.inter.ways.clone(),
            _ => vec![],
        }
    }

    /// Whether any pile is to be clicked: windows then open low, over the hand.
    pub fn piles_clickable(&self) -> bool {
        self.spots.iter().any(|s| matches!(s, Spot::Pile(_)))
    }
}

/// The marks of the cards drawn at `spot`, or none when nothing is being decided.
pub fn mark_at(ui: &Option<Rc<Ui>>, sel: &Selection, spot: Spot) -> Mark {
    ui.as_ref().map(|u| u.mark(sel, &spot)).unwrap_or_default()
}

/// A selection with the decision it was made for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sel {
    pub id: String,
    pub sel: Selection,
}

/// What an opened pile or mat shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Popup {
    pub title: String,
    pub stacks: Vec<Stack>,
    pub unknown: u32,
    pub note: Option<String>,
    pub composition: Option<Composition>,
    /// Cards in play, in the order played: drawn as the play row is.
    pub played: bool,
    /// The title and the line under it the window shows, where they aren't `title`
    /// (which tells windows apart): dominion.games' name of a mat's zone.
    pub heading: Option<(String, Option<String>)>,
}

/// What a window shows other than cards: whose deck composition, the ratings, or where
/// the VP come from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Composition {
    Seat(u8),
    /// Every player's, side by side.
    All,
    /// The players' ratings in full.
    Ratings,
    /// Where a player's VP come from, beside their bar.
    Score(u8),
    /// Every player's VP, source by source.
    Scores,
}

/// How the window of every player's deck composition shows them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum DecksView {
    /// Each player's own deck composition, side by side.
    Columns,
    /// A row per card, with how many each player owns.
    #[default]
    Counts,
}

/// How long the pointer must rest on a card name before its preview opens.
const HOVER_DELAY_MS: u32 = 400;

/// A card preview opened by an extended hover on a card name.
#[derive(Clone, Debug, PartialEq)]
pub struct HoveredCard {
    pub name: String,
    pub at: (f64, f64),
}

#[derive(Clone, Debug, Default)]
struct HoverPending {
    token: u64,
    card: Option<HoveredCard>,
    task: Option<dioxus::core::Task>,
}

#[derive(Clone, Debug, PartialEq)]
struct Run {
    run: TreasureRun,
    sent: Option<String>,
}

#[derive(Clone, Copy)]
pub struct TableCtx {
    pub ui: Memo<Option<Rc<Ui>>>,
    pub sel: Signal<Sel>,
    /// The selection for the open decision, memoized so non-selection updates don't
    /// re-render selection subscribers.
    pub selection: Memo<Selection>,
    /// The card shown in the study view.
    pub studied: Signal<Option<String>>,
    /// The card preview shown from an extended hover on a card name.
    pub hovered: Signal<Option<HoveredCard>>,
    hover_pending: Signal<HoverPending>,
    /// The window a tab or pile opened, and whether a click keeps it open.
    pub popup: Signal<Option<(Popup, bool)>>,
    /// The opponent whose hand, deck and discard peek in from the top, when chosen.
    pub chosen_opponent: Signal<Option<u8>>,
    pub decks_view: Signal<DecksView>,
    pub decks_sort: Signal<DecksSort>,
    run: Signal<Option<Run>>,
    cards: Signal<Rc<crate::cards::CardDb>>,
    /// What each card costs now ([`Board::current_costs`]).
    pub costs: Memo<Rc<HashMap<String, Cost>>>,
    game: super::GameCtx,
}

pub fn use_table() -> TableCtx {
    use_context::<TableCtx>()
}

impl TableCtx {
    /// The selection for the open decision.
    pub fn selection(&self) -> Selection {
        self.selection.read().clone()
    }

    fn busy(&self) -> bool {
        self.game.state.peek().answering || self.run.peek().is_some()
    }

    fn submit(&self, a: Answer) {
        self.game.submit.call(a);
    }

    /// The selection to change, emptied first if it was for another decision.
    fn edit_sel(&self, id: &str) -> Selection {
        let s = self.sel.peek();
        if s.id == id {
            s.sel.clone()
        } else {
            Selection::default()
        }
    }

    fn set_sel(&self, id: &str, sel: Selection) {
        let mut s = self.sel;
        s.set(Sel {
            id: id.to_string(),
            sel,
        });
    }

    /// Answers the open decision with `options`.
    pub fn answer_options(&self, options: Vec<u32>) {
        let Some(ui) = self.ui.peek().clone() else {
            return;
        };
        if self.busy() {
            return;
        }
        if let Some(a) = Selection::new(options).answer(&ui.decision) {
            self.submit(a);
        }
    }

    /// A click on target `t`.
    pub fn act(&self, t: usize) {
        self.act_target(t, None);
    }

    fn act_target(&self, t: usize, option: Option<u32>) {
        let Some(ui) = self.ui.peek().clone() else {
            return;
        };
        if self.busy() {
            return;
        }
        let Some(target) = ui.inter.targets.get(t) else {
            return;
        };
        if option.is_some_and(|o| !target.options.contains(&o)) {
            return;
        }
        let d = &ui.decision;
        if ui.click_answers {
            if let Some(a) = Selection::new(vec![option.unwrap_or(target.options[0])]).answer(d) {
                if target.takes_way {
                    self.game.submit_way.call((a, "none".into()));
                } else {
                    self.submit(a);
                }
            }
            return;
        }
        let mut sel = self.edit_sel(&d.id);
        if let Some(option) = option {
            sel.toggle(d, option);
        } else if !sel.click(d, &target.options)
            && sel.count(&target.options) == target.options.len()
        {
            sel.unclick(&target.options);
        }
        self.set_sel(&d.id, sel);
    }

    /// A click on target `t`'s Way button: plays the card using `way`.
    pub fn act_way(&self, t: usize, way: &str) {
        let Some(ui) = self.ui.peek().clone() else {
            return;
        };
        if self.busy() || !ui.click_answers {
            return;
        }
        let Some(target) = ui.inter.targets.get(t).filter(|t| t.takes_way) else {
            return;
        };
        if let Some(a) = Selection::new(vec![target.options[0]]).answer(&ui.decision) {
            self.game.submit_way.call((a, way.to_string()));
        }
    }

    /// The "All" chip on target `t`: plays every copy, one after another, or picks (or
    /// unpicks) every copy.
    pub fn act_all(&self, t: usize) {
        let Some(ui) = self.ui.peek().clone() else {
            return;
        };
        if self.busy() {
            return;
        }
        let Some(target) = ui.inter.targets.get(t) else {
            return;
        };
        let d = &ui.decision;
        if ui.click_answers {
            let card = target.card.clone();
            let view = self.game.state.peek().view.clone();
            let cards = self.cards.peek().clone();
            if let (Some(card), Some(view)) = (card, view)
                && let Some(run) = TreasureRun::start_card(&view, &cards, &card)
            {
                let mut r = self.run;
                r.set(Some(Run { run, sent: None }));
            } else {
                self.act(t);
            }
            return;
        }
        let mut sel = self.edit_sel(&d.id);
        if sel.positions(&target.options).len() == target.options.len() {
            for _ in 0..target.options.len() {
                sel.unclick(&target.options);
            }
        } else {
            while sel.click(d, &target.options) {}
        }
        self.set_sel(&d.id, sel);
    }

    /// Takes back the last pick of target `t`.
    pub fn unpick(&self, t: usize) {
        let Some(ui) = self.ui.peek().clone() else {
            return;
        };
        let Some(target) = ui.inter.targets.get(t) else {
            return;
        };
        let mut sel = self.edit_sel(&ui.decision.id);
        sel.unclick(&target.options);
        self.set_sel(&ui.decision.id, sel);
    }

    pub fn reorder(&self, from: usize, to: usize) {
        let Some(ui) = self.ui.peek().clone() else {
            return;
        };
        let mut sel = self.edit_sel(&ui.decision.id);
        sel.reorder(from, to);
        self.set_sel(&ui.decision.id, sel);
    }

    pub fn clear(&self) {
        let mut s = self.sel;
        s.set(Sel::default());
    }

    /// Takes back this seat's last answer, stopping an Autoplay Treasures run.
    pub fn undo(&self) {
        if !self.game.state.peek().may_undo() || self.game.state.peek().answering {
            return;
        }
        let mut run = self.run;
        run.set(None);
        self.clear();
        self.game.undo.call(());
    }

    /// Takes back the answer that led to log entry `log_seq` and every answer after it,
    /// stopping an Autoplay Treasures run.
    pub fn undo_to(&self, log_seq: usize) {
        let Some(undo_to) = self.game.undo_to else {
            return;
        };
        let st = self.game.state.peek();
        if st.answering
            || st.view.as_ref().is_none_or(|v| {
                !super::can_undo_to_log(self.game.seat.peek().is_some(), v, st.can_undo, &st.undo)
            })
        {
            return;
        }
        drop(st);
        let mut run = self.run;
        run.set(None);
        self.clear();
        undo_to.call(log_seq);
    }

    /// Picks every option a target in `places` stands for ("Select All").
    pub fn select_all(&self) {
        let Some(ui) = self.ui.peek().clone() else {
            return;
        };
        let d = &ui.decision;
        let mut sel = self.edit_sel(&d.id);
        for t in &ui.inter.targets {
            if t.card.is_some() {
                while sel.click(d, &t.options) {}
            }
        }
        self.set_sel(&d.id, sel);
    }

    pub fn confirm(&self) {
        let Some(ui) = self.ui.peek().clone() else {
            return;
        };
        if self.busy() {
            return;
        }
        let sel = self.edit_sel(&ui.decision.id);
        if let Some(torturer) = &ui.torturer {
            if sel.is_legal(&ui.decision)
                && let Some(submit) = self.game.submit_torturer_discard
            {
                let cards = sel
                    .picks()
                    .iter()
                    .filter_map(|&index| ui.inter.target_of(index)?.card.clone())
                    .collect();
                submit.call((torturer.discard.clone(), cards));
            }
            return;
        }
        if let Some(a) = sel.answer(&ui.decision) {
            self.submit(a);
        } else if let Some(order) = prompt::window_order(&ui).filter(|_| sel.picks().is_empty()) {
            self.submit(Answer::indices(ui.decision.id.clone(), order));
        }
    }

    fn gain_torturer_curse(&self) {
        if !self.busy()
            && let Some(torturer) = self.ui.peek().as_ref().and_then(|u| u.torturer.as_ref())
        {
            self.submit(torturer.curse.clone());
        }
    }

    /// Answers with nothing picked: "Don't …", "Continue".
    pub fn decline(&self) {
        let Some(ui) = self.ui.peek().clone() else {
            return;
        };
        if self.busy() {
            return;
        }
        if let Some(a) = Selection::default().answer(&ui.decision) {
            self.submit(a);
        }
    }

    pub fn name(&self, card: &str) {
        let Some(ui) = self.ui.peek().clone() else {
            return;
        };
        if self.busy() {
            return;
        }
        let cards = self.cards.peek().clone();
        if let Some(a) = super::state::name_answer(&ui.decision, &cards, card) {
            self.submit(a);
        }
    }

    /// "Autoplay Treasures".
    pub fn play_treasures(&self) {
        if self.busy() {
            return;
        }
        let game = self.game;
        let cards = self.cards.peek().clone();
        let run = game
            .state
            .peek()
            .view
            .as_ref()
            .and_then(|v| TreasureRun::start(v, &cards));
        if let Some(run) = run {
            let mut state = game.state;
            state.write().error = None;
            let mut r = self.run;
            r.set(Some(Run { run, sent: None }));
        }
    }

    /// Answers with the target whose option does `action` (a key for a button).
    pub fn press(&self, action: &str) {
        let Some(ui) = self.ui.peek().clone() else {
            return;
        };
        if let Some(t) = ui.inter.targets.iter().position(|t| t.action == action) {
            self.act(t);
        }
    }

    pub fn study(&self, name: &str) {
        self.hover_clear();
        let mut s = self.studied;
        s.set(Some(name.to_string()));
    }

    pub fn unstudy(&self) {
        let mut s = self.studied;
        if s.peek().is_some() {
            s.set(None);
        }
    }

    /// Starts waiting to preview `name` after an extended hover at `(x, y)`. Returns a
    /// token for `hover_move` and `hover_leave` (0 if suppressed).
    pub fn hover_enter(&self, name: &str, x: f64, y: f64) -> u64 {
        if self.studied.peek().is_some() {
            return 0;
        }
        let mut pending = self.hover_pending;
        let mut hovered = self.hovered;
        let studied = self.studied;
        let token = {
            let mut p = pending.write();
            if let Some(t) = p.task.take() {
                t.cancel();
            }
            p.token = p.token.wrapping_add(1).max(1);
            p.card = Some(HoveredCard {
                name: name.to_string(),
                at: (x.round(), y.round()),
            });
            p.token
        };
        if hovered.peek().is_some() {
            hovered.set(None);
        }
        let task = spawn(async move {
            platform::sleep(HOVER_DELAY_MS).await;
            if studied.try_peek().is_ok_and(|s| s.is_some()) {
                return;
            }
            let card = pending
                .try_peek()
                .ok()
                .and_then(|p| (p.token == token).then(|| p.card.clone()).flatten());
            if let Some(card) = card
                && let Ok(mut h) = hovered.try_write()
            {
                *h = Some(card);
            }
        });
        if let Ok(mut p) = pending.try_write()
            && p.token == token
        {
            p.task = Some(task);
        }
        token
    }

    /// Updates the pointer position while waiting for a hovered card preview to open.
    pub fn hover_move(&self, token: u64, x: f64, y: f64) {
        if self.hovered.peek().is_some() {
            return;
        }
        let mut pending = self.hover_pending;
        let mut p = pending.write();
        if p.token == token
            && let Some(card) = p.card.as_mut()
        {
            card.at = (x.round(), y.round());
        }
    }

    /// Ends the hover identified by `token`, cancelling its delay or hiding its preview.
    pub fn hover_leave(&self, token: u64) {
        if self
            .hover_pending
            .try_peek()
            .is_ok_and(|p| p.token == token)
        {
            self.hover_clear();
        }
    }

    /// Cancels any pending card-name hover and hides its preview.
    pub fn hover_clear(&self) {
        let mut pending = self.hover_pending;
        let mut hovered = self.hovered;
        let Ok(mut p) = pending.try_write() else {
            return;
        };
        let shown = hovered.try_peek().is_ok_and(|h| h.is_some());
        if !shown && p.card.is_none() && p.task.is_none() {
            return;
        }
        if let Some(t) = p.task.take() {
            t.cancel();
        }
        p.token = p.token.wrapping_add(1).max(1);
        p.card = None;
        drop(p);
        if shown && let Ok(mut h) = hovered.try_write() {
            *h = None;
        }
    }

    /// Opens a window; a click on what is already open closes it.
    pub fn open(&self, p: Popup) {
        self.hover_clear();
        let mut popup = self.popup;
        let same = popup
            .peek()
            .as_ref()
            .is_some_and(|(q, locked)| *q == p && *locked);
        popup.set(if same { None } else { Some((p, true)) });
    }

    /// Shows a window while the pointer is over its tab, unless one is kept open.
    pub fn peek_open(&self, p: Popup) {
        let mut popup = self.popup;
        if popup.peek().as_ref().is_none_or(|(_, locked)| !locked) {
            popup.set(Some((p, false)));
        }
    }

    pub fn peek_close(&self) {
        let mut popup = self.popup;
        if popup.peek().as_ref().is_some_and(|(_, locked)| !locked) {
            popup.set(None);
        }
    }

    pub fn close(&self) {
        self.hover_clear();
        let mut popup = self.popup;
        popup.set(None);
    }

    pub fn choose_opponent(&self, seat: u8) {
        let mut c = self.chosen_opponent;
        c.set(Some(seat));
    }

    fn key(&self, key: &str) {
        self.hover_clear();
        match key {
            "Enter" => self.confirm(),
            "Escape" => {
                self.clear();
                self.close();
                self.unstudy();
            }
            "e" | "E" => self.press("end-phase"),
            "t" | "T" => self.play_treasures(),
            "undo" => self.undo(),
            _ => {}
        }
    }
}

const VIEWPORT_JS: &str = r#"
if (window.__dtViewport) window.removeEventListener('resize', window.__dtViewport);
window.__dtViewport = () => { try { dioxus.send([window.innerWidth, window.innerHeight]); } catch (_) {} };
window.addEventListener('resize', window.__dtViewport);
window.__dtViewport();
"#;

const KEYS_JS: &str = r#"
if (window.__dtKeys) document.removeEventListener('keydown', window.__dtKeys);
window.__dtKeys = (e) => {
  if (document.querySelector("dialog.transcript-full[open], dialog.kingdom-analysis[open]")) return;
  const t = e.target;
  const typing = t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT');
  if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && (e.key === 'z' || e.key === 'Z')) {
    if (typing || !document.querySelector('.dt-root')) return;
    e.preventDefault();
    try { dioxus.send('undo'); } catch (_) {}
    return;
  }
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  if (typing && e.key !== 'Escape') return;
  if (e.key === 'Enter' && t?.closest?.('button, a[href], summary')) return;
  if (!['Enter', 'Escape', 'e', 'E', 't', 'T'].includes(e.key)) return;
  if (!document.querySelector('.dt-root')) return;
  e.preventDefault();
  try { dioxus.send(e.key); } catch (_) {}
};
document.addEventListener('keydown', window.__dtKeys);
"#;

/// The images the table uses besides cards, as CSS variables when the cache has them.
fn table_css(assets: &crate::assets::AssetDb, background: &str) -> String {
    let mut css = String::from(".dt-root{");
    let bg = format!("images/large/{background}.webp");
    for (name, path) in [
        ("bg", bg.as_str()),
        ("trash-mat", "images/mats/trash_mat.png"),
        ("tavern-mat", "images/mats/tavern_mat.png"),
        ("exile-mat", "images/mats/exile_mat.png"),
        ("coin", "images/elements/coin.png"),
        ("potion", "images/elements/potion-square.png"),
        ("debt", "images/elements/debt_130.png"),
        ("coffers", "images/elements/coffers.png"),
        ("villagers", "images/elements/villagers.png"),
        ("favors", "images/elements/favors.png"),
        ("vp", "images/elements/victory_150.png"),
        ("vp-plain", "images/elements/victory_locontrast.png"),
        ("resigned", "images/elements/resign-icon.png"),
        ("treasures", "images/buttons/autoplay-treasures.png"),
        ("refuse", "images/buttons/refuse.png"),
        ("continue", "images/buttons/continue.png"),
        ("discard-icon", "images/buttons/discard.png"),
        ("trash-icon", "images/buttons/trash.png"),
        ("topdeck-icon", "images/buttons/topdeck.png"),
    ] {
        if !path.ends_with("/.webp") && assets.has(path) {
            css.push_str(&format!("--dt-{name}:url('{}');", crate::assets::url(path)));
        }
    }
    css.push('}');
    css
}

fn view_mode_key() -> &'static str {
    "dominion.view"
}

/// Whether this browser shows the table (rather than the plain page) this session.
pub fn table_mode() -> bool {
    platform::session_get(view_mode_key()).as_deref() != Some("plain")
}

pub fn set_table_mode(on: bool) {
    platform::session_set(view_mode_key(), if on { "table" } else { "plain" });
}

/// The opponent whose hand, deck and discard pile peek in from the top: the one whose
/// turn it is, else the one chosen, else the next in turn order.
fn active_opponent(b: &Board, chosen: Option<u8>) -> Option<u8> {
    let others = b.others();
    if let Some(p) = &b.status.player
        && others.iter().any(|o| o.seat == p.seat)
    {
        return Some(p.seat);
    }
    chosen
        .filter(|c| others.iter().any(|o| o.seat == *c))
        .or_else(|| others.first().map(|o| o.seat))
}

/// The layout's inputs for a board. `ended_turn`: whose turn the game ended on, once it
/// has. Someone watching sees the kingdom drop on the turns of all but the first player.
fn shape(
    b: &Board,
    settings: &dominion_protocol::api::WebSettings,
    ended_turn: Option<u8>,
) -> layout::Shape {
    let (victory, treasures) = supply::basic_columns(b);
    let turn = b.status.player.as_ref().map(|w| w.seat).or(ended_turn);
    let others_turn = turn.is_some()
        && turn != b.you.as_ref().map(|y| y.seat)
        && turn != b.front().map(|f| f.seat);
    layout::Shape {
        opponents: b.others().len(),
        victory: victory.len(),
        treasures: treasures.len(),
        kingdom: b.supply.kingdom.iter().map(Vec::len).sum(),
        landscapes: supply::wides(b).len(),
        non_supply: supply::strips(b).len(),
        lowered: settings.web_move_kingdom
            && b.front().is_some()
            && others_turn
            && !b.status.your_turn
            && !at_start(b),
        spectator: b.watching && b.you.is_none(),
    }
}

/// The game page's table. `about` (which game it is, whose view, what its source adds)
/// goes in the column's Game tab, `tools` under the column's tabs.
#[component]
pub fn TableGame(about: Element, tools: Element) -> Element {
    let game = use_game();
    super::use_card_types(game);
    let cards = use_context::<Cards>().0;
    let settings = use_context::<Settings>().0;
    let board_memo: Memo<Option<Rc<Board>>> = use_memo(move || {
        let st = game.state.read();
        let v = st.view.as_ref()?;
        Some(Rc::new(
            board(v, st.deciding, &st.table, &cards.read()).with_meta(&st.meta),
        ))
    });
    let ui = use_memo(move || {
        let st = game.state.read();
        let v = st.view.as_ref()?;
        let d = v.decision.as_ref()?;
        let b = board_memo.read();
        let b = b.as_ref()?;
        let combined = (game.submit_torturer_discard.is_some()
            && matches!(st.hold, super::state::Hold::Served)
            && game
                .seat
                .read()
                .as_ref()
                .is_some_and(|s| Some(s.seat) == d.player))
        .then(|| torturer_choice(v, d))
        .flatten();
        let (d, torturer) = match combined.as_ref() {
            Some((decision, choice)) => (decision, Some(choice.clone())),
            None => (d, None),
        };
        let inter = interaction(v, d, &cards.read());
        let spots = model::spots(b, &inter);
        let by_spot = spots
            .iter()
            .enumerate()
            .filter(|(_, s)| !matches!(s, Spot::Tray | Spot::Button | Spot::Ability))
            .map(|(i, s)| (s.clone(), i))
            .collect();
        let confirm_single = settings.read().web_confirm_single;
        Some(Rc::new(Ui {
            // A question dominion.games offers "Select All" for is confirmed with Done.
            click_answers: torturer.is_none()
                && (answers_on_click(d)
                    || (d.min == Some(0)
                        && d.max == Some(1)
                        && d.groups.len() <= 1
                        && !d
                            .source
                            .as_deref()
                            .is_some_and(|c| prompt::SELECT_ALL.contains(&c))))
                && !(confirm_single
                    && matches!(
                        d.purpose.as_str(),
                        "discard" | "trash" | "exile" | "top-deck"
                    )),
            decision: d.clone(),
            torturer,
            inter,
            spots,
            by_spot,
            look_order: b
                .you
                .iter()
                .flat_map(|y| &y.zones)
                .find(|z| z.key == "looking")
                .map(|z| z.order.clone())
                .unwrap_or_default(),
        }))
    });
    let costs = use_memo(move || {
        let cards = cards.read();
        Rc::new(
            board_memo
                .read()
                .as_ref()
                .map(|b| b.changed_costs(&cards))
                .unwrap_or_default(),
        )
    });
    let sel_sig = use_signal(Sel::default);
    let selection = use_memo(move || {
        let ui = ui.read();
        let s = sel_sig.read();
        match ui.as_ref() {
            Some(u) if u.decision.id == s.id => s.sel.clone(),
            _ => Selection::default(),
        }
    });
    let ctx = use_context_provider(|| TableCtx {
        ui,
        sel: sel_sig,
        selection,
        studied: Signal::new(None),
        hovered: Signal::new(None),
        hover_pending: Signal::new(HoverPending::default()),
        popup: Signal::new(None),
        chosen_opponent: Signal::new(None),
        decks_view: Signal::new(DecksView::default()),
        decks_sort: Signal::new(DecksSort::default()),
        run: Signal::new(None),
        cards,
        costs,
        game,
    });
    let mut run = ctx.run;

    use_effect(move || {
        let st = game.state.read();
        let Some(r) = run.read().clone() else { return };
        if st.answering || st.awaits_decision() {
            return;
        }
        if st.error.is_some() {
            run.set(None);
            return;
        }
        let Some(view) = st.view.as_ref() else { return };
        let mut next = r.run.clone();
        match next.take(view, &cards.read()) {
            Some(a) if r.sent.as_deref() != Some(a.decision.as_str()) => {
                run.set(Some(Run {
                    run: next,
                    sent: Some(a.decision.clone()),
                }));
                if view.decision.as_ref().is_some_and(wording::may_ask_way) {
                    game.submit_way.call((a, "none".into()));
                } else {
                    game.submit.call(a);
                }
            }
            Some(_) => {}
            None => run.set(None),
        }
    });

    let flight = motion::use_motion(board_memo, game);
    let muted = use_signal(sound::session_muted);
    let side_tab = use_signal(side::Tab::default);
    let mut started = use_signal(|| false);
    sound::use_sound(board_memo, game, muted);
    let fate_flash = fates::use_flash(game);
    let mut viewport = use_signal(platform::viewport);
    use_future(move || async move {
        let mut eval = document::eval(VIEWPORT_JS);
        while let Ok(v) = eval.recv::<Vec<f64>>().await {
            if let [w, h] = v[..] {
                let now = (w, h);
                if *viewport.peek() != now {
                    viewport.set(now);
                }
            }
        }
    });
    let geometry = use_memo(move || {
        let (w, h) = viewport();
        let b = board_memo.read();
        let ended_turn = b.as_ref().filter(|b| !b.status.running).and_then(|_| {
            let st = game.state.read();
            st.log
                .iter()
                .rev()
                .find(|e| e.kind == "turn-start")
                .and_then(|e| e.player)
        });
        let s = b
            .as_ref()
            .map(|b| shape(b, &settings.read(), ended_turn))
            .unwrap_or_default();
        Rc::new(layout::geometry(w, h, &s))
    });

    use_future(move || async move {
        let mut eval = document::eval(KEYS_JS);
        while let Ok(key) = eval.recv::<String>().await {
            ctx.key(&key);
        }
    });

    let assets = use_context::<Assets>().0;
    let extra_css = use_memo(move || table_css(&assets.read(), &settings.read().web_background));
    let error = use_memo(move || game.state.read().error.clone());
    let answering = use_memo(move || game.state.read().answering || run.read().is_some());
    let seat = use_memo(move || game.state.read().view.as_ref().and_then(|v| v.seat));
    let game_id = use_memo(move || {
        game.state
            .read()
            .view
            .as_ref()
            .and_then(|v| v.game.id.clone())
    });
    let error = error();
    let answering = answering();
    let seat = seat();
    let game_id = game_id();
    let b = board_memo.read().clone();
    let Some(b) = b else {
        return rsx! {
            document::Style { "{CSS}" }
            div { class: "dt-root dt-loading",
                div { class: "dt-loading-text", role: "status",
                    crate::app::Wordmark {}
                    p { if let Some(e) = error { "{e}" } else { "Loading the game…" } }
                }
                div { class: "dt-side dt-side-loading",
                    div { class: "dt-side-pane dt-side-game dt-controls",
                        {about}
                        span { class: "dt-side-fill" }
                        div { class: "game-leave", super::menu::Leave {} }
                    }
                }
            }
        };
    };
    let start_key = format!(
        "dominion.started.{}.{}",
        game_id.clone().unwrap_or_default(),
        seat.map(|s| s.to_string()).unwrap_or_default()
    );
    let starting = !started() && at_start(&b) && platform::session_get(&start_key).is_none();
    let b = if starting {
        Rc::new(starting_board(&b))
    } else {
        b
    };
    let ui_now = if starting { None } else { ui.read().clone() };
    let g = geometry();
    let can_treasures = ui_now
        .as_ref()
        .is_some_and(|u| !u.inter.treasures.is_empty());
    let looking = Rc::new(looked_at(&b, ui_now.as_deref()));
    let extra_css = extra_css.read();
    rsx! {
        document::Style { "{CSS}" }
        style { "{extra_css}" }
        div {
            class: "dt-root",
            class: if b.status.your_turn { "dt-your-turn" },
            class: if ui_now.is_some() { "dt-deciding" },
            class: if b.watching { "dt-watching" },
            style: "--vh:{g.vh:.3}px;--vw:{g.vw:.3}px;",
            "data-busy": if answering { "1" },
            "data-decision": ui_now.as_ref().map(|u| u.decision.id.clone()).unwrap_or_default(),
            "data-seat": seat.map(|s| s.to_string()).unwrap_or_default(),
            onclick: move |_| {
                ctx.hover_clear();
                let locked = ctx.popup.peek().as_ref().is_some_and(|(_, l)| *l);
                if locked {
                    ctx.close();
                }
            },
            onmouseleave: move |_| ctx.hover_clear(),
            div { class: "dt-bg" }
            supply::SupplyArea { board: b.clone(), g: g.clone(), ui: ui_now.clone() }
            players::Opponents { board: b.clone(), g: g.clone() }
            players::PlayArea { board: b.clone(), g: g.clone(), ui: ui_now.clone() }
            players::YourArea { board: b.clone(), g: g.clone(), ui: ui_now.clone() }
            prompt::StatusBar {
                board: b.clone(),
                g: g.clone(),
                ui: ui_now.clone(),
                error,
                starting,
            }
            if starting {
                button {
                    class: "dt-btn dt-start-game",
                    style: "left:{g.buttons_cx:.1}px;top:{g.buttons_bottom:.1}px;",
                    "data-action": "start-game",
                    onclick: move |_| {
                        platform::session_set(&start_key, "1");
                        started.set(true);
                    },
                    "Start Game"
                }
            }
            prompt::Buttons {
                g: g.clone(),
                ui: ui_now.clone(),
                busy: answering,
                can_treasures,
                looking: !looking.is_empty(),
            }
            fates::FateWindow {
                board: b.clone(),
                g: g.clone(),
                flash: fate_flash.read().clone(),
                ui: ui_now.clone(),
                looking: !looking.is_empty(),
            }
            prompt::DecisionWindow { g: g.clone(), ui: ui_now.clone(), looking }
            if !starting {
                super::WaitingNotice {
                    style: format!(
                        "left:{:.1}px;top:{:.1}px;width:{:.1}px;",
                        g.play_x,
                        g.play_y + g.vh,
                        g.play_right - g.play_x - 22.0 * g.vh,
                    ),
                }
                super::UndoNotice {
                    style: format!(
                        "left:{:.1}px;top:{:.1}px;width:{:.1}px;",
                        g.play_x,
                        g.play_y + g.vh,
                        g.play_right - g.play_x - 22.0 * g.vh,
                    ),
                }
                super::model::HeldNotice {
                    style: format!(
                        "left:{:.1}px;top:{:.1}px;width:{:.1}px;",
                        g.play_x,
                        g.play_y + g.vh,
                        g.play_right - g.play_x - 22.0 * g.vh,
                    ),
                }
            }
            PopupLayer { g: g.clone(), board: b.clone() }
            side::Column {
                g: g.clone(),
                tab: side_tab,
                game_id,
                board: b.clone(),
                muted,
                about,
                tools,
            }
            if b.result.is_some() {
                side::GameOver { board: b.clone() }
            }
            super::menu::ResignDialog {}
            pieces::HoverLayer { side: g.side }
            pieces::StudyLayer {}
            motion::GhostPool { flight }
        }
    }
}

/// Hosts the active hover/click popup so opening or hovering tabs doesn't re-render the
/// whole table.
#[component]
fn PopupLayer(g: Rc<layout::Geometry>, board: Rc<Board>) -> Element {
    let ctx = use_table();
    let Some((p, _)) = ctx.popup.read().clone() else {
        return rsx! {};
    };
    rsx! { PopupView { popup: p, g, board } }
}

/// Nothing has happened yet: every player still owns just their starting cards, with
/// nothing in play or discarded. (The trash may start with cards: Necromancer's Zombies.)
fn at_start(b: &Board) -> bool {
    b.status.running
        && b.play_area.cards.count == 0
        && b.you.as_ref().is_some_and(|y| y.owned.count > 0)
        && b.you.iter().chain(&b.opponents).all(|p| {
            p.in_play.count == 0 && p.owned.count == STARTING_CARDS && p.discard.count == 0
        })
}

const STARTING_CARDS: u32 = 10;

/// dominion.games' first frame: your starting cards in the hand, nothing to do yet.
fn starting_board(b: &Board) -> Board {
    let mut b = b.clone();
    if let Some(y) = b.you.as_mut() {
        y.hand = y.owned.clone();
        y.deck = Default::default();
        y.discard = Default::default();
        y.discard_top = None;
    }
    b.status.actions = Some(0);
    b.status.buys = Some(0);
    b.status.coins = Some(0);
    b.status.your_turn = false;
    b
}

/// A window listing a pile's or mat's cards, as dominion.games opens them from tabs.
#[component]
fn PopupView(popup: Popup, g: Rc<layout::Geometry>, board: Rc<Board>) -> Element {
    match popup.composition {
        Some(Composition::Seat(seat)) => return rsx! { players::DeckComposition { board, seat } },
        Some(Composition::All) => return rsx! { players::AllDecks { board } },
        Some(Composition::Ratings) => return rsx! { players::RatingsWindow { board } },
        Some(Composition::Score(seat)) => return rsx! { score::ScoreWindow { board, g, seat } },
        Some(Composition::Scores) => return rsx! { score::AllScores { board } },
        None => {}
    }
    let ctx = use_table();
    let cards = crate::app::use_cards();
    let p = &popup;
    let n = p.stacks.len() + usize::from(p.unknown > 0);
    let wide: Vec<bool> = p
        .stacks
        .iter()
        .map(|s| cards.get(&s.card).is_some_and(crate::card::is_landscape))
        .chain((p.unknown > 0).then_some(false))
        .collect();
    let units: f64 = wide.iter().map(|&w| if w { 2.0 } else { 1.0 }).sum();
    let win = g.tab_window(units);
    let (row, tops) = if p.played {
        g.play_window_row(&win, n)
    } else {
        let row = g.window_row(&win, n, &wide, 0.15);
        let tops = vec![row.y; n];
        (row, tops)
    };
    let at = |i: usize| {
        let (w, h) = if wide[i] && !p.played {
            (row.w * 2.0, row.w * 2.0 * layout::WIDE)
        } else {
            (row.w, row.h)
        };
        layout::Rect::new(row.xs[i] - win.x, tops[i] - win.y + (row.h - h) / 2.0, w, h)
    };
    rsx! {
        div {
            class: "dt-window dt-popup",
            style: "{win.style()}",
            onclick: move |e| e.stop_propagation(),
            match &p.heading {
                Some((title, sub)) => rsx! {
                    div { class: "dt-window-title", class: if sub.is_some() { "dt-window-title-sub" }, "{title}" }
                    if let Some(sub) = sub {
                        div { class: "dt-window-subtitle", "{sub}" }
                    }
                },
                None => rsx! { div { class: "dt-window-title", "{p.title}" } },
            }
            button { class: "dt-x", "data-close": "popup", onclick: move |_| ctx.close(), "✕" }
            if let Some(note) = &p.note {
                p { class: "dt-note", "{note}" }
            }
            for (i, s) in p.stacks.iter().enumerate() {
                pieces::TableCard {
                    key: "{i}{s.card}",
                    name: s.card.clone(),
                    size: crate::card::CardSize::Full,
                    count: (s.count > 1).then_some(s.count),
                    at: at(i),
                }
            }
            if p.unknown > 0 {
                pieces::TableCard {
                    name: "",
                    size: crate::card::CardSize::Full,
                    back: true,
                    count: (p.unknown > 1).then_some(p.unknown),
                    at: at(n - 1),
                }
            }
            if p.stacks.is_empty() && p.unknown == 0 {
                p { class: "dt-window-empty", "Empty." }
            }
        }
    }
}

/// The cards the seat is looking at, or has revealed, while it answers a question that
/// isn't about picking cards (Navigator's "discard them all?") or waits for another
/// player to pick among them (Envoy): dominion.games shows them in a window.
fn looked_at(b: &Board, ui: Option<&Ui>) -> Vec<String> {
    let Some(you) = b.you.as_ref() else {
        return vec![];
    };
    if let Some(u) = ui
        && (u.decision.kind != "choose"
            || u.inter.targets.iter().any(|t| t.card.is_some())
            || u.decision.player != Some(you.seat))
    {
        return vec![];
    }
    let Some(z) = you.zones.iter().find(|z| z.key == "looking") else {
        return vec![];
    };
    // A Boon or Hex turned over into the Reveal zone has a window of its own.
    let card = |c: &String| !you.fates.contains(c);
    if !z.order.is_empty() {
        return z.order.iter().filter(|c| card(c)).cloned().collect();
    }
    z.zone
        .known
        .iter()
        .filter(|s| card(&s.card))
        .flat_map(|s| std::iter::repeat_n(s.card.clone(), s.count as usize))
        .collect()
}
