use super::zones::{PZone, ZoneSlot};
use dominion_engine::{
    CardId, Game, Knowledge, KnowledgeGroup, PlacedCards, PlacedPlayer, PlayerId,
};

fn slot_card_id(placed: &PlacedPlayer, pz: PZone, idx: usize) -> Option<CardId> {
    match pz {
        PZone::Deck => placed.deck.get(idx).copied(),
        PZone::Hand => placed.hand.get(idx).copied(),
        PZone::Discard => placed.discard.get(idx).copied(),
        PZone::InPlay => placed.in_play.get(idx).copied(),
        PZone::SetAside => placed.set_aside.get(idx).copied(),
        PZone::Mat(m) => placed.mats.get(&m).and_then(|v| v.get(idx).copied()),
    }
}

pub(super) fn build_knowledge(
    game: &Game,
    placed: &PlacedCards,
    searcher: PlayerId,
    viewer_groups: &[(Vec<ZoneSlot>, bool)],
) -> Knowledge {
    let n = game.num_players();
    let mut per_player: Vec<Vec<KnowledgeGroup>> = vec![Vec::new(); n];

    // Searcher's knowledge comes directly from the solved single- and cross-player uncertain groups.
    for (slots, known) in viewer_groups {
        let cards: Vec<CardId> = slots
            .iter()
            .filter_map(|&(p_idx, pz, idx)| slot_card_id(&placed.players[p_idx], pz, idx))
            .collect();
        if cards.len() > 1 || !known {
            per_player[searcher.index()].push(KnowledgeGroup {
                cards,
                known: *known,
            });
        }
    }

    // Opponents' knowledge: each opponent knows their own hand/discard/mats and their own
    // deck's multiset (not order), and sees every other player's hand + deck as one mixed
    // group (so opponents don't peek at the searcher's hand during simulations).
    for (opp, groups) in per_player.iter_mut().enumerate().take(n) {
        if opp == searcher.index() {
            continue;
        }
        let own = &placed.players[opp];
        if own.deck.len() > 1 {
            groups.push(KnowledgeGroup {
                cards: own.deck.clone(),
                known: true,
            });
        }
        for (other, op) in placed.players.iter().enumerate().take(n) {
            if other == opp {
                continue;
            }
            let mut hidden = Vec::with_capacity(op.hand.len() + op.deck.len());
            hidden.extend_from_slice(&op.hand);
            hidden.extend_from_slice(&op.deck);
            if hidden.len() > 1 {
                groups.push(KnowledgeGroup {
                    cards: hidden,
                    known: true,
                });
            }
        }
    }

    // Shuffled piles (Knights, Ruins, Loot): cards beneath the visible top card are mixed to everyone.
    for &(pid, known_pool) in &placed.shuffled_piles {
        if let Some(ids) = placed.piles.get(&pid)
            && ids.len() > 1
        {
            let under = ids[..ids.len() - 1].to_vec();
            for groups in &mut per_player {
                groups.push(KnowledgeGroup {
                    cards: under.clone(),
                    known: known_pool,
                });
            }
        }
    }

    Knowledge::from_groups(game, &per_player)
}
