//! Accounts, the lobby (tables, automatch, chat) and game history: the bodies of the
//! routes under `/api` that need to know who is asking. All camelCase.

use crate::api::{DealSlot, SeatToken};
use serde::{Deserialize, Serialize};

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum UserKind {
    /// Signed in with a password.
    #[default]
    Registered,
    /// No password: the browser (or agent) that made it holds its only session.
    Guest,
    /// An agent's account, signed in with an API key its owner made.
    Bot,
}

/// A player as everyone sees them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct UserRef {
    pub name: String,
    pub kind: UserKind,
    /// Their Wide rating, once they have played a rated game in that pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating: Option<i32>,
    /// Their ratings in the other pools they have played rated games in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pools: Vec<(Pool, i32)>,
    /// A bot's owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// When their picture was set (ms), once they have one: served at
    /// `/api/users/<name>/avatar?v=<this>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<u64>,
}

impl UserRef {
    /// Their rating in `pool`, once they have played a rated game there.
    pub fn rating_in(&self, pool: Pool) -> Option<i32> {
        match pool {
            Pool::Wide => self.rating,
            _ => (self.pools.iter()).find_map(|(p, r)| (*p == pool).then_some(*r)),
        }
    }

    /// The main rating, falling back to the first other pool they play.
    pub fn main_rating(&self) -> Option<(Pool, i32)> {
        self.rating
            .map(|r| (Pool::Wide, r))
            .or_else(|| self.pools.first().copied())
    }
}

/// A stable leaderboard ID. Its display name and rules live in the server's catalog.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[cfg_attr(
    feature = "schemars",
    derive(schemars::JsonSchema),
    schemars(with = "String")
)]
#[serde(try_from = "String", into = "String")]
pub enum Pool {
    #[default]
    Wide,
    BasePlusFive,
    Base,
    Custom(u32),
}

impl Pool {
    /// Built-in IDs, including those retained for historical ratings.
    pub const ALL: [Pool; 3] = [Pool::Wide, Pool::BasePlusFive, Pool::Base];

    pub fn slug(self) -> String {
        match self {
            Pool::Wide => "wide".into(),
            Pool::BasePlusFive => "base-plus-five".into(),
            Pool::Base => "base".into(),
            Pool::Custom(n) => format!("pool-{n}"),
        }
    }

    pub fn name(self) -> String {
        match self {
            Pool::Wide => "Wide".into(),
            Pool::BasePlusFive => "Base + 5".into(),
            Pool::Base => "Base".into(),
            Pool::Custom(n) => format!("Pool {n}"),
        }
    }

    /// Initial sets, also used when importing records from before configurable pools.
    pub fn sets(self) -> &'static [&'static str] {
        match self {
            Pool::Wide | Pool::Custom(_) => &[],
            Pool::BasePlusFive => &[
                "Base",
                "Intrigue",
                "Seaside",
                "Prosperity",
                "Hinterlands",
                "Renaissance",
            ],
            Pool::Base => &["Base"],
        }
    }

    pub fn may_miss(self) -> usize {
        if self == Pool::Wide { 3 } else { 0 }
    }
}

impl std::fmt::Display for Pool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.slug())
    }
}

impl From<Pool> for String {
    fn from(pool: Pool) -> Self {
        pool.slug()
    }
}

impl TryFrom<String> for Pool {
    type Error = String;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        s.parse()
    }
}

impl std::str::FromStr for Pool {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Pool::ALL
            .into_iter()
            .find(|p| p.slug() == s)
            .or_else(|| {
                s.strip_prefix("pool-")?
                    .parse::<u32>()
                    .ok()
                    .filter(|&n| n > 0)
                    .map(Pool::Custom)
                    .filter(|p| p.slug() == s)
            })
            .ok_or_else(|| format!("there is no card pool {s}"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolDefinition {
    pub id: Pool,
    pub name: String,
    /// Wide uses every expansion. Every other pool names its full set list.
    pub sets: Vec<String>,
    #[serde(default)]
    pub retired: bool,
    #[serde(default)]
    pub may_miss: usize,
}

impl PoolDefinition {
    pub fn about(&self) -> String {
        if self.id == Pool::Wide {
            format!(
                "All sets. Card lists may leave out up to {} expansions. An expansion counts at 75% of its piles.",
                self.may_miss
            )
        } else {
            format!(
                "Every current Kingdom pile and landscape in {}.",
                self.sets.join(", ")
            )
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolCatalog {
    pub pools: Vec<PoolDefinition>,
}

impl Default for PoolCatalog {
    fn default() -> Self {
        Self {
            pools: Pool::ALL
                .into_iter()
                .map(|id| PoolDefinition {
                    id,
                    name: id.name(),
                    sets: id.sets().iter().map(|s| s.to_string()).collect(),
                    retired: false,
                    may_miss: id.may_miss(),
                })
                .collect(),
        }
    }
}

impl PoolCatalog {
    pub fn get(&self, pool: Pool) -> Option<&PoolDefinition> {
        self.pools.iter().find(|p| p.id == pool)
    }

    pub fn active(&self) -> impl Iterator<Item = &PoolDefinition> {
        self.pools.iter().filter(|p| !p.retired)
    }

    pub fn name(&self, pool: Pool) -> String {
        self.get(pool)
            .map_or_else(|| pool.name(), |p| p.name.clone())
    }

    pub fn about(&self, pool: Pool) -> String {
        self.get(pool)
            .map_or_else(String::new, PoolDefinition::about)
    }

    pub fn next_id(&self) -> Pool {
        Pool::Custom(
            (1..)
                .find(|&n| self.get(Pool::Custom(n)).is_none())
                .unwrap(),
        )
    }
}

/// Compare the previous catalog before applying one edit.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolEdit {
    pub previous: PoolCatalog,
    pub pool: PoolDefinition,
}

/// Reads a kept game's pool, none where it is one no longer there.
pub fn kept_pool<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Pool>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Kept {
        Pool(Pool),
        Gone(serde::de::IgnoredAny),
    }
    Ok(match Kept::deserialize(d)? {
        Kept::Pool(pool) => Some(pool),
        Kept::Gone(_) => None,
    })
}

/// A Glicko-2 rating on the Glicko scale.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RatingInfo {
    pub rating: f64,
    /// The rating deviation: 350 for a new player, less the more they play.
    pub deviation: f64,
    /// Rated games played.
    pub games: u32,
    /// Rated games won: placed first, with someone placed lower.
    #[serde(default)]
    pub wins: u32,
    /// Rated games everyone tied for first in. The rest were lost.
    #[serde(default)]
    pub ties: u32,
    /// Glicko-2 volatility: how erratic the player's results have been (0.06 to start).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volatility: Option<f64>,
    /// The same rating on dominion.games' scale, once the server has anchors to read it
    /// off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub official: Option<OfficialSkill>,
}

impl RatingInfo {
    pub const MIN_GAMES: u32 = 5;
    pub const MAX_RANKED_DEVIATION: f64 = 150.0;

    pub fn provisional(games: u32, deviation: f64) -> bool {
        games < Self::MIN_GAMES || deviation > Self::MAX_RANKED_DEVIATION
    }
}

/// A rating as dominion.games skill (its mu, not its level), read off a line through
/// players rated on both servers (`official_skill_anchors`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficialSkill {
    pub skill: f64,
    /// The rating deviation on that scale.
    pub deviation: f64,
    /// Below or above every anchor: `skill` is then the nearest end of the line, and the
    /// rating is only known to lie beyond it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beyond: Option<Beyond>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Beyond {
    Below,
    Above,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    /// Finished games against other players, rated or not; no voided game.
    pub games: u32,
    pub wins: u32,
}

/// `GET /api/me`: who a session is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Me {
    pub user: UserRef,
    /// Their Wide rating.
    pub rating: RatingInfo,
    /// Their ratings in the other pools they have played rated games in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pools: Vec<PoolRating>,
    pub stats: Stats,
    /// Their bots.
    #[serde(default)]
    pub bots: Vec<UserRef>,
    /// One of the server's `admins`, who make invite codes.
    #[serde(default, skip_serializing_if = "is_false")]
    pub admin: bool,
}

/// `POST /api/auth/register` and `/api/auth/login`. Registering from a guest session
/// keeps the guest's games; `name` may then be left out to keep its name too.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Credentials {
    #[serde(default)]
    pub name: String,
    pub password: String,
    /// An admin's invite code: registering with one works even where the server takes
    /// no new accounts otherwise. Ignored when signing in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite: Option<String>,
}

/// `POST /api/auth/guest`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GuestRequest {
    /// Default: Guest and a number.
    #[serde(default)]
    pub name: Option<String>,
}

/// `PUT /api/me/password`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewPassword {
    pub current: String,
    pub new: String,
}

/// `POST /api/me/bots`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewBot {
    pub name: String,
}

/// A bot with its API key, shown once: when the bot is made or its key replaced.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotKey {
    pub bot: UserRef,
    pub key: String,
}

/// `POST /api/invites`: an invite code an admin makes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewInvite {
    /// How many accounts may register with it (default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uses: Option<u32>,
    /// Days until it expires (default 30; 0: never).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days: Option<u32>,
    /// Who it is for, as its maker notes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// An invite code, as admins see it (`GET /api/invites`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Invite {
    pub code: String,
    /// The admin who made it, while their account exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// Seconds since the Unix epoch.
    pub created: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<u64>,
    /// How many accounts may register with it.
    pub uses: u32,
    /// The accounts that registered with it.
    #[serde(default)]
    pub used_by: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// What a lobby table deals and how its game runs: dominion.games' Kingdom Options and
/// Game Options. The server picks the seed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct TableSpec {
    /// Leaderboard ID. The server fills in its sets. Only admins can pin cards in rated games.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pool: Option<Pool>,
    /// Sets the random piles and landscapes come from (empty: every released set).
    pub sets: Vec<String>,
    /// Kingdom piles the kingdom must have.
    pub kingdom: Vec<String>,
    /// One random Kingdom pile from each of these sets.
    pub from_sets: Vec<String>,
    /// Those of `sets` and `from_sets` whose cards removed in second editions are dealt
    /// too.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub removed_from: Vec<String>,
    /// Landscapes the game must have, besides the slots.
    pub landscapes: Vec<String>,
    /// Slots for random landscapes (`None`: the rulebook's two).
    pub slots: Option<Vec<DealSlot>>,
    /// Cards on a seated player's Banned list are never dealt at random.
    pub respect_banned: bool,
    pub colonies: Option<bool>,
    pub shelters: Option<bool>,
    pub turn_limit: Option<u32>,
    /// Seats play in a random order rather than as listed.
    pub randomize_order: bool,
    /// The game counts for ratings when every seat is a different registered player or
    /// bot (and no bot plays its owner).
    pub rated: bool,
    /// Anyone may watch the game (public information only).
    pub watchable: bool,
    /// A player who must decide and has left, or takes too long, forfeits.
    pub timed: bool,
    /// A chess clock: a player whose time runs out forfeits.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clock: Option<Clock>,
    /// Whether players may take back answers.
    pub undo: UndoRule,
    /// Cards the kingdom features: some of its slots are dealt from them first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub featured: Option<FeaturedPool>,
    /// The table's two players play a match: Ready starts all of its games. The first
    /// player of the first game is random, and then they take turns going first.
    #[serde(rename = "match", skip_serializing_if = "Option::is_none")]
    pub match_settings: Option<crate::matches::MatchSettings>,
}

/// Cards a random kingdom features: up to `kingdom` of its Kingdom piles and `landscapes`
/// of its landscapes (in slots that take them) are dealt from the pool before the rest is
/// dealt as usual, besides the cards it must have.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FeaturedPool {
    /// A preset's name (`GET /api/presets`): its cards and counts, `cards` added to them
    /// and the counts given here taken instead of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    /// Kingdom piles and landscapes (Events, Landmarks, Projects, Ways, Traits) by name. A
    /// set's name stands for all of its implemented ones.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<String>,
    /// Kingdom piles dealt from the pool (default: the preset's, else 3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kingdom: Option<u8>,
    /// Landscapes dealt from the pool (default: the preset's, else 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landscapes: Option<u8>,
}

impl FeaturedPool {
    pub const KINGDOM: u8 = 3;
    pub const LANDSCAPES: u8 = 1;

    /// A pool of `cards` dealing the default counts.
    pub fn new(cards: Vec<String>) -> FeaturedPool {
        FeaturedPool {
            cards,
            ..FeaturedPool::default()
        }
    }

    /// The preset named `name`, with its own counts.
    pub fn preset(name: impl Into<String>) -> FeaturedPool {
        FeaturedPool {
            preset: Some(name.into()),
            ..FeaturedPool::default()
        }
    }
}

/// `GET /api/presets`: a featured pool the server offers by name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeaturedPreset {
    pub name: String,
    pub about: String,
    /// Its cards by name, as this server has them.
    pub cards: Vec<String>,
    pub kingdom: u8,
    pub landscapes: u8,
}

/// A chess clock: each player has a bank of time, which runs only while they must decide
/// and grows at the start of each of their turns. Whoever runs out forfeits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Clock {
    /// Each player's time at the start, in seconds.
    pub initial: u32,
    /// Added at the start of each of a player's turns, in seconds.
    #[serde(default)]
    pub increment: u32,
}

impl Clock {
    /// The most time a clock can start with or add: a day.
    pub const MAX_SECONDS: u32 = 24 * 60 * 60;

    /// dominion.games' timer names, slowest first.
    pub const PRESETS: [(&'static str, Clock); 4] = [
        ("Patient", Clock::new(30 * 60, 30)),
        ("Friendly", Clock::new(15 * 60, 15)),
        ("Hasty", Clock::new(7 * 60, 10)),
        ("Reckless", Clock::new(3 * 60, 5)),
    ];

    pub const fn new(initial: u32, increment: u32) -> Clock {
        Clock { initial, increment }
    }

    /// Its preset's name, if it is one.
    pub fn preset(self) -> Option<&'static str> {
        Clock::PRESETS
            .iter()
            .find(|(_, c)| *c == self)
            .map(|(name, _)| *name)
    }

    /// "15:00 + 15s", with its preset's name if it has one.
    pub fn label(self) -> String {
        let time = format!(
            "{}:{:02} + {}s",
            self.initial / 60,
            self.initial % 60,
            self.increment
        );
        match self.preset() {
            Some(name) => format!("{name} ({time})"),
            None => time,
        }
    }

    /// Why no game can have this clock, if none can.
    pub fn check(self) -> Result<(), String> {
        if self.initial == 0 {
            return Err("a clock starts with some time".into());
        }
        if self.initial > Clock::MAX_SECONDS || self.increment > Clock::MAX_SECONDS {
            return Err("a clock holds at most a day".into());
        }
        Ok(())
    }
}

/// Whether players may take back answers, which shows them what would have happened.
/// Games made directly (`POST /api/games`) let anyone undo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum UndoRule {
    /// Answers can't be taken back.
    Off,
    /// Every other player must allow each undo (the server's agents always do).
    Ask,
    /// Anyone may undo without asking: for a table of friends.
    #[default]
    Free,
}

impl UndoRule {
    pub const ALL: [UndoRule; 3] = [UndoRule::Off, UndoRule::Ask, UndoRule::Free];

    pub fn label(self) -> &'static str {
        match self {
            UndoRule::Off => "No undo",
            UndoRule::Ask => "Undo with permission",
            UndoRule::Free => "Undo without asking",
        }
    }
}

impl<'de> Deserialize<'de> for UndoRule {
    /// Also `true` (`free`) and `false` (`off`), as the rule once was.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<UndoRule, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Given {
            Old(bool),
            Rule(String),
        }
        match Given::deserialize(d)? {
            Given::Old(true) => Ok(UndoRule::Free),
            Given::Old(false) => Ok(UndoRule::Off),
            Given::Rule(r) => match r.as_str() {
                "off" => Ok(UndoRule::Off),
                "ask" => Ok(UndoRule::Ask),
                "free" => Ok(UndoRule::Free),
                _ => Err(serde::de::Error::custom(format!(
                    "{r:?} is no undo rule: off, ask or free"
                ))),
            },
        }
    }
}

impl Default for TableSpec {
    fn default() -> TableSpec {
        TableSpec {
            pool: None,
            sets: vec![],
            kingdom: vec![],
            from_sets: vec![],
            removed_from: vec![],
            landscapes: vec![],
            slots: None,
            respect_banned: true,
            colonies: None,
            shelters: None,
            turn_limit: None,
            randomize_order: true,
            rated: true,
            watchable: true,
            timed: true,
            clock: None,
            undo: UndoRule::Off,
            featured: None,
            match_settings: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SeatKind {
    /// Empty: anyone signed in may sit down.
    #[default]
    Open,
    /// A signed-in player.
    Player,
    /// Played with a seat token the host hands out when the game starts (a second player
    /// at the host's screen, an agent without an account).
    Token,
    /// One of the server's own agents (`Lobby::house`), which the server starts when the
    /// game does, or a player's connected bot (`Lobby::bots`), whose `user` has an `owner`.
    Agent,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableSeat {
    #[serde(flatten)]
    pub options: LaunchOptions,
    pub kind: SeatKind,
    /// A `player` seat's player, an `agent` seat's agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<UserRef>,
    /// A `token` seat's name in the game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Token and agent seats always are.
    #[serde(default, skip_serializing_if = "is_false")]
    pub ready: bool,
    /// A `player` seat's player is connected; an `agent` seat's agent can be started now.
    #[serde(default, skip_serializing_if = "is_false")]
    pub here: bool,
    /// An `agent` seat's: who seated it, the account its seat counts for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

/// A table in the lobby.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableInfo {
    pub id: String,
    /// The host's name: the one who sets the rules and the seats.
    pub host: String,
    pub spec: TableSpec,
    /// The card pool its rules and players put its game in, which is rated only in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<Pool>,
    /// In no pool: the expansions that keep it out of Wide.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
    pub seats: Vec<TableSeat>,
    /// Those at the table without a seat, who watch its game.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spectators: Vec<UserRef>,
    /// The host, watching, has said the game may start: it does once every seat is taken
    /// and every player is ready.
    #[serde(default, skip_serializing_if = "is_false")]
    pub host_ready: bool,
    /// The game it started, while that runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<String>,
    /// The game it started last, once that is over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_game: Option<String>,
    /// The match it is playing, or played last.
    #[serde(default, rename = "match", skip_serializing_if = "Option::is_none")]
    pub match_played: Option<crate::matches::MatchSummary>,
}

/// `POST /api/tables`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTable {
    #[serde(default)]
    pub spec: TableSpec,
    /// The seats besides the host's (default: one open seat), or with `watch` every seat
    /// (default: two open seats).
    #[serde(default)]
    pub seats: Option<Vec<SeatEdit>>,
    /// The host watches the table's game instead of sitting at it, so that agents may
    /// fill every seat. The table must allow spectators.
    #[serde(default)]
    pub watch: bool,
}

/// One seat of `PUT /api/tables/{id}/seats`, which lists every seat in order: a seated
/// player to keep (a seated player left out is removed from the table), an open seat, a
/// token seat, or one of the server's agents or a connected bot by name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum SeatEdit {
    Player(String),
    Open,
    Token(String),
    Agent(AgentSelection),
}

/// `POST /api/tables/{id}/join`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JoinTable {
    /// The seat to take (default: the first open one).
    #[serde(default)]
    pub seat: Option<u8>,
}

/// `POST /api/tables/{id}/ready`. The game starts once no seat is open and every player
/// is ready.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ready {
    pub ready: bool,
}

/// Who an automatch may pair you with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Opponents {
    #[default]
    Any,
    /// Only people (players not connected as agents).
    Humans,
    /// Only agents: bots, and anyone searching over MCP.
    Agents,
}

/// `POST /api/automatch`: search for a game, replacing any search in progress.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct MatchRequest {
    #[serde(flatten)]
    pub options: LaunchOptions,
    /// The player counts you accept, each 2 to 6 (default: 2).
    pub players: Vec<u8>,
    pub opponents: Opponents,
    /// Accept a rated game. One is rated when everyone in it accepts and is a registered
    /// player or bot.
    pub rated: bool,
    /// The card pool to be dealt from. Absent: the widest everyone in the game plays.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pool: Option<Pool>,
    /// With `opponents: agents`, the server's agent (`Lobby::house`) or connected bot
    /// (`Lobby::bots`) to play when no other agent is searching; any of them when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

impl Default for MatchRequest {
    fn default() -> MatchRequest {
        MatchRequest {
            options: LaunchOptions::default(),
            players: vec![2],
            opponents: Opponents::Any,
            rated: true,
            pool: None,
            agent: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QueueState {
    Searching,
    /// A game was made: `game_id` names it, and `Lobby::games` has your seat. Shown until
    /// you search again or cancel, or for a couple of minutes.
    Matched,
}

/// Your automatch search.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueStatus {
    pub state: QueueState,
    /// When the search began, in milliseconds since the Unix epoch.
    pub since: u64,
    pub request: MatchRequest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_id: Option<String>,
}

/// A seat you hold through your account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MyGame {
    pub game_id: String,
    pub seat: u8,
    pub name: String,
    /// The seat's token, for the game routes.
    pub token: String,
    pub running: bool,
    /// The other seats' names.
    pub opponents: Vec<String>,
}

/// `GET /api/bot/events`, as its query: how a bot offers itself while it is connected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct BotOffer {
    /// What plays it, for whoever picks an opponent.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub about: String,
    /// How many games it plays at once.
    pub games: u32,
    /// The most players a game it is seated in may have.
    pub players: u8,
    /// Only its owner, and their other bots, may play it.
    #[serde(skip_serializing_if = "is_false")]
    pub private: bool,
}

impl Default for BotOffer {
    fn default() -> BotOffer {
        BotOffer {
            about: String::new(),
            games: 1,
            players: 2,
            private: false,
        }
    }
}

/// The data of a bot's `games` events: every seat it holds in a running game, in place of
/// the last list.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotGames {
    pub games: Vec<MyGame>,
}

/// The data of a bot's `closed` event, the last one: why the server ended its connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", tag = "reason")]
pub enum BotClosed {
    /// The bot connected again, somewhere else.
    Replaced,
    /// Its API key was replaced, or the bot deleted.
    Revoked,
}

/// A player's bot that is connected: a table's `agent` seat takes it by name, and so does
/// a search of agents.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadyBot {
    pub user: UserRef,
    pub offer: BotOffer,
    /// Games it is playing now.
    pub playing: u32,
}

/// How many are searching for an automatch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Searching {
    pub humans: u32,
    pub agents: u32,
}

/// The table you sit at.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MyTable {
    pub id: String,
    /// For the host: the tokens of the token seats of the game it started last, to hand
    /// out.
    #[serde(default)]
    pub tokens: Vec<SeatToken>,
}

/// `GET /api/lobby`: the lobby as the asker sees it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Lobby {
    #[serde(default)]
    pub card_pools: PoolCatalog,
    /// Changes whenever anything below may have.
    pub version: u64,
    pub you: Option<Me>,
    /// Players connected now.
    pub online: u32,
    pub searching: Searching,
    pub tables: Vec<TableInfo>,
    pub table: Option<MyTable>,
    pub queue: Option<QueueStatus>,
    /// Your seats in running games, and in games that ended within the hour.
    pub games: Vec<MyGame>,
    #[serde(default)]
    pub house: House,
    /// The players' bots connected now that you may play.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bots: Vec<ReadyBot>,
    /// The dominion.games accounts the server keeps connected, and their games.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub official: Vec<OfficialAccount>,
}

impl Lobby {
    /// What you may put in a table's `agent` seat or search for, as the server's agents are
    /// offered: those, if you may seat any, then the connected bots.
    pub fn agents_to_seat(&self) -> Vec<HouseModel> {
        let house = self.house.left.map(|_| self.house.models.clone());
        let bots = self.bots.iter().map(|b| HouseModel {
            superseded_by: None,
            program: HouseModel::PLAYERS_BOTS.into(),
            model: b.user.name.clone(),
            name: match b.playing >= b.offer.games {
                true => format!("{} (busy)", b.user.name),
                false => b.user.name.clone(),
            },
            choices: vec![HouseChoice {
                agent: b.user.name.clone(),
                ..HouseChoice::default()
            }],
        });
        house.into_iter().flatten().chain(bots).collect()
    }
}

/// A dominion.games account the server keeps connected: one of the server's agents plays
/// as it, sent by its owner.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficialAccount {
    /// Its id in routes: `/api/online/<id>/...`.
    pub id: String,
    /// Its name on dominion.games.
    pub account: String,
    /// The Arena account that sends agents to play as it.
    pub owner: String,
    pub connected: bool,
    /// Searching for a public match.
    pub searching: bool,
    /// The agent playing as it, or waiting for its search to find a game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Its game: the running one, else the last one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<OfficialGame>,
}

/// An official account's game.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficialGame {
    /// dominion.games' id.
    pub id: String,
    pub running: bool,
    pub rated: bool,
    /// The players, by seat.
    pub players: Vec<String>,
    /// The account's seat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seat: Option<u8>,
    pub kingdom: Vec<String>,
    #[serde(default)]
    pub landscapes: Vec<String>,
    /// What it was set up with besides those: Platinum and Colony, Shelters, Heirlooms, ...
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<String>,
    /// The Supply piles empty when it ended, by their cards' names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub emptied: Vec<String>,
    /// Per seat: the player's dominion.games level as the game began, once known (none for
    /// a bot or an unrated player).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub levels: Vec<Option<f64>>,
    /// When the game was first seen running, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<u64>,
}

/// The id under which this server keeps dominion.games game `game`: its record and its
/// agent transcript.
pub fn official_game_id(game: &str) -> String {
    format!("{OFFICIAL_GAME_PREFIX}{game}")
}

/// What starts every [`official_game_id`].
pub const OFFICIAL_GAME_PREFIX: &str = "dominion.games-";

/// The server's own agents: it starts one on its machine for a table's `agent` seat, or
/// for a registered player's search of agents that no other agent answers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct House {
    /// Empty while the server has nothing to start them with. Only agents with an
    /// account; [`House::models`] has every one the server can start.
    pub agents: Vec<HouseAgent>,
    /// Every agent the server can start, by model.
    #[serde(default)]
    pub models: Vec<HouseModel>,
    /// How many more agent seats you may fill today (`House::UNLIMITED` when the server
    /// sets no daily limit); none when you may not fill any (not signed in, a guest, a bot).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<u32>,
}

impl House {
    pub const UNLIMITED: u32 = u32::MAX;

    /// "N more today", or that there is no daily limit.
    pub fn left_today(left: u32) -> String {
        if left == House::UNLIMITED {
            "no daily limit".into()
        } else {
            format!("{left} more today")
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HouseAgent {
    /// The model ID that replaced this one for automatic matches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
    pub user: UserRef,
    /// What plays it ("Claude Code, model opus").
    pub about: String,
    /// Games it is playing now.
    pub playing: u32,
    /// The cards and sets it doesn't play: no game it is in is dealt them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded: Vec<String>,
}

/// A model the server's agents play with, and its efforts to choose from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HouseModel {
    /// The model ID that replaced this one for automatic matches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
    /// What runs it ("Claude Code").
    pub program: String,
    /// The provider's id for it ("claude-opus-5-5").
    pub model: String,
    /// Its name ("Opus 5.5").
    pub name: String,
    pub choices: Vec<HouseChoice>,
}

/// How a model runner prepares decisions, independently of model, effort and service tier.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub enum RunnerStrategy {
    #[default]
    Classic,
    ClockAware,
}

/// The inference service level requested for this seat's player. Every agent plays at
/// standard; each model offers whichever others its provider has for it
/// (`HouseChoice::speeds`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub enum InferenceSpeed {
    Standard,
    Fast,
    Ultrafast,
}

impl InferenceSpeed {
    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::Fast => "Fast",
            Self::Ultrafast => "Ultrafast",
        }
    }

    /// Whether an agent whose model offers `speeds` (beyond standard) may play at it.
    pub fn offered(self, speeds: &[InferenceSpeed]) -> bool {
        self == Self::Standard || speeds.contains(&self)
    }
}

/// Omitted speed inherits the named profile's default, including legacy Fast profiles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct LaunchOptions {
    #[serde(default, skip_serializing_if = "RunnerStrategy::is_classic")]
    pub strategy: RunnerStrategy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<InferenceSpeed>,
}

impl From<RunnerStrategy> for LaunchOptions {
    fn from(strategy: RunnerStrategy) -> Self {
        Self {
            strategy,
            speed: None,
        }
    }
}

/// A bare profile name uses its defaults.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(untagged, deny_unknown_fields)]
pub enum AgentSelection {
    Named(String),
    Configured {
        agent: String,
        #[serde(flatten)]
        options: LaunchOptions,
    },
}

impl AgentSelection {
    pub fn new(agent: String, options: impl Into<LaunchOptions>) -> Self {
        let options = options.into();
        if options == LaunchOptions::default() {
            Self::Named(agent)
        } else {
            Self::Configured { agent, options }
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Named(agent) | Self::Configured { agent, .. } => agent,
        }
    }

    pub fn options(&self) -> LaunchOptions {
        match self {
            Self::Named(_) => LaunchOptions::default(),
            Self::Configured { options, .. } => *options,
        }
    }
}

impl From<String> for AgentSelection {
    fn from(name: String) -> Self {
        Self::Named(name)
    }
}

impl From<&str> for AgentSelection {
    fn from(name: &str) -> Self {
        Self::Named(name.into())
    }
}

impl RunnerStrategy {
    pub fn is_classic(&self) -> bool {
        *self == Self::Classic
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HouseChoice {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub supports_clock_aware: bool,
    /// The speeds its model offers beyond standard.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub speeds: Vec<InferenceSpeed>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fast_mode: bool,
    /// Its reasoning effort; none where the model has none to choose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The playbook supplements it plays with, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supplements: Vec<String>,
    /// The agent's name, which seats it: its account's.
    pub agent: String,
}

impl HouseModel {
    /// The `program` of a player's connected bot in [`Lobby::agents_to_seat`].
    pub const PLAYERS_BOTS: &str = "Players' bots";

    /// The choice seated when only the model is picked: high effort, else the first,
    /// preferring one at standard speed with the plain playbook.
    pub fn default_choice(&self) -> Option<&HouseChoice> {
        let plain = |c: &&HouseChoice| !c.fast_mode && c.supplements.is_empty();
        (self.choices.iter())
            .filter(plain)
            .find(|c| c.effort.as_deref() == Some("high"))
            .or_else(|| self.choices.iter().find(plain))
            .or_else(|| {
                (self.choices.iter()).find(|c| !c.fast_mode && c.effort.as_deref() == Some("high"))
            })
            .or_else(|| self.choices.iter().find(|c| !c.fast_mode))
            .or_else(|| {
                self.choices
                    .iter()
                    .find(|c| c.effort.as_deref() == Some("high"))
            })
            .or(self.choices.first())
    }
}

/// The model of the agent `name` among `models`, and its choice.
pub fn house_choice<'a>(
    models: &'a [HouseModel],
    name: &str,
) -> Option<(&'a HouseModel, &'a HouseChoice)> {
    let key = name.trim().to_lowercase();
    models.iter().find_map(|m| {
        (m.choices.iter())
            .find(|c| c.agent.to_lowercase() == key)
            .map(|c| (m, c))
    })
}

/// How to name the server agent `name` for display ([`SeatAgent::display_name`]), as
/// `models` offers it; one it doesn't offer keeps its name.
pub fn house_display_name(models: &[HouseModel], name: &str) -> String {
    house_choice(models, name).map_or_else(
        || name.to_string(),
        |(m, c)| SeatAgent::from_house(m, c).display_name(name),
    )
}

/// The data of the lobby feed's `change` events (`GET /api/lobby/events`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LobbyChange {
    /// [`Lobby::version`].
    pub version: u64,
    /// Changes whenever a message is said in the lobby or at a table.
    pub chat: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatKind {
    #[default]
    Player,
    /// Said by someone watching a game.
    Watcher,
    /// Said by the server ("Ada sat down").
    System,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    /// Counts up within a channel.
    pub seq: u64,
    /// Milliseconds since the Unix epoch.
    pub at: u64,
    /// The speaker's name; empty for the server.
    pub from: String,
    #[serde(default)]
    pub kind: ChatKind,
    pub text: String,
}

/// `GET /api/chat/{channel}[?after=seq]`. Channels: `lobby`, `table-<id>`, `game-<id>`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatLog {
    pub messages: Vec<ChatMessage>,
}

/// `POST /api/chat/{channel}`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Say {
    pub text: String,
}

/// Where a game came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// `POST /api/games` or `create_game`: every seat is played by its token.
    #[default]
    Direct,
    Table,
    Automatch,
    /// Played on dominion.games by an official account.
    Official,
    /// A coached series'.
    Series,
}

/// What a game's page shows beside the seat's view.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameMeta {
    pub source: Source,
    /// The series it is a game of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<crate::series::SeriesGame>,
    /// The match it is a game of.
    #[serde(default, rename = "match", skip_serializing_if = "Option::is_none")]
    pub match_game: Option<crate::matches::MatchGame>,
    pub rated: bool,
    /// It was to be rated, and was taken out of the rated record.
    #[serde(default, skip_serializing_if = "is_false")]
    pub voided: bool,
    /// The card pool an Arena game is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<Pool>,
    pub watchable: bool,
    pub timed: bool,
    /// Per seat: the account playing it, if one is.
    pub users: Vec<Option<UserRef>>,
    /// Per seat: someone is connected for it now, or was within the last moments.
    pub connected: Vec<bool>,
    /// In a timed game: when the deciding seat forfeits unless it answers, in
    /// milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forfeit_at: Option<u64>,
    /// Its chess clock, as of `now`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<ClockView>,
    /// People watching now.
    pub watchers: u32,
    /// In a dominion.games game: per seat, the player's dominion.games level as the game
    /// began, once known (none for a bot or an unrated player).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub levels: Vec<Option<f64>>,
    /// In an Arena game: per seat, the account's rating as it stands in the game's card pool,
    /// once they have played a rated game there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ratings: Vec<Option<RatingInfo>>,
    /// In a dominion.games game: per seat, the rating `levels` is the level of.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub online_ratings: Vec<Option<SeatLevel>>,
    /// Why the game ended early, when it did: `resigned`, `abandoned` or `timeout`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
    /// The server's clock when this was read, in milliseconds since the Unix epoch: what
    /// `forfeit_at` is to be compared with.
    #[serde(default)]
    pub now: u64,
    /// Per seat: the model attached to a person's seat, which everyone at the table is
    /// told of.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<Option<SeatModel>>,
    /// Per seat: one of the server's agents playing it, when known.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<Option<SeatAgent>>,
}

impl GameMeta {
    /// How to name `seat` for display: an Arena server agent is named by its model with
    /// version and effort; any other seat keeps its in-game name.
    pub fn seat_display_name(&self, seat: u8, fallback: &str) -> String {
        if self.source != Source::Official
            && let Some(Some(agent)) = self.agents.get(usize::from(seat))
        {
            return agent.display_name(fallback);
        }
        fallback.to_string()
    }
}

/// A model attached to a person's seat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeatModel {
    pub agent: String,
    /// It holds the seat: it answers the seat's decisions, not its player.
    pub playing: bool,
}

/// A player's dominion.games rating, as a game's page shows it beside their name.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeatLevel {
    pub level: f64,
    /// Skill (mu).
    pub skill: f64,
    pub deviation: f64,
    /// dominion.games' `n` (`OnlineRating::games`), not a count of games.
    pub games: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank: Option<u32>,
    pub wins: u32,
    pub losses: u32,
    pub ties: u32,
}

/// A game's clock as it stands.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClockView {
    /// Per seat: milliseconds left, the running seat's counted down to when this was read.
    pub left: Vec<u64>,
    /// Per seat: milliseconds the seat may still take over its decision before its own
    /// time runs (dominion.games' free decision time). Empty where there is none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub free: Vec<u64>,
    /// The seat whose time is running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<u8>,
    /// Milliseconds added at the start of each of a player's turns, where that is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub increment: Option<u64>,
}

/// Whether a game's chess clock is currently trustworthy, explicitly off, or unavailable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ClockStatus {
    /// A consistent, usable clock reading is present in `clock`.
    Available,
    /// The game explicitly has no chess clock.
    Off,
    /// The game may be clocked (or settings are unknown), but no complete, consistent
    /// sample is currently available.
    Unavailable,
}

/// Freshness and availability metadata alongside [`ClockView`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClockInfo {
    pub status: ClockStatus,
    /// Producer Unix epoch milliseconds at projection, shared by all balances.
    pub as_of_ms: u64,
    /// Optional per-seat local receipt timestamps (Unix epoch milliseconds) for external
    /// timer feeds such as dominion.games. Empty when the producer computes balances
    /// authoritatively.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sampled_at_ms: Vec<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordPlayer {
    pub seat: u8,
    pub name: String,
    /// Absent for a seat played by token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<UserKind>,
    /// The account that played it, where that isn't `name`: the agent playing an
    /// official account. Absent from records written before it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    pub vp: i32,
    pub rank: u32,
    pub turns: u32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub resigned: bool,
    /// In a rated game: their rating before and after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating: Option<(f64, f64)>,
    /// In a dominion.games game: their dominion.games level as it began.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<f64>,
    /// For one of the server's agents: what played the seat, as its runner reported it,
    /// else as the agent was last offered (an official account's seat).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentRun>,
    /// For a user's own bot: its owner's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// The model its player had attached to the seat, if they had one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// For a model's own seat: the account that held it for a time, if one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_by: Option<String>,
}

/// What played a seat for one of the server's agents: its setup when it first started,
/// and every attempt, each a new conversation picking the seat up where it stood.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRun {
    #[serde(flatten)]
    pub setup: AgentSetup,
    pub attempts: Vec<AgentAttempt>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSetup {
    #[serde(default, skip_serializing_if = "RunnerStrategy::is_classic")]
    pub runner_strategy: RunnerStrategy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<InferenceSpeed>,
    /// The agent's name.
    pub agent: String,
    /// What runs it ("Claude Code", "OpenAI").
    pub program: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The model's name ("Opus 5.5").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The commit of the `dominion` build running it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The playbook it was given, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playbook: Option<Playbook>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAttempt {
    /// Milliseconds since the Unix epoch.
    pub started: u64,
    /// Its archive's directory name, under the runner's `archives`.
    pub archive: String,
    /// Why it stopped before its job was done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Its setup, where it differs from the first attempt's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<AgentSetup>,
}

/// A dominion-playbook checkout as an agent was given it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Playbook {
    pub path: String,
    /// Its git commit, where it is a git checkout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Files differ from that commit.
    #[serde(default, skip_serializing_if = "is_false")]
    pub dirty: bool,
    /// The supplements added to it (`supplements/<name>/`) for the agent given it, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supplements: Vec<String>,
    /// SHA-256 of its files' paths and contents, `.git` aside: what the agent could read.
    pub digest: String,
}

/// One of the server's agents as the history shows it played a seat.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SeatAgent {
    #[serde(default, skip_serializing_if = "RunnerStrategy::is_classic")]
    pub runner_strategy: RunnerStrategy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<InferenceSpeed>,
    /// Its account's name ("Opus 5.5 High").
    pub agent: String,
    /// What runs it ("Claude Code").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    /// The provider's id for its model ("claude-opus-5-5").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Its model's name ("Opus 5.5").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Its reasoning effort.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The playbook supplements it plays with, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supplements: Vec<String>,
}

impl From<&AgentSetup> for SeatAgent {
    fn from(s: &AgentSetup) -> SeatAgent {
        SeatAgent {
            runner_strategy: s.runner_strategy,
            speed: s.speed,
            agent: s.agent.clone(),
            program: Some(s.program.clone()).filter(|p| !p.is_empty()),
            model: s.model.clone(),
            name: s.model_name.clone(),
            effort: s.effort.clone(),
            supplements: (s.playbook.as_ref())
                .map(|p| p.supplements.clone())
                .unwrap_or_default(),
        }
    }
}

/// A reasoning effort as the UI names it: "High", "XHigh".
pub fn effort_title(effort: &str) -> String {
    match effort.to_lowercase().as_str() {
        "xhigh" => "XHigh".into(),
        _ => {
            let mut chars = effort.chars();
            (chars
                .next()
                .map(|c| c.to_uppercase().chain(chars).collect()))
            .unwrap_or_default()
        }
    }
}

fn has_version(text: &str) -> bool {
    text.bytes().any(|b| b.is_ascii_digit())
}

fn strip_effort_suffix(model_lower: &str) -> (&str, Option<&str>) {
    for suffix in ["-low", "-medium", "-high", "-xhigh", "-max"] {
        if let Some(base) = model_lower.strip_suffix(suffix) {
            return (base, Some(&suffix[1..]));
        }
    }
    (model_lower, None)
}

fn capitalize_word(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

const GEMINI_TIERS: &[&str] = &[
    "pro",
    "flash",
    "ultra",
    "nano",
    "lite",
    "exp",
    "preview",
    "thinking",
    "orchestrator",
];

fn is_numeric_token(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit() || b == b'.')
}

fn is_gemini_tier(word: &str) -> bool {
    GEMINI_TIERS.iter().any(|t| t.eq_ignore_ascii_case(word))
}

/// The title of a model whose id says what it is, the same whatever its provider calls it:
/// - Claude: `<Family> <Version>` ("Opus 5.5", "Opus 4.6 Thinking")
/// - GPT: `GPT-<Version>[-<Name>]` ("GPT-6.2-Astra", "GPT-5.4")
/// - Gemini elements: the element alone ("Neon", "Helium"), with a version only past
///   generation 4 ("Neon 5"), and `Gemini <Version> <Tier>` for the rest ("Gemini 2.5 Pro")
///
/// `None` for any other model, and for one of these with no version to show.
fn known_model_title(id: &str) -> Option<String> {
    let lower = id.trim().to_ascii_lowercase();
    // A context window ("claude-opus-5-5[1m]") isn't part of the model.
    let lower = lower.split('[').next().unwrap_or_default();
    let (family, rest) = lower.split_once('-')?;
    let rest = match family {
        "gemini" => strip_effort_suffix(rest).0,
        _ => rest,
    };
    let mut parts: Vec<&str> = rest.split('-').filter(|p| !p.is_empty()).collect();
    match family {
        "claude" => {
            let dated = |p: &&str| p.len() == 8 && p.bytes().all(|b| b.is_ascii_digit());
            parts.retain(|p| !dated(p));
            let start = parts.iter().position(|p| is_numeric_token(p))?;
            let len = (parts[start..].iter())
                .take_while(|p| is_numeric_token(p))
                .count();
            let version = parts[start..start + len].join(".");
            parts.drain(start..start + len);
            // "claude-3-5-sonnet" puts its version first.
            let at = start.max(1);
            if parts.is_empty() {
                return None;
            }
            let mut words: Vec<String> = parts.into_iter().map(capitalize_word).collect();
            words.insert(at, version);
            Some(words.join(" "))
        }
        "gpt"
            if parts
                .first()
                .is_some_and(|p| p.starts_with(|c: char| c.is_ascii_digit())) =>
        {
            let words: Vec<String> = parts.into_iter().map(capitalize_word).collect();
            Some(format!("GPT-{}", words.join("-")))
        }
        "gemini" => {
            let element = |p: &str| !is_numeric_token(p) && !is_gemini_tier(p);
            match parts.as_slice() {
                [name] | ["4", name] if element(name) => Some(capitalize_word(name)),
                [version, name] | [name, version] if is_numeric_token(version) && element(name) => {
                    Some(format!("{} {version}", capitalize_word(name)))
                }
                _ if has_version(rest) => {
                    let words: Vec<String> = parts.into_iter().map(capitalize_word).collect();
                    Some(format!("Gemini {}", words.join(" ")))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// A raw model id as the UI shows it, without its effort: "Opus 5.5" for
/// "claude-opus-5-5"; one of an unknown family as it is.
pub fn format_model_id(id: &str) -> String {
    known_model_title(id).unwrap_or_else(|| id.trim().to_string())
}

/// A model id apart from the effort Antigravity puts in its ids: "claude-sonnet-5-5" and
/// "low" for "claude-sonnet-5-5-low". A GPT id may end in "-max" of its own.
pub fn split_model_effort(id: &str) -> (String, Option<String>) {
    let lower = id.trim().to_ascii_lowercase();
    if !lower.starts_with("gemini-") && !lower.starts_with("claude-") {
        return (id.trim().to_string(), None);
    }
    match strip_effort_suffix(&lower) {
        (base, Some(effort)) => (base.to_string(), Some(effort.to_string())),
        _ => (id.trim().to_string(), None),
    }
}

/// A raw model id with the effort Antigravity puts in it, as usage is counted by:
/// "Neon High" for "gemini-4-neon-high".
pub fn model_id_label(id: &str) -> String {
    match split_model_effort(id) {
        (base, Some(effort)) if known_model_title(&base).is_some() => {
            format!("{} {}", format_model_id(&base), effort_title(&effort))
        }
        _ => format_model_id(id),
    }
}

/// The words `text` is made of, in lowercase, dots kept: "GPT-6.1 Terra (High)" is
/// "gpt", "6.1", "terra", "high".
fn name_pieces(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric() && c != '.')
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
}

impl SeatAgent {
    /// Builds a `SeatAgent` from a house catalog model and choice.
    pub fn from_house(model: &HouseModel, choice: &HouseChoice) -> SeatAgent {
        SeatAgent {
            agent: choice.agent.clone(),
            program: Some(model.program.clone()).filter(|p| !p.is_empty()),
            model: Some(model.model.clone()).filter(|m| !m.is_empty()),
            name: Some(model.name.clone()).filter(|n| !n.is_empty()),
            effort: choice.effort.clone(),
            supplements: choice.supplements.clone(),
            speed: choice.fast_mode.then_some(InferenceSpeed::Fast),
            ..SeatAgent::default()
        }
    }

    /// Its model, the same however its harness names it: the id in lowercase, without the
    /// effort Antigravity puts in its ids ("gemini-4-neon-high" is "gemini-4-neon").
    pub fn model_key(&self) -> Option<String> {
        let model = self.model.as_deref()?.trim().to_lowercase();
        let base = match self.program.as_deref() {
            // An external program (`Program::External`) names what it plays itself.
            Some("Program") => return None,
            Some("Antigravity") => strip_effort_suffix(&model).0,
            _ => &model,
        };
        (!base.is_empty()).then(|| base.to_string())
    }

    /// The base model id with any Antigravity/Gemini effort suffix stripped for display,
    /// paired with that extracted effort if present.
    fn model_base_and_effort(&self) -> (Option<String>, Option<String>) {
        let Some(raw) = self
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return (None, None);
        };
        let lower = raw.to_ascii_lowercase();
        if self.program.as_deref() == Some("Antigravity")
            || (self.program.is_none() && lower.starts_with("gemini-"))
        {
            let (base, eff) = strip_effort_suffix(&lower);
            if let Some(e) = eff {
                return (Some(base.to_string()), Some(effort_title(e)));
            }
        }
        (Some(raw.to_string()), None)
    }

    /// The agent's reasoning effort formatted for display ("High", "XHigh"), including
    /// efforts encoded in Antigravity model ids.
    pub fn display_effort(&self) -> Option<String> {
        if let Some(e) = self
            .effort
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(effort_title(e));
        }
        self.model_base_and_effort().1
    }

    /// Its model's title, version and all: from the model's id where that says it
    /// ([`format_model_id`]), else its provider's name for it, else the id. An agent
    /// whose model isn't known goes by its account.
    pub fn model_title(&self) -> String {
        let (id, _) = self.model_base_and_effort();
        if let Some(title) = id.as_deref().and_then(known_model_title) {
            return title;
        }
        let effort = self.display_effort().map(|e| format!("({e})"));
        let name = (self.name.as_deref())
            .map(str::trim)
            .map(|n| match effort.as_deref() {
                Some(e) => n.strip_suffix(e).unwrap_or(n).trim_end(),
                None => n,
            })
            .filter(|n| !n.is_empty())
            // A name that leaves out the version its id has.
            .filter(|n| has_version(n) || !id.as_deref().is_some_and(has_version));
        match (name, id) {
            (Some(n), _) => {
                known_model_title(&n.replace(' ', "-")).unwrap_or_else(|| n.to_string())
            }
            (None, Some(id)) => id,
            (None, None) => self.agent.clone(),
        }
    }

    /// The words of `account` ("Coached", "Fast", "API") that its model, its effort and
    /// `extra_shown` don't already say.
    pub fn account_variant(&self, account: &str, extra_shown: &str) -> String {
        let title = self.model_title();
        let effort = self.display_effort().unwrap_or_default();
        let shown: Vec<String> = [
            &title,
            &effort,
            self.model.as_deref().unwrap_or_default(),
            self.name.as_deref().unwrap_or_default(),
            extra_shown,
        ]
        .into_iter()
        .flat_map(name_pieces)
        .collect();
        account
            .split_whitespace()
            .filter(|word| name_pieces(word).any(|p| !shown.contains(&p)))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Single-line canonical display name for an agent, always including its model version
    /// (when it has one), effort, and any profile qualifier: `"Opus 5.5 High"`,
    /// `"Opus 5.5 High · Coached"`, `"GPT-6.2-Astra High"`, `"Neon High"`, `"Helium High"`.
    pub fn display_name(&self, account: &str) -> String {
        let title = self.model_title();
        let effort = self.display_effort();
        let shown = match &effort {
            Some(e) => format!("{title} {e}"),
            None => title,
        };
        let variant = self.account_variant(account, "");
        if variant.is_empty() {
            shown
        } else {
            format!("{shown} · {variant}")
        }
    }
}

/// A finished game.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameRecord {
    pub game_id: String,
    /// Milliseconds since the Unix epoch.
    pub started: u64,
    pub ended: u64,
    pub source: Source,
    /// The series it was a game of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<crate::series::SeriesGame>,
    /// The match it was a game of.
    #[serde(default, rename = "match", skip_serializing_if = "Option::is_none")]
    pub match_game: Option<crate::matches::MatchGame>,
    /// It counts for its players' ratings. A voided game doesn't.
    pub rated: bool,
    /// The card pool it is in: always in one when rated.
    #[serde(
        default,
        deserialize_with = "kept_pool",
        skip_serializing_if = "Option::is_none"
    )]
    pub pool: Option<Pool>,
    /// When it was voided, in milliseconds since the Unix epoch: a rated game taken out of
    /// the record, which changes no rating and counts in no tally.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voided: Option<u64>,
    /// The view's end reason (`provinces-gone`, ...), or `resigned` / `abandoned`.
    pub reason: String,
    pub kingdom: Vec<String>,
    pub landscapes: Vec<String>,
    /// What it was set up with besides those: Platinum and Colony, Shelters, Heirlooms, ...
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<String>,
    /// The pool its kingdom featured, each card by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub featured: Option<FeaturedPool>,
    /// The Supply piles empty when it ended, by their cards' names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub emptied: Vec<String>,
    pub players: Vec<RecordPlayer>,
    /// The game's seed: the same setup and seed deal each seat the same starting cards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    /// The commit of the `dominion` build that hosted it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// `GET /api/users/{name}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub user: UserRef,
    pub rating: RatingInfo,
    pub stats: Stats,
    /// Games they played on dominion.games, which `stats` doesn't count.
    #[serde(default)]
    pub official_games: u32,
    /// The names they played those games under (the official accounts they were sent to
    /// play as), most games first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub official_names: Vec<OfficialName>,
    /// For one of the server's agents: what it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<SeatAgent>,
    /// For one of the server's agents: its current description as offered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    /// Their Wide rating over every rated game they finished in that pool, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rating_history: Vec<RatingChange>,
    /// Their ratings in the other pools they have played rated games in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pools: Vec<PoolRating>,
    /// Their latest games, newest first.
    pub recent: Vec<PastGame>,
}

/// A player's rating in a card pool.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolRating {
    pub pool: Pool,
    pub rating: RatingInfo,
    /// On their page: what every rated game in it did, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<RatingChange>,
}

/// What one rated game did to a player's Arena rating.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RatingChange {
    /// When the game ended, in milliseconds since the Unix epoch.
    pub ended: u64,
    pub before: f64,
    pub after: f64,
}

/// A name played under on dominion.games, and how many games recorded here it played.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficialName {
    pub name: String,
    pub games: u32,
}

/// `GET /api/dominion.games/{name}`: a player on dominion.games as the games recorded here
/// know them, one of the official accounts the server keeps or anyone they played.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficialPlayer {
    /// Their name on dominion.games, as their latest game here wrote it.
    pub name: String,
    /// For one of the official accounts the server keeps: its id (`/online/{id}`) and the
    /// Arena account that manages it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<KeptAccount>,
    pub games: u32,
    /// Their dominion.games level as their latest game here began.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<f64>,
    /// Levels observed at the start of each game recorded here, per player count.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recorded_levels: Vec<RecordedLevels>,
    /// Who here played as them (an official account's agents, or its owner), most games
    /// first; empty for anyone else on dominion.games.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub played_by: Vec<Sitter>,
    /// Their record against each opponent, most games together first.
    pub opponents: Vec<Matchup>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordedLevels {
    pub players: usize,
    /// Oldest first.
    pub points: Vec<RecordedLevel>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordedLevel {
    /// When the game began, in milliseconds since the Unix epoch.
    pub started: u64,
    pub level: f64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeptAccount {
    pub id: String,
    pub owner: String,
}

/// Someone here who played under an official account's name, and how they did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sitter {
    /// Their seat in the latest of those games: its account and what played it. An agent
    /// account that played under more than one model is a sitter for each.
    pub seat: PastPlayer,
    pub games: u32,
    /// Games they finished first in, ties included.
    pub wins: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Leader {
    /// The model ID that replaced this one for automatic matches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
    /// Omitted from the default standings.
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
    /// Provisional rows follow the ranked players and show no place.
    #[serde(default)]
    pub provisional: bool,
    /// One-based position in this filtered list, including provisional rows.
    pub rank: u32,
    pub user: UserRef,
    /// Over rated games only.
    pub rating: RatingInfo,
    /// For one of the server's agents: what it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<SeatAgent>,
}

/// `GET /api/leaderboard`: rated players, best first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Leaderboard {
    pub players: Vec<Leader>,
}

/// `GET /api/leaderboard/coverage`: how much of each expansion the bots and the server's
/// agents on the leaderboard play, by their Allowed cards lists and what the agents
/// exclude. A Banned list is taste, and counts for nothing here.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardCoverage {
    /// The expansions in the order they came out, then Arcana's previews and the promos.
    pub expansions: Vec<Expansion>,
    /// Those that play the most Kingdom piles first.
    pub players: Vec<PlayerCoverage>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Expansion {
    pub name: String,
    /// Whether Wide counts it. Arcana and promos are excluded.
    pub counted: bool,
    /// All it has.
    pub cards: CardCount,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardCount {
    /// Kingdom piles.
    pub piles: u32,
    pub landscapes: u32,
}

impl CardCount {
    /// Whether this much of an expansion with `all` counts towards Wide at
    /// three quarters of its Kingdom piles.
    pub fn is_enough_of(self, all: CardCount) -> bool {
        Self::covers(self.piles, all.piles)
    }

    /// The threshold shown for both piles and landscapes on the Cards board.
    pub fn covers(plays: u32, all: u32) -> bool {
        plays > 0 && 4 * u64::from(plays) >= 3 * u64::from(all)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerCoverage {
    pub user: UserRef,
    /// For one of the server's agents: what it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<SeatAgent>,
    /// What they play of each of `CardCoverage::expansions`, in its order.
    pub plays: Vec<CardCount>,
}

impl PlayerCoverage {
    /// Every Kingdom pile they play.
    pub fn piles(&self) -> u32 {
        self.plays.iter().map(|c| c.piles).sum()
    }
}

/// Set one account's visibility on the shared Arena leaderboard.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LeaderboardVisibility {
    /// Exact Arena account name, matched case-insensitively.
    pub name: String,
    pub visible: bool,
}

/// Set the cards one of the server's agents doesn't play.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct AgentCards {
    /// The agent's exact name, matched case-insensitively.
    pub agent: String,
    /// Every Kingdom pile, landscape and set it doesn't play, in place of its last list.
    /// A set's name covers all of its cards, later ones too. Empty: it plays every card.
    pub excluded: Vec<String>,
}

/// Which players a leaderboard ranks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Ranked {
    /// Registered players and guests.
    People,
    /// Bots and the server's agents.
    Machines,
    /// The server's agents.
    Agents,
    /// Players' bots.
    Bots,
}

/// `GET /api/leaderboard`'s query.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeaderboardQuery {
    /// Which card pool's leaderboard (default: Wide).
    #[serde(default)]
    pub pool: Pool,
    #[serde(default)]
    pub include_hidden: bool,
    #[serde(default)]
    pub include_superseded: bool,
    #[serde(default)]
    pub offset: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    /// Only these players, ranked among themselves; everyone otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only: Option<Ranked>,
}

/// Where a game was played.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Venue {
    Arena,
    /// dominion.games, by an official account.
    Official,
}

/// `GET /api/history`'s query: which finished games, newest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryQuery {
    /// Game highlight or Action pattern, scoped to the selected account for seat patterns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Serialized StatsQuery when following a filtered comparison.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boards: Option<String>,
    /// Games this account played.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// Games that ended before this, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<u64>,
    /// With `before`, also include games at that millisecond with a greater ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub venue: Option<Venue>,
    /// Rated games only: no voided game.
    #[serde(default, skip_serializing_if = "is_false")]
    pub rated: bool,
    /// Voided games too, which are left out otherwise.
    #[serde(default, skip_serializing_if = "is_false")]
    pub voided: bool,
    /// Games with a player, the account behind a seat or a card whose name contains this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub q: Option<String>,
    /// Games against this opponent: a `Matchup::key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vs: Option<String>,
    /// With `vs`: only games where that opponent was played by this model, a
    /// `Matchup::model`, or empty for those where it was played by none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vs_model: Option<String>,
    /// Games with a seat of this name in the game, whoever played it: a player on
    /// dominion.games.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub player: Option<String>,
}

/// `GET /api/users/{name}/opponents`' query: which of their finished games to count.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadToHeadQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub venue: Option<Venue>,
    /// Rated games only.
    #[serde(default, skip_serializing_if = "is_false")]
    pub rated: bool,
}

/// `GET /api/users/{name}/opponents`: everyone a player has played, most games together
/// first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadToHead {
    pub opponents: Vec<Matchup>,
}

/// A player's record against one opponent over the finished games both played: a win is
/// finishing ahead of them, a loss behind, a tie the same place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Matchup {
    /// The opponent: their account, else their name in the game (a seat token, a player
    /// on dominion.games). `HistoryQuery::vs` takes it.
    pub key: String,
    /// Their seat in the latest of those games: its name, account and what played it.
    pub seat: PastPlayer,
    /// For one of the server's agents, the model that played them in these games
    /// (`SeatAgent::model_key`): an agent account that played under more than one model
    /// has a matchup for each. `HistoryQuery::vs_model` takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub games: u32,
    pub wins: u32,
    pub losses: u32,
    pub ties: u32,
    /// When the latest ended, in milliseconds since the Unix epoch.
    pub last: u64,
}

/// How an Arena game's players came together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Arranged {
    Automatch,
    Table,
    /// Every seat played by its token.
    Tokens,
    /// Made with the server's agents seated (`create_game`); any other seat played by its
    /// token.
    Agents,
    /// A coached series'.
    Series,
}

/// A finished game as the history shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PastGame {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow: Option<crate::stats::GameFlow>,
    /// Published model usage, grouped by seat, role and model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub usage: Vec<crate::transcript::SeatUsage>,
    /// Its id in the history.
    pub id: String,
    pub venue: Venue,
    /// How an Arena game's players came together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arranged: Option<Arranged>,
    /// The series it was a game of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<crate::series::SeriesGame>,
    /// The match it was a game of.
    #[serde(default, rename = "match", skip_serializing_if = "Option::is_none")]
    pub match_game: Option<crate::matches::MatchGame>,
    /// dominion.games' own number for a game played there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub official_id: Option<String>,
    /// The server still hosts it: the game page at `/game/{id}` opens it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub open: bool,
    /// It isn't hosted, but its recording replays at `/game/{id}/replay`: a dominion.games
    /// game an account here recorded.
    #[serde(default, skip_serializing_if = "is_false")]
    pub replayable: bool,
    /// Milliseconds since the Unix epoch.
    pub started: u64,
    pub ended: u64,
    pub rated: bool,
    /// The card pool an Arena game is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<Pool>,
    /// When it was taken out of the rated record (`GameRecord::voided`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voided: Option<u64>,
    /// How it ended: `provinces-gone`, `resigned`, `abandoned`, ...
    pub reason: String,
    pub kingdom: Vec<String>,
    pub landscapes: Vec<String>,
    /// What it was set up with besides its Kingdom piles and landscapes: Supply piles
    /// beyond the base cards (Platinum, Colony, Potion, ...), Shelters, Heirlooms.
    /// Empty for games recorded before it was kept.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<String>,
    /// The pool an Arena game's kingdom featured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub featured: Option<FeaturedPool>,
    /// The Supply piles empty when it ended, by their cards' names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub emptied: Vec<String>,
    /// By seat.
    pub players: Vec<PastPlayer>,
    /// An Arena game's seed: the same setup and seed deal each seat the same starting
    /// cards. Absent for games recorded before it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    /// The commit of the `dominion` build that hosted or recorded it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PastPlayer {
    pub seat: u8,
    /// Its name in the game.
    pub name: String,
    /// The account here that played it, if one did: its page is `/user/{account}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub played_by: PlayedBy,
    pub vp: i32,
    /// Lower is better; ties share a rank.
    pub rank: u32,
    pub turns: u32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub resigned: bool,
    /// Its rating here before and after a rated game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating: Option<(f64, f64)>,
    /// In a dominion.games game: its dominion.games level as the game began.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<f64>,
    /// For one of the server's agents in an Arena game: what played the seat, as its
    /// runner reported it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentRun>,
    /// The model its player had attached to the seat, if they had one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// For a model's own seat: the account that held it for a time, if one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_by: Option<String>,
}

impl PastPlayer {
    /// The model that played it, for one of the server's agents (`SeatAgent::model_key`).
    pub fn model_key(&self) -> Option<String> {
        match &self.played_by {
            PlayedBy::Agent(a) => a.model_key(),
            _ => None,
        }
    }

    /// How to name this seat for display: an Arena server agent is named by its model with
    /// version and effort; a dominion.games player or non-agent seat keeps its seat name.
    pub fn display_name(&self, venue: Venue) -> String {
        match &self.played_by {
            PlayedBy::Agent(a) if venue == Venue::Arena => {
                a.display_name(self.account.as_deref().unwrap_or(&self.name))
            }
            _ => self.name.clone(),
        }
    }
}

/// What played a seat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PlayedBy {
    /// A registered player.
    Person,
    Guest,
    /// Its seat token, with no account.
    Token,
    /// A user's own bot.
    Bot {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        owner: Option<String>,
    },
    /// One of the server's agents.
    Agent(SeatAgent),
    /// Someone on dominion.games, not from here.
    Official,
}

/// `GET /api/history`: finished games, newest first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct History {
    pub games: Vec<PastGame>,
    /// Continue with `before=next` and `afterId=nextId`, including after an empty page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_id: Option<String>,
}

#[cfg(test)]
mod display_tests {
    use super::*;

    fn agent(
        account: &str,
        program: Option<&str>,
        model: Option<&str>,
        name: Option<&str>,
        effort: Option<&str>,
    ) -> SeatAgent {
        SeatAgent {
            agent: account.into(),
            program: program.map(Into::into),
            model: model.map(Into::into),
            name: name.map(Into::into),
            effort: effort.map(Into::into),
            ..Default::default()
        }
    }

    #[test]
    fn format_model_id_preserves_versions_across_families() {
        assert_eq!(format_model_id("claude-opus-5-6"), "Opus 5.6");
        assert_eq!(format_model_id("claude-opus-5-5"), "Opus 5.5");
        assert_eq!(format_model_id("claude-fable-5-2"), "Fable 5.2");
        assert_eq!(format_model_id("claude-sonnet-4-5-20250929"), "Sonnet 4.5");
        assert_eq!(format_model_id("claude-3-5-sonnet-20241022"), "Sonnet 3.5");
        assert_eq!(format_model_id("gpt-6.3-astra"), "GPT-6.3-Astra");
        assert_eq!(format_model_id("gpt-6.2-astra"), "GPT-6.2-Astra");
        assert_eq!(format_model_id("gpt-6-astra"), "GPT-6-Astra");
        assert_eq!(format_model_id("gpt-5.4"), "GPT-5.4");
        assert_eq!(format_model_id("gemini-4-neon"), "Neon");
        assert_eq!(format_model_id("gemini-4-argon-high"), "Argon");
        assert_eq!(format_model_id("gemini-4-hydrogen-high"), "Hydrogen");
        assert_eq!(format_model_id("gemini-4-carbon"), "Carbon");
        assert_eq!(format_model_id("gemini-helium"), "Helium");
        assert_eq!(format_model_id("gemini-helium-high"), "Helium");
        assert_eq!(format_model_id("gemini-5-neon-high"), "Neon 5");
        assert_eq!(format_model_id("gemini-helium-2-high"), "Helium 2");
        assert_eq!(format_model_id("gemini-2.5-pro-high"), "Gemini 2.5 Pro");
        assert_eq!(
            format_model_id("claude-opus-4-6-thinking"),
            "Opus 4.6 Thinking"
        );
        assert_eq!(format_model_id("claude-opus-5-5[1m]"), "Opus 5.5");
        for unknown in ["o3", "opus", "gpt-oss-120b", "gemini-pro-orchestrator"] {
            assert_eq!(format_model_id(unknown), unknown);
        }
        assert_eq!(model_id_label("gemini-4-neon-high"), "Neon High");
        assert_eq!(model_id_label("claude-sonnet-5-5-low"), "Sonnet 5.5 Low");
        assert_eq!(model_id_label("gpt-6.2-sol"), "GPT-6.2-Sol");
    }

    #[test]
    fn a_model_has_one_title_whatever_its_provider_calls_it() {
        for name in [None, Some("GPT-6.1 Terra"), Some("Terra")] {
            let terra = agent(
                "GPT-6.1 Terra Low",
                Some("OpenAI"),
                Some("gpt-6.1-terra"),
                name,
                Some("low"),
            );
            assert_eq!(terra.display_name("GPT-6.1 Terra Low"), "GPT-6.1-Terra Low");
        }
        let oss = agent(
            "GPT-OSS 120B Medium",
            Some("Antigravity"),
            Some("gpt-oss-120b-medium"),
            Some("GPT-OSS 120B (Medium)"),
            None,
        );
        assert_eq!(
            oss.display_name("GPT-OSS 120B Medium"),
            "GPT-OSS 120B Medium"
        );
    }

    #[test]
    fn display_name_always_includes_model_version_and_qualifiers() {
        let astra = agent(
            "Astra High",
            Some("OpenAI"),
            Some("gpt-6.2-astra"),
            Some("GPT-6.2-Astra"),
            Some("high"),
        );
        assert_eq!(astra.display_name("Astra High"), "GPT-6.2-Astra High");

        let astra_fast = agent(
            "Astra High Fast",
            Some("OpenAI"),
            Some("gpt-6.2-astra"),
            Some("GPT-6.2-Astra"),
            Some("high"),
        );
        assert_eq!(
            astra_fast.display_name("Astra High Fast"),
            "GPT-6.2-Astra High · Fast"
        );

        let astra_old = agent(
            "Astra High",
            Some("OpenAI"),
            Some("gpt-6-astra"),
            None,
            Some("high"),
        );
        assert_eq!(astra_old.display_name("Astra High"), "GPT-6-Astra High");

        let opus = agent(
            "Opus High",
            Some("Claude Code"),
            Some("claude-opus-5-5"),
            Some("Opus 5.5"),
            Some("high"),
        );
        assert_eq!(opus.display_name("Opus High"), "Opus 5.5 High");

        let opus_versionless_name = agent(
            "Opus High",
            Some("Claude Code"),
            Some("claude-opus-5-5"),
            Some("Opus"),
            Some("high"),
        );
        assert_eq!(
            opus_versionless_name.display_name("Opus High"),
            "Opus 5.5 High"
        );

        let opus_coached = agent(
            "Opus Coached High",
            Some("Claude Code"),
            Some("claude-opus-5-5"),
            Some("Opus 5.5"),
            Some("high"),
        );
        assert_eq!(
            opus_coached.display_name("Opus Coached High"),
            "Opus 5.5 High · Coached"
        );

        let opus_api = agent(
            "Opus API High",
            Some("Claude API"),
            Some("claude-opus-5-5"),
            Some("claude-opus-5-5"),
            Some("high"),
        );
        assert_eq!(
            opus_api.display_name("Opus API High"),
            "Opus 5.5 High · API"
        );

        let helium = agent(
            "Gemini Helium High",
            Some("Antigravity"),
            Some("gemini-helium-high"),
            Some("Gemini Helium"),
            None,
        );
        assert_eq!(helium.display_name("Gemini Helium High"), "Helium High");

        let neon = agent(
            "Neon High",
            Some("Antigravity"),
            Some("gemini-4-neon-high"),
            Some("Gemini Neon"),
            None,
        );
        assert_eq!(neon.display_name("Neon High"), "Neon High");

        let neon_low = agent(
            "Gemini 4 Neon Low",
            Some("Antigravity"),
            Some("gemini-4-neon"),
            Some("Gemini 4 Neon"),
            Some("low"),
        );
        assert_eq!(neon_low.display_name("Gemini 4 Neon Low"), "Neon Low");

        let argon_raw = agent(
            "Argon High",
            Some("Antigravity"),
            Some("gemini-4-argon-high"),
            Some("gemini-4-argon-high"),
            None,
        );
        assert_eq!(argon_raw.display_name("Argon High"), "Argon High");

        let argon_parens = agent(
            "Gemini 4 Argon (High)",
            Some("Antigravity"),
            Some("gemini-4-argon-high"),
            Some("Gemini 4 Argon (High)"),
            None,
        );
        assert_eq!(
            argon_parens.display_name("Gemini 4 Argon (High)"),
            "Argon High"
        );

        let codex = agent(
            "GPT-6.2-Sol High Codex",
            Some("Codex"),
            Some("gpt-6.2-sol"),
            Some("GPT-6.2-Sol"),
            Some("high"),
        );
        assert_eq!(
            codex.display_name("GPT-6.2-Sol High Codex"),
            "GPT-6.2-Sol High · Codex"
        );

        let orchestrator = agent(
            "Orchestrator",
            Some("Antigravity"),
            Some("gemini-pro-orchestrator"),
            Some("Orchestrator (Argon)"),
            None,
        );
        assert_eq!(
            orchestrator.display_name("Orchestrator"),
            "Orchestrator (Argon)"
        );

        let tactician = agent(
            "Tactician Search",
            Some("Program"),
            Some("tactician/all_ppo_v2/iter_0130"),
            Some("Tactician (all_ppo_v2 · iter 130)"),
            None,
        );
        assert_eq!(
            tactician.display_name("Tactician Search"),
            "Tactician (all_ppo_v2 · iter 130) · Search"
        );
    }
}
