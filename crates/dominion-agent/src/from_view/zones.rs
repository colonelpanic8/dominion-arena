use super::{FromViewError, expand_counts, parse_counts, parse_mat, subtract_counts, total_counts};
use dominion_engine::{Card, Mat, PlayerZones};
use dominion_protocol::view::{AgentView, PlayerView, SharedUncertain, Uncertain, ZoneView};
use rand::Rng;
use rand::seq::SliceRandom;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum PZone {
    Deck,
    Hand,
    Discard,
    InPlay,
    SetAside,
    Mat(Mat),
}

impl PZone {
    fn from_name(name: &str) -> Option<PZone> {
        match name {
            "deck" => Some(PZone::Deck),
            "hand" => Some(PZone::Hand),
            "discard" => Some(PZone::Discard),
            "inPlay" => Some(PZone::InPlay),
            "setAside" => Some(PZone::SetAside),
            other => parse_mat(other).map(PZone::Mat),
        }
    }
}

/// One player's zone in the unified multi-player zone graph.
pub(super) type GlobalZone = (usize, PZone);

/// One slot in a sampled player's zone, for building viewer `KnowledgeGroup`s.
pub(super) type ZoneSlot = (usize, PZone, usize);

#[derive(Clone, Debug)]
struct ZoneSummary {
    count: u32,
    known: BTreeMap<Card, u32>,
    unknown: u32,
}

#[derive(Clone, Debug)]
struct ExactGroupPlan {
    pool: Vec<Card>,
    parts: Vec<(GlobalZone, usize)>,
}

#[derive(Clone, Debug)]
struct ExactComponentPlan {
    fixed_per_zone: BTreeMap<GlobalZone, Vec<Card>>,
    groups: Vec<ExactGroupPlan>,
}

#[derive(Clone, Debug)]
struct FallbackComponentPlan {
    fixed_per_zone: BTreeMap<GlobalZone, Vec<Card>>,
    unknown_per_zone: BTreeMap<GlobalZone, usize>,
    pool: Vec<Card>,
    pool_known: bool,
}

#[derive(Clone, Debug)]
enum ComponentPlan {
    Exact(ExactComponentPlan),
    Fallback(FallbackComponentPlan),
}

/// Pre-solved zone sampling plan across all players (handling both per-player `uncertain`
/// and cross-player `view.uncertain` / `SharedUncertain` uniformly).
#[derive(Clone, Debug)]
pub(super) struct ZonePlan {
    num_players: usize,
    viewer: usize,
    viewer_deck_order_known: bool,
    components: Vec<ComponentPlan>,
}

impl ZonePlan {
    pub(super) fn from_view(
        view: &AgentView,
        players: &[&PlayerView],
        viewer: usize,
        fallback_card: Card,
    ) -> Result<ZonePlan, FromViewError> {
        let n = players.len();
        let mut summaries: BTreeMap<GlobalZone, ZoneSummary> = BTreeMap::new();

        for (p_idx, pv) in players.iter().enumerate() {
            if pv.other_zones.get("looking").is_some_and(|z| z.count > 0) {
                return Err(FromViewError::Unsupported(
                    "cards currently being looked at".into(),
                ));
            }
            let mut insert_zone = |pz: PZone, zv: &ZoneView| -> Result<(), FromViewError> {
                let known = parse_counts(&zv.known)?;
                if total_counts(&known) + zv.unknown != zv.count {
                    return Err(FromViewError::Inconsistent(format!(
                        "zone {pz:?} count {} != known {} + unknown {}",
                        zv.count,
                        total_counts(&known),
                        zv.unknown
                    )));
                }
                summaries.insert(
                    (p_idx, pz),
                    ZoneSummary {
                        count: zv.count,
                        known,
                        unknown: zv.unknown,
                    },
                );
                Ok(())
            };

            insert_zone(PZone::Hand, &pv.hand)?;
            insert_zone(PZone::InPlay, &pv.in_play)?;
            insert_zone(PZone::Discard, &pv.discard)?;
            for (name, zv) in &pv.other_zones {
                if zv.count == 0 {
                    continue;
                }
                let pz = PZone::from_name(name)
                    .ok_or_else(|| FromViewError::Unsupported(format!("unknown zone {name}")))?;
                insert_zone(pz, zv)?;
            }
            let deck_known = parse_counts(&pv.deck.known)?;
            if total_counts(&deck_known) + pv.deck.unknown != pv.deck.count {
                return Err(FromViewError::Inconsistent(format!(
                    "deck count {} != known {} + unknown {}",
                    pv.deck.count,
                    total_counts(&deck_known),
                    pv.deck.unknown
                )));
            }
            summaries.insert(
                (p_idx, PZone::Deck),
                ZoneSummary {
                    count: pv.deck.count,
                    known: deck_known,
                    unknown: pv.deck.unknown,
                },
            );
        }

        // Collect cross-player `SharedUncertain` groups (ignoring pile-only shared groups;
        // rejecting mixed player + non-player shared groups as unsupported).
        let mut shared_player_groups: Vec<(&SharedUncertain, Vec<usize>)> = Vec::new();
        for u in &view.uncertain {
            let has_player = u.zones.iter().any(|zr| zr.player.is_some());
            if !has_player {
                continue;
            }
            if u.zones.iter().any(|zr| zr.player.is_none()) {
                return Err(FromViewError::Unsupported(
                    "shared uncertain cards spanning player and non-player zones".into(),
                ));
            }
            let mut touched = Vec::new();
            for zr in &u.zones {
                let p = zr.player.unwrap() as usize;
                if p >= n {
                    return Err(FromViewError::Inconsistent(format!(
                        "shared uncertain references invalid seat {p}"
                    )));
                }
                if !touched.contains(&p) {
                    touched.push(p);
                }
            }
            shared_player_groups.push((u, touched));
        }

        // Partition players into connected components linked by cross-player `SharedUncertain`s.
        let mut parent: Vec<usize> = (0..n).collect();
        fn find(parent: &mut [usize], mut x: usize) -> usize {
            while parent[x] != x {
                parent[x] = parent[parent[x]];
                x = parent[x];
            }
            x
        }
        for (_, touched) in &shared_player_groups {
            if let Some(&first) = touched.first() {
                for &other in &touched[1..] {
                    let a = find(&mut parent, first);
                    let b = find(&mut parent, other);
                    if a != b {
                        parent[b] = a;
                    }
                }
            }
        }
        let mut comp_players: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for p in 0..n {
            comp_players
                .entry(find(&mut parent, p))
                .or_default()
                .push(p);
        }

        let mut components = Vec::with_capacity(comp_players.len());
        for ps in comp_players.into_values() {
            let shared_for_comp: Vec<&SharedUncertain> = shared_player_groups
                .iter()
                .filter(|(_, touched)| touched.iter().any(|p| ps.contains(p)))
                .map(|(u, _)| *u)
                .collect();

            if let Some(exact) =
                try_plan_exact_component(&ps, players, &shared_for_comp, &summaries)?
            {
                components.push(ComponentPlan::Exact(exact));
            } else {
                let fallback = plan_fallback_component(
                    &ps,
                    players,
                    &shared_for_comp,
                    &summaries,
                    fallback_card,
                )?;
                components.push(ComponentPlan::Fallback(fallback));
            }
        }

        Ok(ZonePlan {
            num_players: n,
            viewer,
            viewer_deck_order_known: players[viewer].deck.order_known,
            components,
        })
    }

    /// Samples concrete [`PlayerZones`] for all players and the viewer's indistinguishable
    /// [`ZoneSlot`] groups.
    pub(super) fn sample(
        &self,
        rng: &mut impl Rng,
    ) -> (Vec<PlayerZones>, Vec<(Vec<ZoneSlot>, bool)>) {
        let mut zone_cards: BTreeMap<GlobalZone, Vec<Card>> = BTreeMap::new();
        let mut viewer_groups: Vec<(Vec<ZoneSlot>, bool)> = Vec::new();

        for comp in &self.components {
            match comp {
                ComponentPlan::Exact(exact) => {
                    sample_exact_component(
                        exact,
                        self.viewer,
                        self.viewer_deck_order_known,
                        &mut zone_cards,
                        &mut viewer_groups,
                        rng,
                    );
                }
                ComponentPlan::Fallback(fb) => {
                    sample_fallback_component(
                        fb,
                        self.viewer,
                        self.viewer_deck_order_known,
                        &mut zone_cards,
                        &mut viewer_groups,
                        rng,
                    );
                }
            }
        }

        let mut players = vec![PlayerZones::default(); self.num_players];
        for ((p_idx, pz), cards) in zone_cards {
            let out = &mut players[p_idx];
            match pz {
                PZone::Deck => out.deck = cards,
                PZone::Hand => out.hand = cards,
                PZone::Discard => out.discard = cards,
                PZone::InPlay => out.in_play = cards,
                PZone::SetAside => out.set_aside = cards,
                PZone::Mat(m) => {
                    out.mats.insert(m, cards);
                }
            }
        }

        (players, viewer_groups)
    }
}

fn sample_exact_component(
    exact: &ExactComponentPlan,
    viewer: usize,
    viewer_deck_order_known: bool,
    zone_cards: &mut BTreeMap<GlobalZone, Vec<Card>>,
    viewer_groups: &mut Vec<(Vec<ZoneSlot>, bool)>,
    rng: &mut impl Rng,
) {
    let mut dealt_per_zone: BTreeMap<GlobalZone, Vec<(usize, Card)>> = BTreeMap::new();
    for (gid, grp) in exact.groups.iter().enumerate() {
        let mut pool = grp.pool.clone();
        pool.shuffle(rng);
        let mut cursor = 0usize;
        for &(gz, count) in &grp.parts {
            let slice = &pool[cursor..cursor + count];
            cursor += count;
            dealt_per_zone
                .entry(gz)
                .or_default()
                .extend(slice.iter().copied().map(|c| (gid, c)));
        }
    }

    let mut group_slots: Vec<Vec<ZoneSlot>> = vec![Vec::new(); exact.groups.len()];
    for (&gz, fixed) in &exact.fixed_per_zone {
        let (p_idx, pz) = gz;
        let dealt = dealt_per_zone.remove(&gz).unwrap_or_default();
        let is_viewer = p_idx == viewer;
        match pz {
            PZone::Deck => {
                let had_dealt = !dealt.is_empty();
                let mut tagged: Vec<(Card, Option<usize>)> = fixed
                    .iter()
                    .copied()
                    .map(|c| (c, None))
                    .chain(dealt.into_iter().map(|(gid, c)| (c, Some(gid))))
                    .collect();
                if !(is_viewer && viewer_deck_order_known) {
                    tagged.shuffle(rng);
                }
                let mut cards = Vec::with_capacity(tagged.len());
                for (idx, (c, gid)) in tagged.into_iter().enumerate() {
                    cards.push(c);
                    if let Some(gid) = gid {
                        group_slots[gid].push((p_idx, pz, idx));
                    }
                }
                if is_viewer && !had_dealt && !viewer_deck_order_known && cards.len() > 1 {
                    let all: Vec<ZoneSlot> = (0..cards.len()).map(|i| (p_idx, pz, i)).collect();
                    viewer_groups.push((all, true));
                }
                zone_cards.insert(gz, cards);
            }
            PZone::Discard => {
                let mut cards = Vec::with_capacity(fixed.len() + dealt.len());
                for (gid, c) in dealt {
                    group_slots[gid].push((p_idx, pz, cards.len()));
                    cards.push(c);
                }
                cards.extend_from_slice(fixed);
                zone_cards.insert(gz, cards);
            }
            _ => {
                let mut cards = Vec::with_capacity(fixed.len() + dealt.len());
                cards.extend_from_slice(fixed);
                for (gid, c) in dealt {
                    group_slots[gid].push((p_idx, pz, cards.len()));
                    cards.push(c);
                }
                zone_cards.insert(gz, cards);
            }
        }
    }

    for slots in group_slots {
        if !slots.is_empty() {
            viewer_groups.push((slots, true));
        }
    }
}

fn sample_fallback_component(
    fb: &FallbackComponentPlan,
    viewer: usize,
    viewer_deck_order_known: bool,
    zone_cards: &mut BTreeMap<GlobalZone, Vec<Card>>,
    viewer_groups: &mut Vec<(Vec<ZoneSlot>, bool)>,
    rng: &mut impl Rng,
) {
    let mut pool = fb.pool.clone();
    pool.shuffle(rng);
    let mut cursor = 0usize;
    let mut unknown_slots: Vec<ZoneSlot> = Vec::new();

    for (&gz, fixed) in &fb.fixed_per_zone {
        let (p_idx, pz) = gz;
        let unk_count = fb.unknown_per_zone.get(&gz).copied().unwrap_or(0);
        let drawn = &pool[cursor..cursor + unk_count];
        cursor += unk_count;
        let is_viewer = p_idx == viewer;

        match pz {
            PZone::Deck => {
                let mut tagged: Vec<(Card, bool)> = fixed
                    .iter()
                    .copied()
                    .map(|c| (c, false))
                    .chain(drawn.iter().copied().map(|c| (c, true)))
                    .collect();
                if !(is_viewer && viewer_deck_order_known) {
                    tagged.shuffle(rng);
                }
                let mut cards = Vec::with_capacity(tagged.len());
                for (idx, (c, is_unk)) in tagged.into_iter().enumerate() {
                    cards.push(c);
                    if is_unk {
                        unknown_slots.push((p_idx, pz, idx));
                    }
                }
                if is_viewer && unk_count == 0 && !viewer_deck_order_known && cards.len() > 1 {
                    let all: Vec<ZoneSlot> = (0..cards.len()).map(|i| (p_idx, pz, i)).collect();
                    viewer_groups.push((all, true));
                }
                zone_cards.insert(gz, cards);
            }
            PZone::Discard => {
                let mut cards = Vec::with_capacity(fixed.len() + drawn.len());
                for &c in drawn {
                    unknown_slots.push((p_idx, pz, cards.len()));
                    cards.push(c);
                }
                cards.extend_from_slice(fixed);
                zone_cards.insert(gz, cards);
            }
            _ => {
                let mut cards = Vec::with_capacity(fixed.len() + drawn.len());
                cards.extend_from_slice(fixed);
                for &c in drawn {
                    unknown_slots.push((p_idx, pz, cards.len()));
                    cards.push(c);
                }
                zone_cards.insert(gz, cards);
            }
        }
    }

    if !unknown_slots.is_empty() {
        viewer_groups.push((unknown_slots, fb.pool_known));
    }
}

/// Computes the pigeonhole guaranteed counts in a zone holding `n` cards out of a group
/// of `total` cards with multiset `candidates`.
fn pigeonhole(candidates: &BTreeMap<Card, u32>, total: u32, n: u32) -> (BTreeMap<Card, u32>, u32) {
    let mut guaranteed = BTreeMap::new();
    let mut sum = 0u32;
    let elsewhere = total.saturating_sub(n);
    for (&card, &k) in candidates {
        let at_least = k.saturating_sub(elsewhere);
        if at_least > 0 {
            guaranteed.insert(card, at_least);
            sum += at_least;
        }
    }
    (guaranteed, sum)
}

struct ZonePart {
    zone: GlobalZone,
    count: u32,
    pigeonhole: BTreeMap<Card, u32>,
}

struct ZoneCandidates {
    zone: GlobalZone,
    options: Vec<(u32, BTreeMap<Card, u32>)>,
}

struct SolvedUncertain {
    candidates: BTreeMap<Card, u32>,
    parts: Vec<ZonePart>,
}

fn solve_player_uncertain(
    p_idx: usize,
    u: &Uncertain,
    candidates: &BTreeMap<Card, u32>,
    summaries: &BTreeMap<GlobalZone, ZoneSummary>,
) -> Option<Vec<ZonePart>> {
    if u.outside != 0 || u.unknown != 0 || total_counts(candidates) != u.count {
        return None;
    }
    let mut per_zone_options: Vec<ZoneCandidates> = Vec::new();
    for zname in &u.zones {
        let pz = PZone::from_name(zname)?;
        let gz = (p_idx, pz);
        let zs = summaries.get(&gz)?;
        let mut options = Vec::new();
        for n in 1..=zs.count.min(u.count) {
            let (pig, pig_sum) = pigeonhole(candidates, u.count, n);
            if n.saturating_sub(pig_sum) == zs.unknown && subtract_counts(&zs.known, &pig).is_some()
            {
                options.push((n, pig));
            }
        }
        if options.is_empty() {
            return None;
        }
        per_zone_options.push(ZoneCandidates { zone: gz, options });
    }

    fn search(
        idx: usize,
        remaining: u32,
        opts: &[ZoneCandidates],
        chosen: &mut Vec<ZonePart>,
    ) -> bool {
        if idx == opts.len() {
            return remaining == 0;
        }
        let zc = &opts[idx];
        for (n, pig) in &zc.options {
            if *n <= remaining {
                chosen.push(ZonePart {
                    zone: zc.zone,
                    count: *n,
                    pigeonhole: pig.clone(),
                });
                if search(idx + 1, remaining - *n, opts, chosen) {
                    return true;
                }
                chosen.pop();
            }
        }
        false
    }

    let mut chosen = Vec::with_capacity(per_zone_options.len());
    if search(0, u.count, &per_zone_options, &mut chosen) {
        Some(chosen)
    } else {
        None
    }
}

fn solve_shared_uncertain(
    u: &SharedUncertain,
    candidates: &BTreeMap<Card, u32>,
    summaries: &BTreeMap<GlobalZone, ZoneSummary>,
) -> Option<Vec<ZonePart>> {
    if u.unknown != 0 || total_counts(candidates) != u.count {
        return None;
    }
    let mut by_zone: BTreeMap<GlobalZone, u32> = BTreeMap::new();
    for zr in &u.zones {
        let p_idx = zr.player? as usize;
        let pz = PZone::from_name(&zr.zone)?;
        *by_zone.entry((p_idx, pz)).or_default() += zr.count;
    }
    if by_zone.values().copied().sum::<u32>() != u.count {
        return None;
    }
    let mut parts = Vec::with_capacity(by_zone.len());
    for (gz, n) in by_zone {
        let zs = summaries.get(&gz)?;
        if n == 0 || n > zs.count {
            return None;
        }
        let (pig, pig_sum) = pigeonhole(candidates, u.count, n);
        if n.saturating_sub(pig_sum) != zs.unknown || subtract_counts(&zs.known, &pig).is_none() {
            return None;
        }
        parts.push(ZonePart {
            zone: gz,
            count: n,
            pigeonhole: pig,
        });
    }
    Some(parts)
}

fn try_plan_exact_component(
    comp: &[usize],
    players: &[&PlayerView],
    shared: &[&SharedUncertain],
    summaries: &BTreeMap<GlobalZone, ZoneSummary>,
) -> Result<Option<ExactComponentPlan>, FromViewError> {
    let has_shared = !shared.is_empty();
    for &p_idx in comp {
        let pv = players[p_idx];
        if !pv.unlocated.is_empty() || (!has_shared && pv.owned.unknown > 0) {
            return Ok(None);
        }
    }

    let mut covered: BTreeSet<GlobalZone> = BTreeSet::new();
    let mut solved: Vec<SolvedUncertain> = Vec::new();

    for u in shared {
        let candidates = parse_counts(&u.candidates)?;
        let Some(parts) = solve_shared_uncertain(u, &candidates, summaries) else {
            return Ok(None);
        };
        for part in &parts {
            if !covered.insert(part.zone) {
                return Ok(None);
            }
        }
        solved.push(SolvedUncertain { candidates, parts });
    }

    for &p_idx in comp {
        for u in &players[p_idx].uncertain {
            let candidates = parse_counts(&u.candidates)?;
            let Some(parts) = solve_player_uncertain(p_idx, u, &candidates, summaries) else {
                return Ok(None);
            };
            for part in &parts {
                if !covered.insert(part.zone) {
                    return Ok(None);
                }
            }
            solved.push(SolvedUncertain { candidates, parts });
        }
    }

    let comp_zones: Vec<(GlobalZone, &ZoneSummary)> = summaries
        .iter()
        .filter(|((p_idx, _), _)| comp.contains(p_idx))
        .map(|(&gz, zs)| (gz, zs))
        .collect();

    for &(gz, zs) in &comp_zones {
        if zs.unknown > 0 && !covered.contains(&gz) {
            return Ok(None);
        }
    }

    let mut fixed_counts: BTreeMap<GlobalZone, BTreeMap<Card, u32>> = comp_zones
        .iter()
        .map(|&(gz, zs)| (gz, zs.known.clone()))
        .collect();
    let mut dealt_count: BTreeMap<GlobalZone, u32> = BTreeMap::new();
    let mut groups = Vec::with_capacity(solved.len());

    for su in solved {
        let mut parts = Vec::with_capacity(su.parts.len());
        for part in su.parts {
            let Some(rem) = subtract_counts(&fixed_counts[&part.zone], &part.pigeonhole) else {
                return Ok(None);
            };
            fixed_counts.insert(part.zone, rem);
            *dealt_count.entry(part.zone).or_default() += part.count;
            parts.push((part.zone, part.count as usize));
        }
        groups.push(ExactGroupPlan {
            pool: expand_counts(&su.candidates),
            parts,
        });
    }

    for &(gz, zs) in &comp_zones {
        let fcount = total_counts(&fixed_counts[&gz]);
        let dcount = dealt_count.get(&gz).copied().unwrap_or(0);
        if fcount + dcount != zs.count {
            return Ok(None);
        }
        // A non-empty discard pile must have a fixed known card on top so `observe` doesn't
        // leak a random card from an uncertain group.
        if gz.1 == PZone::Discard && zs.count > 0 && fcount == 0 {
            return Ok(None);
        }
    }

    let fixed_per_zone = fixed_counts
        .into_iter()
        .map(|(gz, counts)| (gz, expand_counts(&counts)))
        .collect();

    Ok(Some(ExactComponentPlan {
        fixed_per_zone,
        groups,
    }))
}

fn plan_fallback_component(
    comp: &[usize],
    players: &[&PlayerView],
    shared: &[&SharedUncertain],
    summaries: &BTreeMap<GlobalZone, ZoneSummary>,
    fallback_card: Card,
) -> Result<FallbackComponentPlan, FromViewError> {
    let mut total_known: BTreeMap<Card, u32> = BTreeMap::new();
    let mut total_owned_unknown = 0u32;
    for &p_idx in comp {
        let pv = players[p_idx];
        for (c, n) in parse_counts(&pv.owned.known)? {
            *total_known.entry(c).or_default() += n;
        }
        total_owned_unknown += pv.owned.unknown;
    }

    let mut shared_named_total = 0u32;
    for u in shared {
        for (c, n) in parse_counts(&u.candidates)? {
            *total_known.entry(c).or_default() += n;
            shared_named_total += n;
        }
    }

    let comp_zones: Vec<(GlobalZone, &ZoneSummary)> = summaries
        .iter()
        .filter(|((p_idx, _), _)| comp.contains(p_idx))
        .map(|(&gz, zs)| (gz, zs))
        .collect();

    let mut sum_zone_known: BTreeMap<Card, u32> = BTreeMap::new();
    let mut total_unknown_slots = 0u32;
    let mut fixed_per_zone = BTreeMap::new();
    let mut unknown_per_zone = BTreeMap::new();
    for &(gz, zs) in &comp_zones {
        for (&c, &n) in &zs.known {
            *sum_zone_known.entry(c).or_default() += n;
        }
        total_unknown_slots += zs.unknown;
        fixed_per_zone.insert(gz, expand_counts(&zs.known));
        unknown_per_zone.insert(gz, zs.unknown as usize);
    }

    let remaining = subtract_counts(&total_known, &sum_zone_known).ok_or_else(|| {
        FromViewError::Inconsistent("zone known cards exceed owned and shared candidates".into())
    })?;
    let mut pool = expand_counts(&remaining);
    if pool.len() as u32 > total_unknown_slots {
        return Err(FromViewError::Unsupported(
            "overlapping shared uncertain groups exceed unknown slots".into(),
        ));
    }
    let truly_unknown = total_unknown_slots - pool.len() as u32;
    if shared.is_empty() && truly_unknown != total_owned_unknown {
        return Err(FromViewError::Inconsistent(format!(
            "unknown slots ({total_unknown_slots}) != remaining owned ({} + {})",
            pool.len(),
            total_owned_unknown
        )));
    }
    if !shared.is_empty() && shared_named_total > total_owned_unknown {
        return Err(FromViewError::Unsupported(
            "overlapping shared uncertain groups".into(),
        ));
    }
    for _ in 0..truly_unknown {
        pool.push(fallback_card);
    }

    Ok(FallbackComponentPlan {
        fixed_per_zone,
        unknown_per_zone,
        pool,
        pool_known: truly_unknown == 0,
    })
}
