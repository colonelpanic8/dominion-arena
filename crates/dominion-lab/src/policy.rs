//! The policy sees one seat's projection and public log facts. It never receives a Table.
use crate::spec::MAX_SOURCE;
use anyhow::{Result, anyhow, bail, ensure};
use dominion_agent::{AgentDecision, AgentOption, AgentView, Answer, PlayerView, Table};
use dominion_engine::{Event, PlayerId};
use rhai::{AST, Array, Dynamic, Engine, INT, Scope};
use std::{collections::BTreeMap, rc::Rc};

#[derive(Clone, Default)]
struct PublicPlayer {
    last_play: &'static str,
    last_gain: &'static str,
    last_trash: &'static str,
    last_buy: &'static str,
    first_gain: BTreeMap<&'static str, u32>,
    gains: BTreeMap<&'static str, u32>,
    plays: BTreeMap<&'static str, u32>,
}

/// Rebuilt from the public prefix on every new case, including resumed cases.
#[derive(Clone, Default)]
pub struct History {
    offset: usize,
    turn: u32,
    players: [PublicPlayer; 2],
}

impl History {
    fn update(&mut self, log: &[Event]) {
        for event in &log[self.offset..] {
            match *event {
                Event::TurnStart { number, .. } => self.turn = number,
                Event::Played { player, card } => {
                    let p = &mut self.players[player.index()];
                    p.last_play = card.name();
                    *p.plays.entry(card.name()).or_default() += 1;
                }
                Event::Gained { player, card, .. } => {
                    let p = &mut self.players[player.index()];
                    p.last_gain = card.name();
                    p.first_gain.entry(card.name()).or_insert(self.turn);
                    *p.gains.entry(card.name()).or_default() += 1;
                }
                Event::Trashed { player, card, .. } => {
                    self.players[player.index()].last_trash = card.name()
                }
                Event::Bought { player, card } | Event::BoughtLandscape { player, card } => {
                    self.players[player.index()].last_buy = card.name()
                }
                _ => {}
            }
        }
        self.offset = log.len();
    }
}

#[derive(Clone)]
struct Position {
    view: Rc<AgentView>,
    history: Rc<History>,
    bought: bool,
    role: usize,
}

impl Position {
    fn new(table: &Table, seat: PlayerId, history: &mut Rc<History>, role: usize) -> Self {
        Rc::make_mut(history).update(table.game().log());
        Self {
            view: Rc::new(table.view(seat)),
            history: history.clone(),
            bought: table.game().turn().bought,
            role,
        }
    }

    fn own_log(&self) -> &PublicPlayer {
        &self.history.players[self.me().index as usize]
    }
    fn other_log(&self) -> &PublicPlayer {
        &self.history.players[self.other().index as usize]
    }
    fn me(&self) -> &PlayerView {
        self.view.you.as_ref().unwrap()
    }
    fn other(&self) -> &PlayerView {
        &self.view.opponents[0]
    }
    fn d(&self) -> &AgentDecision {
        self.view.decision.as_ref().unwrap()
    }
    fn find(&self, test: impl Fn(&AgentOption) -> bool) -> INT {
        self.d()
            .options
            .iter()
            .find(|o| test(o))
            .map_or(-1, |o| o.index as INT)
    }
    fn choice(&self, action: &str, card: &str) -> INT {
        self.find(|o| {
            (action.is_empty()
                || o.action == action
                || (action == "buy" && o.action == "buy-landscape"))
                && o.card.as_deref() == Some(card)
        })
    }
    fn rank(&self, action: &str, priority: Array) -> INT {
        priority
            .iter()
            .filter_map(|n| n.as_immutable_string_ref().ok())
            .map(|name| self.choice(action, &name))
            .find(|i| *i >= 0)
            .unwrap_or(-1)
    }
    fn take(&mut self, priority: Array, count: INT) -> Array {
        let mut used = Vec::new();
        for item in &priority {
            if let Ok(name) = item.as_immutable_string_ref() {
                for o in &self.d().options {
                    if used.len() >= count.max(0) as usize {
                        break;
                    }
                    if o.card.as_deref() == Some(&name) && !used.contains(&o.index) {
                        used.push(o.index);
                    }
                }
            }
        }
        used.into_iter()
            .map(|i| Dynamic::from_int(i as INT))
            .collect()
    }
    fn key(&self) -> String {
        let d = self.d();
        format!(
            "{}:{}:{}",
            d.source
                .as_deref()
                .or(d.phase.as_deref())
                .unwrap_or("choice"),
            d.kind,
            d.purpose
        )
    }
}

#[derive(Clone)]
enum Signal {
    Ask(String),
    Stop(String),
    Name(String),
}
pub enum Action {
    Answer(Answer),
    Ask(String),
    Stop(String),
    Break(String),
}

fn interpreter() -> Engine {
    let mut e = Engine::new();
    e.disable_symbol("eval")
        .disable_symbol("print")
        .disable_symbol("debug")
        .set_max_operations(25_000)
        .set_max_call_levels(24)
        .set_max_expr_depths(64, 32)
        .set_max_variables(128)
        .set_max_functions(48)
        .set_max_string_size(32_768)
        .set_max_array_size(4096)
        .set_max_map_size(2048)
        .set_fail_on_invalid_map_property(true);
    e.register_type_with_name::<Position>("Position");
    e.register_fn("ask", |label: &str| Signal::Ask(label.to_owned()));
    e.register_fn("stop", |label: &str| Signal::Stop(label.to_owned()));
    e.register_fn("name", |card: &str| Signal::Name(card.to_owned()));
    macro_rules! fields {
        ($s:ident, $($key:literal => $val:expr),* $(,)?)=>{
            $(e.register_get($key,|$s:&mut Position|$val);)*
        };
    }
    fields!(s,
        "seat"=>s.me().index as INT,"role"=>s.role as INT, "turn"=>s.view.turn.number.unwrap_or(0) as INT,
        "turns"=>s.me().turns_taken.unwrap_or(0) as INT, "mine"=>s.view.turn.your_turn,
        "phase"=>s.view.turn.phase.clone().unwrap_or_default(), "actions"=>s.view.turn.actions.unwrap_or(0) as INT,
        "coins"=>s.view.turn.coins.unwrap_or(0) as INT, "buys"=>s.view.turn.buys.unwrap_or(0) as INT,
        "potions"=>s.view.turn.potions.unwrap_or(0) as INT, "bought"=>s.bought,
        "coffers"=>s.me().tokens.coffers as INT, "villagers"=>s.me().tokens.villagers as INT,
        "debt"=>s.me().tokens.debt as INT, "hand_size"=>s.me().hand.count as INT,
        "deck_size"=>s.me().deck.count as INT, "discard_size"=>s.me().discard.count as INT,
        "other_hand_size"=>s.other().hand.count as INT,
        "other_turns"=>s.other().turns_taken.unwrap_or(0) as INT,
        "vp"=>s.me().vp.map_or(Dynamic::UNIT,|n|Dynamic::from_int(n as INT)),
        "enemy_vp"=>s.other().vp.map_or(Dynamic::UNIT,|n|Dynamic::from_int(n as INT)),
        "kind"=>s.d().kind.clone(), "purpose"=>s.d().purpose.clone(),
        "source"=>s.d().source.clone().unwrap_or_default(), "prompt"=>s.d().prompt.clone(),
        "min"=>s.d().min.unwrap_or(0) as INT, "max"=>s.d().max.unwrap_or(0) as INT,
        "len"=>s.d().options.len() as INT,
        "last_play"=>s.own_log().last_play.to_string(),"last_gain"=>s.own_log().last_gain.to_string(),
        "last_trash"=>s.own_log().last_trash.to_string(),"other_gain"=>s.other_log().last_gain.to_string(),
        "other_buy"=>s.other_log().last_buy.to_string(),
        "empty"=>s.view.supply.iter().filter(|p|p.count==0).count() as INT,
    );
    macro_rules! counts {
        ($s:ident,$($key:literal=>$val:expr),*)=>{
            $(e.register_fn($key,|$s:&mut Position,card:&str|$val.get(card).copied().unwrap_or(0) as INT);)*
        };
    }
    counts!(s,"hand"=>s.me().hand.known,"owned"=>s.me().owned.known,"enemy"=>s.other().owned.known,
            "in_play"=>s.me().in_play.known,"discard"=>s.me().discard.known,"deck"=>s.me().deck.known,
            "trash"=>s.view.trash.known);
    counts!(s, "first_gain"=>s.own_log().first_gain,"enemy_first_gain"=>s.other_log().first_gain,
            "gains"=>s.own_log().gains, "enemy_gains"=>s.other_log().gains,
            "plays"=>s.own_log().plays, "enemy_plays"=>s.other_log().plays);
    e.register_fn("pile", |s: &mut Position, name: &str| {
        s.view
            .supply
            .iter()
            .find(|p| p.card == name || p.top.as_deref() == Some(name))
            .map_or(-1, |p| p.count as INT)
    });
    e.register_fn("artifact", |s: &mut Position, name: &str| {
        s.me().artifacts.iter().any(|c| c == name)
    });
    e.register_fn("enemy_artifact", |s: &mut Position, name: &str| {
        s.other().artifacts.iter().any(|c| c == name)
    });
    e.register_fn("enemy_project", |s: &mut Position, name: &str| {
        s.other().projects.iter().any(|c| c == name)
    });
    e.register_fn("project", |s: &mut Position, name: &str| {
        s.me().projects.iter().any(|c| c == name)
    });
    e.register_fn("act", |s: &mut Position, act: &str| {
        s.find(|o| o.action == act)
    });
    e.register_fn("act", |s: &mut Position, act: &str, n: INT| {
        s.find(|o| o.action == act && o.value.map(INT::from) == Some(n))
    });
    e.register_fn("opt", |s: &mut Position, act: &str, card: &str| {
        s.choice(act, card)
    });
    e.register_fn("label", |s: &mut Position, part: &str| {
        s.find(|o| o.label.contains(part))
    });
    e.register_fn("card", |s: &mut Position, i: INT| {
        s.d()
            .options
            .get(i as usize)
            .and_then(|o| o.card.clone())
            .unwrap_or_default()
    });
    e.register_fn("action", |s: &mut Position, i: INT| {
        s.d()
            .options
            .get(i as usize)
            .map(|o| o.action.clone())
            .unwrap_or_default()
    });
    e.register_fn("zone", |s: &mut Position, i: INT| {
        s.d()
            .options
            .get(i as usize)
            .and_then(|o| o.zone.clone())
            .unwrap_or_default()
    });
    e.register_fn("value", |s: &mut Position, i: INT| {
        s.d()
            .options
            .get(i as usize)
            .and_then(|o| o.value)
            .map_or(Dynamic::UNIT, |n| Dynamic::from_int(n as INT))
    });
    e.register_fn("text", |s: &mut Position, i: INT| {
        s.d()
            .options
            .get(i as usize)
            .map(|o| o.label.clone())
            .unwrap_or_default()
    });
    e.register_fn("cost", |s: &mut Position, i: INT| {
        s.d()
            .options
            .get(i as usize)
            .and_then(|o| o.cost.as_ref())
            .map_or(-1, |c| c.coins as INT)
    });
    for (method, action) in [("play", "play"), ("buy", "buy"), ("pick", "")] {
        e.register_fn(method, move |s: &mut Position, card: &str| {
            s.choice(action, card)
        });
        e.register_fn(method, move |s: &mut Position, cards: Array| {
            s.rank(action, cards)
        });
    }
    e.register_fn("take", Position::take);
    e.register_fn("view", |s: &mut Position| rhai::serde::to_dynamic(&*s.view));
    e
}

pub struct AuditProgram {
    engine: Engine,
    predicate: AST,
}

impl AuditProgram {
    pub fn compile(source: &str) -> Result<Self> {
        ensure!(
            source.len() <= MAX_SOURCE,
            "script exceeds {MAX_SOURCE} bytes"
        );
        let engine = interpreter();
        let predicate = engine.compile(source).map_err(|e| anyhow!("{e}"))?;
        Ok(Self { engine, predicate })
    }

    pub fn matches(
        &self,
        table: &Table,
        seat: PlayerId,
        role: usize,
        answer: &Answer,
        history: &mut Rc<History>,
    ) -> Result<bool> {
        let s = Position::new(table, seat, history, role);
        let picks = answer
            .indices
            .iter()
            .flatten()
            .map(|&i| Dynamic::from_int(i.into()))
            .collect::<Array>();
        let mut scope = Scope::new();
        scope.push("s", s);
        scope.push("picks", picks);
        scope.push("named", answer.name.clone().unwrap_or_default());
        self.engine
            .eval_ast_with_scope::<bool>(&mut scope, &self.predicate)
            .map_err(|e| anyhow!("{e}"))
    }
}

pub struct Programs {
    engine: Engine,
    policies: [AST; 2],
    rules: [Vec<AST>; 2],
    first: Option<AST>,
    breakpoint: Option<AST>,
}
impl Programs {
    pub fn compile(
        policies: &[String; 2],
        rules: &[Vec<String>; 2],
        first: Option<&str>,
        breakpoint: Option<&str>,
    ) -> Result<Self> {
        let engine = interpreter();
        let compile = |s: &str| {
            ensure!(s.len() <= MAX_SOURCE, "script exceeds {MAX_SOURCE} bytes");
            engine.compile(s).map_err(|e| anyhow!("{e}"))
        };
        let compile_rules = |i: usize| {
            ensure!(
                rules[i].len() <= 16
                    && rules[i].iter().map(String::len).sum::<usize>() + policies[i].len()
                        <= MAX_SOURCE,
                "use at most 16 overrides and {MAX_SOURCE} bytes per role"
            );
            rules[i]
                .iter()
                .map(|s| compile(s))
                .collect::<Result<Vec<_>>>()
        };
        let rules = [compile_rules(0)?, compile_rules(1)?];
        let policies = [compile(&policies[0])?, compile(&policies[1])?];
        let first = first.map(compile).transpose()?;
        let breakpoint = breakpoint.map(compile).transpose()?;
        Ok(Self {
            engine,
            policies,
            rules,
            first,
            breakpoint,
        })
    }
    fn evaluate(&self, s: &Position, ast: &AST) -> Result<Dynamic> {
        let mut scope = Scope::new();
        scope.push("s", s.clone());
        self.engine
            .eval_ast_with_scope(&mut scope, ast)
            .map_err(|e| anyhow!("{e}"))
    }
    pub fn decide(
        &self,
        t: &Table,
        seat: PlayerId,
        role: usize,
        first: bool,
        history: &mut Rc<History>,
    ) -> Result<Action> {
        let s = Position::new(t, seat, history, role);
        let d = s.d();
        if !first && let Some(bp) = &self.breakpoint {
            let v = self.evaluate(&s, bp)?;
            if v.is_string() {
                return Ok(Action::Break(label(v.into_string().unwrap())?));
            }
            if v.as_bool().unwrap_or(false) {
                return Ok(Action::Break(s.key()));
            }
            ensure!(
                v.is_unit() || v.is_bool(),
                "breakpoint must return a label, bool or ()"
            );
        }
        let v = if let Some(ast) = self.first.as_ref().filter(|_| first) {
            self.evaluate(&s, ast)?
        } else {
            let mut value = Dynamic::UNIT;
            for ast in self.rules[role].iter().chain([&self.policies[role]]) {
                value = self.evaluate(&s, ast)?;
                if !value.is_unit() {
                    break;
                }
            }
            value
        };
        let pick = if v.is_unit() || v.as_int().ok() == Some(-1) {
            return Ok(Action::Ask(s.key()));
        } else if let Ok(i) = v.as_int() {
            Answer::indices(&d.id, vec![u32::try_from(i)?])
        } else if v.is_array() {
            let a = v
                .cast::<Array>()
                .iter()
                .map(|x| {
                    Ok(u32::try_from(
                        x.as_int().map_err(|_| anyhow!("expected index"))?,
                    )?)
                })
                .collect::<Result<Vec<_>>>()?;
            Answer::indices(&d.id, a)
        } else if v.is::<Signal>() {
            match v.cast::<Signal>() {
                Signal::Ask(key) => return Ok(Action::Ask(label(key)?)),
                Signal::Stop(key) => return Ok(Action::Stop(label(key)?)),
                Signal::Name(name) => Answer::name(&d.id, name),
            }
        } else {
            bail!(
                "expected index, array, name(), ask(), stop() or (), got {}",
                v.type_name()
            )
        };
        Ok(Action::Answer(pick))
    }
}
fn label(s: String) -> Result<String> {
    ensure!(
        !s.trim().is_empty() && s.len() <= 120 && !s.chars().any(char::is_control),
        "invalid stop label (use 1–120 readable bytes)"
    );
    Ok(s)
}
