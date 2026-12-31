//! Fixed ordinals for eligible placements, followed by reusable drop slots.
//! The content digest binds the placement order and all local model indices.
use super::*;
use crate::{props::{self, PickupHudState, SimPickup}, WeaponSlot};
use halo_net::play::{InventorySlot, Player, pickups::{Availability, Drop, PickupView, Pickups, DROPS, MAP_ITEMS}};
use pack_format::prop_pack::*;

const SLOTS: usize = MAP_ITEMS + DROPS;

#[derive(Default, Clone, Copy)]
struct Spawn {
    placement: u16,
    subtype: u8,
    period: u16,
    loaded: u16,
    reserve: u16,
}

impl Spawn {
    fn reset(self, pk: &mut SimPickup) {
        pk.active = true;
        pk.respawn_ticks = 0;
        pk.pos = pk.spawn_pos;
        pk.ammo_loaded = self.loaded;
        pk.ammo_reserve = self.reserve;
    }
}

pub(super) struct Items {
    len: usize,
    records: [Spawn; MAP_ITEMS],
    models: [u16; 8],
    recycle: usize,
}

// Earlier packs omitted the scenario period and folded several unrelated
// paths into fallback subtypes. Audited against supplied Xbox maps.
fn placement(p: &PackPropPlacement, hdr: &PropPackHeader, map: u8) -> Option<(u8, u16)> {
    if p.flags & PROP_FLAG_NOT_PLACED_AUTO != 0 || p.bsp_mask & 1 == 0 { return None; }
    let big_map = matches!(
        map,
        pack_format::campaign::BLOOD_GULCH_MISSION_ID | pack_format::campaign::SIDEWINDER_MISSION_ID
    );
    let mut sub = p.subtype;
    let seconds = match (p.kind, sub) {
        (PROP_KIND_WEAPON, WEAP_SUB_AR) if p.model_index != hdr.pickup_model_idx[0] => return None,
        (PROP_KIND_EQUIPMENT, EQIP_SUB_AR_AMMO) if p.model_index != hdr.pickup_model_idx[7] => return None,
        (PROP_KIND_EQUIPMENT, EQIP_SUB_FRAG_GRENADE) if p.model_index != hdr.pickup_model_idx[6] => {
            sub = EQIP_SUB_PLASMA_GRENADE;
            180
        }
        (PROP_KIND_EQUIPMENT, EQIP_SUB_OVERSHIELD | EQIP_SUB_ACTIVE_CAMO) => 60,
        (PROP_KIND_WEAPON, WEAP_SUB_SNIPER) if big_map => 120,
        (PROP_KIND_WEAPON, WEAP_SUB_ROCKET) => if big_map { 90 } else { 120 },
        (PROP_KIND_WEAPON, 0..=WEAP_SUB_SHOTGUN)
        | (PROP_KIND_EQUIPMENT, 0..=EQIP_SUB_ACTIVE_CAMO) => 30,
        _ => return None,
    };
    let period = if p.flags & PROP_FLAG_NETGAME_PERIOD != 0 { p.transition_ticks } else { seconds * 30 };
    Some((sub, period))
}

impl Items {
    pub(super) fn read(bytes: &[u8], map: u8, variant: pack_format::campaign::MpVariant) -> Result<Self, DuelError> {
        let mut out = Self { len: 0, records: [Spawn::default(); MAP_ITEMS],
                             models: [u16::MAX; 8], recycle: 0 };
        if bytes.is_empty() || pack_format::campaign::MpMatchConfig::is_firefight_mission(map) {
            // Firefight uses its own fort supply racks refreshed every round (`refresh_firefight_fort_pickups`).
            if let Some(hdr) = parse_prop_header(bytes) {
                out.models[..4].copy_from_slice(&hdr.pickup_model_idx[..4]);
            }
            return Ok(out);
        }
        let hdr = parse_prop_header(bytes).ok_or(DuelError::InvalidItems)?;
        out.models[..4].copy_from_slice(&hdr.pickup_model_idx[..4]);
        let rows = prop_placements(bytes, hdr);
        if rows.len() != hdr.placement_count as usize { return Err(DuelError::InvalidItems); }
        for (index, p) in rows.iter().enumerate() {
            let Some((sub, period)) = placement(p, hdr, map) else { continue };
            let weapon = p.kind == PROP_KIND_WEAPON;
            if weapon && variant.strip_weapon_pickups() {
                continue;
            }
            if !weapon
                && ((variant.no_grenades() && matches!(sub, EQIP_SUB_FRAG_GRENADE | EQIP_SUB_PLASMA_GRENADE))
                    || (variant.no_shields() && matches!(sub, EQIP_SUB_OVERSHIELD | EQIP_SUB_ACTIVE_CAMO)))
            {
                continue;
            }
            if out.len == MAP_ITEMS || index > u16::MAX as usize || !(1..=0x7fff).contains(&period)
                || p.model_index as u32 >= hdr.model_count || !p.rot[0].is_finite()
                || !p.pos.iter().all(|x| x.is_finite() && x.abs() <= 65536.) {
                return Err(DuelError::InvalidItems);
            }
            if weapon { out.models[sub as usize] = p.model_index; }
            let (loaded, reserve) = props::initial_quantity(&hdr.gameplay, weapon, sub);
            if loaded.saturating_add(reserve) > 0x7fff { return Err(DuelError::InvalidItems); }
            out.records[out.len] = Spawn { placement: index as u16, period, subtype: sub, loaded, reserve };
            out.len += 1;
        }
        if out.models[..2].iter().any(|&m| m as u32 >= hdr.model_count) {
            return Err(DuelError::InvalidItems);
        }
        Ok(out)
    }

    pub(super) fn install(&self, w: &mut World, col: CollisionWorld<'_>) {
        let Some(hdr) = parse_prop_header(col.prop_bytes) else { return };
        let rows = prop_placements(col.prop_bytes, hdr);
        // Do not apply a campaign starting profile to just the viewing seat.
        w.gameplay.weapons = hdr.gameplay.weapons;
        w.pickup_model_idx = hdr.pickup_model_idx;
        w.sniper_model_idx = self.models[4];
        w.needler_model_idx = self.models[5];
        w.rocket_model_idx = self.models[6];
        w.shotgun_model_idx = self.models[7];
        for (i, rec) in self.records[..self.len].iter().enumerate() {
            let p = rows[rec.placement as usize];
            let item = &mut w.pickups[i];
            *item = SimPickup { is_weapon: p.kind == PROP_KIND_WEAPON, subtype: rec.subtype,
                spawn_pos: p.pos, yaw: p.rot[0], model_index: p.model_index, bsp_mask: p.bsp_mask,
                ..SimPickup::EMPTY };
            rec.reset(item);
        }
        w.ground_pickups(col);
    }

    fn drop_item(&self, item: InventorySlot, pos: [f32; 3], yaw: f32, grounded: bool) -> SimPickup {
        SimPickup { active: true, is_dynamic_drop: true, is_weapon: true, grounded,
            pos, spawn_pos: pos, yaw, model_index: self.models[item.kind as usize], subtype: item.kind,
            ammo_loaded: item.magazine, ammo_reserve: item.reserve, ..SimPickup::EMPTY }
    }

    /// Warmup -> Live: restart the drop-slot rotation exactly like a fresh `Items::read`.
    pub(super) fn reset_runtime(&mut self) { self.recycle = 0; }

    pub(super) fn ids(&self) -> impl Iterator<Item = usize> {
        (0..self.len).chain(MAP_ITEMS..SLOTS)
    }

    pub(super) fn snapshot(&self, w: &World) -> Pickups {
        let mut state = Pickups { count: self.len as u8, ..Pickups::default() };
        for (i, rec) in self.records[..self.len].iter().enumerate() {
            let item = &w.pickups[i];
            if !item.active { state.map[i] = Availability::Waiting(item.respawn_ticks); }
            else if item.ammo_loaded != rec.loaded || item.ammo_reserve != rec.reserve {
                state.map[i] = Availability::Remaining(item.ammo_loaded + item.ammo_reserve);
            }
        }
        for (i, slot) in state.drops.iter_mut().enumerate() {
            let item = &w.pickups[MAP_ITEMS+i];
            if item.active {
                *slot = Some(Drop { position: item.pos, yaw: item.yaw,
                    item: InventorySlot { kind: item.subtype, magazine: item.ammo_loaded, reserve: item.ammo_reserve } });
            }
        }
        state
    }

    pub(super) fn accepts(&self, w: &World, state: &Pickups, players: &[Player]) -> bool {
        if self.len != state.count as usize || !state.valid() { return false; }
        for (i, rec) in self.records[..self.len].iter().enumerate() {
            match state.map[i] {
                Availability::Waiting(t) if t > rec.period => return false,
                Availability::Remaining(n) if !w.pickups[i].is_weapon || n >= rec.loaded + rec.reserve => return false,
                _ => {}
            }
        }
        if state.drops.iter().flatten().any(|d| self.models[d.item.kind as usize] == u16::MAX) {
            return false;
        }
        players.iter().all(|p| {
            let Some(id) = p.pickup.prompt.map(usize::from) else { return true };
            let kind = if id < self.len && w.pickups[id].is_weapon && !matches!(state.map[id], Availability::Waiting(_)) {
                w.pickups[id].subtype
            } else if let Some(Some(drop)) = id.checked_sub(MAP_ITEMS).and_then(|n| state.drops.get(n)) {
                drop.item.kind
            } else { return false };
            p.health > 0. && p.inventory.slots.iter().all(|s| s.kind != kind)
        })
    }

    pub(super) fn restore(&self, w: &mut World, state: &Pickups) {
        for (i, rec) in self.records[..self.len].iter().enumerate() {
            let item = &mut w.pickups[i];
            rec.reset(item);
            match state.map[i] {
                Availability::Ready => {}
                Availability::Waiting(t) => { item.active = false; item.respawn_ticks = t; }
                Availability::Remaining(n) => {
                    item.ammo_loaded = n.min(rec.loaded);
                    item.ammo_reserve = n - item.ammo_loaded;
                }
            }
        }
        for (i, drop) in state.drops.iter().enumerate() {
            w.pickups[MAP_ITEMS+i] = drop.map_or(SimPickup::EMPTY, |d|
                self.drop_item(d.item, d.position, d.yaw, true));
        }
    }
}

fn notice(h: &mut Human, kind: u8, sub: u8, ticks: u8) {
    h.pickup.notice = h.pickup.notice.wrapping_add(1);
    h.pickup.kind = kind;
    h.pickup.subtype = sub;
    h.pickup.ticks = ticks;
}

pub(super) fn show(w: &mut World, view: PickupView, old_notice: u16) {
    w.pickup_hud = PickupHudState {
        prompt_active: view.prompt.is_some(), prompt_pickup_idx: view.prompt.unwrap_or(0) as u16,
        prompt_weapon_sub: view.prompt.map_or(0, |id| w.pickups[id as usize].subtype),
        flash_kind: view.kind, flash_ticks: view.ticks,
        flash_weapon_sub: if view.kind == 5 { view.subtype } else { 0 },
        flash_equip_sub: if view.kind == 5 { 0 } else { view.subtype },
        flash_amount: 0,
    };
    if view.notice != old_notice && view.ticks > 0 { props::pickup_sound(&mut w.audio_queue, view.kind); }
}

impl Items {
    fn retire(&self, w: &mut World, id: usize) {
        if id >= MAP_ITEMS {
            w.pickups[id] = SimPickup::EMPTY;
        } else {
            let rec = self.records[id];
            let item = &mut w.pickups[id];
            rec.reset(item);
            item.active = false;
            item.respawn_ticks = rec.period - (w.tick_count % rec.period as u32) as u16;
        }
    }

    fn exchange(&mut self, w: &mut World, i: usize, id: usize, protected_prompts: &[Option<u8>]) {
        let item = w.pickups[id];
        let b = &mut w.bipeds[i];
        let old = b.weapons[b.active_weapon as usize];
        let new = crate::weapon_kind_from_sub(item.subtype);
        b.weapons[b.active_weapon as usize] = WeaponSlot {
            kind: new, mag_ammo: item.ammo_loaded, reserve_ammo: item.ammo_reserve,
        };
        b.reload_timer = 0;
        b.shotgun_reload_stage = 0;
        b.shotgun_reload_was_empty = false;
        b.scoped = false;
        b.zoom_level = 0;
        b.weapon_bloom = 0.;
        b.plasma_charge = 0.;
        b.plasma_heat = 0.;
        b.plasma_overheated = false;
        b.was_firing_plasma = false;
        b.needler_ramp = 0;
        let slot = InventorySlot { kind: old.kind as u8, magazine: old.mag_ammo, reserve: old.reserve_ammo };
        let pos = [b.pos[0], b.pos[1], b.pos[2] + 0.08];
        let dropped = self.drop_item(slot, pos, b.yaw, false);
        if i == w.player_index { w.fp_weapon.on_weapon_swap(old.kind, new); }
        self.retire(w, id);
        let dest = if id >= MAP_ITEMS {
            id
        } else {
            // Bounded pool. Prefer vacant slots, then rotate replacements.
            // Protect other seats' prompts for the duration of this tick.
            let is_protected = |j: usize| {
                protected_prompts
                    .iter()
                    .enumerate()
                    .any(|(seat, p)| seat != i && *p == Some(j as u8))
            };
            let candidates = || (0..DROPS)
                .map(|j| MAP_ITEMS + (self.recycle + j) % DROPS)
                .filter(|&j| !is_protected(j));
            let dest = candidates()
                .find(|&j| !w.pickups[j].active)
                .or_else(|| candidates().next())
                .unwrap_or(MAP_ITEMS + self.recycle % DROPS);
            self.recycle = (dest + 1) % DROPS;
            dest
        };
        w.pickups[dest] = dropped;
    }

    pub(super) fn step(
        &mut self,
        w: &mut World,
        humans: &mut [Human],
        actions: &[bool],
        col: CollisionWorld<'_>,
    ) {
        use halo_net::play::MAX_PLAYERS;
        let n = humans.len().min(MAX_PLAYERS);
        let local_idx = w.player_index.min(n.saturating_sub(1));
        let before = humans[local_idx].pickup.notice;
        for h in humans[..n].iter_mut() {
            h.pickup.prompt = None;
            h.pickup.ticks = h.pickup.ticks.saturating_sub(1);
            if h.pickup.ticks == 0 { h.pickup.kind = 0; h.pickup.subtype = 0; }
        }
        // Resolve all requests against one set of placements. A player can
        // never collect the item just dropped by another player this tick.
        let mut distances = [[f32::INFINITY; SLOTS]; MAX_PLAYERS];
        let mut nearest = [f32::INFINITY; MAX_PLAYERS];
        for id in self.ids() {
            let pk = &mut w.pickups[id];
            if id < self.len {
                let rec = self.records[id];
                if pk.respawn_ticks > 0 {
                    pk.respawn_ticks -= 1;
                    if pk.respawn_ticks == 0 { rec.reset(pk); }
                } else if w.tick_count % rec.period as u32 == 0 {
                    rec.reset(pk);
                }
            }
            if !pk.active { continue; }
            for i in 0..n {
                let b = &w.bipeds[i];
                if b.health <= 0. || !b.active { continue; }
                let dx = pk.pos[0]-b.pos[0];
                let dy = pk.pos[1]-b.pos[1];
                let d2 = dx*dx + dy*dy;
                if d2 > 1.25*1.25 || (pk.pos[2]-b.pos[2]).abs() > 1.5
                    || collision::check_wall_segment(b.pos, pk.pos, col).is_some() { continue; }
                distances[i][id] = d2;
                if d2 < nearest[i] && props::can_swap(b, pk) {
                    nearest[i] = d2;
                    humans[i].pickup.prompt = Some(id as u8);
                }
            }
        }
        let mut requests = [None; MAX_PLAYERS];
        let mut prompts_snap = [None; MAX_PLAYERS];
        for i in 0..n {
            prompts_snap[i] = humans[i].pickup.prompt;
            if actions[i] {
                requests[i] = humans[i].pickup.prompt;
            }
        }
        // Explicit swaps take precedence over automatic supply transfers.
        // Nearest eligible seat wins. Equal distances rotate with the tick.
        let tick = w.tick_count as usize;
        let mut swaps = [false; MAX_PLAYERS];
        for id in self.ids() {
            if !w.pickups[id].active { continue; }
            let mut order = [0usize; MAX_PLAYERS];
            for k in 0..n {
                order[k] = (tick + k) % n;
            }
            // Insertion sort seats by ascending distance to this pickup (preserving tick tie-break).
            for a in 1..n {
                let key = order[a];
                let kd = distances[key][id];
                let mut j = a;
                while j > 0 && kd < distances[order[j - 1]][id] {
                    order[j] = order[j - 1];
                    j -= 1;
                }
                order[j] = key;
            }
            if let Some(&i) = order[..n].iter().find(|&&i| requests[i] == Some(id as u8)) {
                swaps[i] = true;
                continue;
            }
            for &i in &order[..n] {
                if distances[i][id] > 0.95*0.95 { continue; }
                if let Some((kind, sub, ticks, _gained)) = props::take_supply(&w.gameplay, &mut w.bipeds[i], &mut w.pickups[id]) {
                    if !w.pickups[id].active { self.retire(w, id); }
                    notice(&mut humans[i], kind, sub, ticks);
                    break;
                }
            }
        }
        let mut any_swap = false;
        for i in 0..n {
            if !swaps[i] { continue; }
            any_swap = true;
            let id = requests[i].unwrap() as usize;
            let sub = w.pickups[id].subtype;
            self.exchange(w, i, id, &prompts_snap[..n]);
            notice(&mut humans[i], 5, sub, 65);
        }
        if any_swap { w.ground_pickups(col); }
        for (i, h) in humans[..n].iter_mut().enumerate() {
            let b = &w.bipeds[i];
            if b.health <= 0. || !b.active {
                h.pickup = PickupView { notice: h.pickup.notice, ..PickupView::default() };
            }
            if let Some(id) = h.pickup.prompt {
                let stolen = (0..n).any(|j| j != i && swaps[j] && requests[j] == Some(id));
                if !w.pickups[id as usize].active || swaps[i] || stolen {
                    h.pickup.prompt = None;
                }
            }
        }
        show(w, humans[local_idx].pickup, before);
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use halo_net::lobby::Map;

    #[test]
    fn mp08d_pickup_placements_and_periods_agree_with_both_retail_scenarios() {
        let Ok(maps) = std::env::var("HALO_AUDIT_MAPS") else { return };
        let packs = std::env::var("HALO_TEST_PACKS").unwrap();
        for (map, name) in [(Map::BattleCreek, "beavercreek"), (Map::BloodGulch, "bloodgulch")] {
            let m = halo_tags::HaloMap::open(std::format!("{maps}/{name}.map")).unwrap();
            let objects = halo_tags::gameplay::extract_placed_objects(&m);
            let bytes = std::fs::read(std::format!("{packs}/{name}/props.hpak")).unwrap();
            let hdr = parse_prop_header(&bytes).unwrap();
            let rows = prop_placements(&bytes, hdr);
            let items = Items::read(&bytes, map as u8, pack_format::campaign::MpVariant::Classic).unwrap();
            assert!(items.len >= 22 && items.len <= MAP_ITEMS, "{name}: {}", items.len);
            let mut seen = 0;
            for rec in &items.records[..items.len] {
                let p = rows[rec.placement as usize];
                let obj = objects.iter().find(|o| o.pos == p.pos && o.netgame_period.is_some()).unwrap();
                assert_eq!(Some(rec.period), obj.netgame_period, "{name} {}", obj.tag_path);
                if obj.tag_path.contains("plasma grenade") {
                    assert_eq!(rec.subtype, EQIP_SUB_PLASMA_GRENADE);
                    seen += 1;
                }
                let timed = PackPropPlacement { flags: p.flags | PROP_FLAG_NETGAME_PERIOD,
                    transition_ticks: 1710, ..p };
                assert_eq!(placement(&timed, hdr, map as u8).unwrap().1, 1710);
            }
            assert_eq!(seen, if map == Map::BattleCreek { 4 } else { 6 });
        }
    }

    use super::super::tests::{duel, emit, floor, start_host};
    use halo_net::play::{Body, Driver, Packet, MAX_BYTES};

    fn fixture(d: &mut Duel<'_>, weapon: bool, sub: u8, loaded: u16, reserve: u16) {
        d.items.len = 1;
        d.items.models = [0, 1, 2, 3, 4, 5, 6, 7];
        d.items.records[0] = Spawn { placement: 0, period: 8, subtype: sub, loaded, reserve };
        let item = &mut d.world.pickups[0];
        *item = SimPickup { is_weapon: weapon, subtype: sub, model_index: sub as u16,
            spawn_pos: [0., 0., 0.06], grounded: true, ..SimPickup::EMPTY };
        d.items.records[0].reset(item);
    }

    #[test]
    fn mp08d_pickup_contest_uses_one_original_and_one_drop_across_respawn() {
        let tris = floor();
        let mut w = World::new([0.; 3], 0.);
        for local in SEATS {
            for (tick, left, right, winner) in [(0,-0.6,0.6,1), (1,-0.6,0.6,0), (0,-0.4,0.8,0), (1,-0.8,0.4,1)] {
                let mut d = duel(&mut w, &tris, local);
                fixture(&mut d, true, WEAP_SUB_SNIPER, 4, 16);
                d.world.tick_count = tick;
                d.world.bipeds[0].pos[0] = left;
                d.world.bipeds[1].pos[0] = right;
                let use_item = Movement { use_action: true, ..Movement::default() };
                d.advance(Frame { tick, host: use_item, guest: use_item }).unwrap();
                let w = d.world();
                assert_eq!(w.bipeds[winner].weapons[0].kind as u8, WEAP_SUB_SNIPER);
                assert_eq!(w.bipeds[1-winner].weapons[0].kind as u8, WEAP_SUB_AR);
                assert_eq!(w.pickup_hud.flash_kind == 5, slot(local) == winner);
                assert_eq!(w.pickups.iter().filter(|pk| pk.active && pk.is_dynamic_drop).count(), 1);
                assert!(!w.pickups[0].active);
                assert_eq!(w.pickups[0].respawn_ticks as u32, 8-tick-1);
                let drop = w.pickups[MAP_ITEMS];
                assert!(drop.grounded);
                assert_eq!((drop.subtype, drop.ammo_loaded, drop.ammo_reserve), (WEAP_SUB_AR, 60, 600));
                for (i, x) in [-4., 4.].into_iter().enumerate() { d.world.bipeds[i].pos[0] = x; }
                for tick in tick+1..8 { d.advance(Frame { tick, ..Frame::default() }).unwrap(); }
                let restored = d.world().pickups[0];
                assert!(restored.active && !restored.is_dynamic_drop);
                assert_eq!(restored.pos, restored.spawn_pos);
                assert_eq!((restored.subtype, restored.ammo_loaded, restored.ammo_reserve), (WEAP_SUB_SNIPER, 4, 16));
                assert!(d.world().pickups[MAP_ITEMS].active);
            }
        }
    }

    #[test]
    fn mp08d_pickup_partial_transfer_and_restock_are_lossless() {
        let tris = floor();
        let mut w = World::new([0.; 3], 0.);
        let mut d = duel(&mut w, &tris, Seat::Host);
        fixture(&mut d, true, WEAP_SUB_AR, 10, 20);
        d.world.bipeds[0].pos[0] = 0.;
        let max = d.world().gameplay.weapons[0].reserve_max;
        d.world.bipeds[0].weapons[0].reserve_ammo = max-14;
        d.advance(Frame::default()).unwrap();
        let state = d.items.snapshot(d.world());
        assert_eq!(state.map[0], Availability::Remaining(16));
        assert_eq!(d.world().bipeds[0].weapons[0].reserve_ammo, max);
        d.items.restore(d.world, &state);
        let item = d.world().pickups[0];
        assert_eq!((item.ammo_loaded, item.ammo_reserve), (10, 6));
        d.world.bipeds[0].pos[0] = -4.;
        d.world.bipeds[1].pos[0] = 0.;
        d.world.bipeds[1].weapons[0].reserve_ammo = max-24;
        d.advance(Frame { tick: 1, ..Frame::default() }).unwrap();
        assert_eq!(d.world().bipeds[1].weapons[0].reserve_ammo, max-8);
        assert_eq!(d.items.snapshot(d.world()).map[0], Availability::Waiting(6));
        d.world.bipeds[1].pos[0] = 4.;
        for tick in 2..8 { d.advance(Frame { tick, ..Frame::default() }).unwrap(); }
        let item = d.world().pickups[0];
        assert_eq!((item.ammo_loaded, item.ammo_reserve), (10, 20));
        assert!(item.active);
    }

    fn transmit(p: Packet, game: &mut NetworkDuel<'_>, sender: LoadTicket, now: u32) {
        let mut buf = [0; MAX_BYTES];
        let data = p.encode(sender, &mut buf).unwrap();
        game.receive(now, Packet::decode(game.ticket(), data).unwrap());
    }

    #[test]
    fn mp08d_pickup_guest_swap_and_prompt_recover_on_both_installed_maps() {
        let Ok(maps) = std::env::var("HALO_AUDIT_MAPS") else { return };
        let packs = std::env::var("HALO_TEST_PACKS").unwrap();
        for (map, name) in [
            (Map::BattleCreek, "beavercreek"),
            (Map::BloodGulch, "bloodgulch"),
            (Map::HangEmHigh, "hangemhigh"),
            (Map::ChillOut, "chillout"),
            (Map::Wizard, "wizard"),
            (Map::Damnation, "damnation"),
        ] {
            let mut bytes = std::fs::read(std::format!("{packs}/{name}/bsp0.hpak")).unwrap();
            if matches!(slayer::split(map as u8, &bytes), Err(slayer::Error::Missing)) {
                let src = halo_tags::HaloMap::open(std::format!("{maps}/{name}.map")).unwrap();
                let table = slayer::encode(map as u8, &bytes, &src.slayer_starts(0).unwrap()).unwrap();
                bytes.extend_from_slice(&table);
            }
            let props = std::fs::read(std::format!("{packs}/{name}/props.hpak")).unwrap();
            let rules = Rules { map, ..Rules::DUEL };
            let mut wh = World::new([0.; 3], 0.);
            let mut wg = World::new([0.; 3], 0.);
            let make = |world, seat| {
                let (base, starts) = slayer::split(map as u8, &bytes).unwrap();
                let duel = Duel::from_parts(world, rules, seat, base, starts, &props).unwrap();
                let ticket = LoadTicket { session: 8, attempt: 7, revision: 6, round: 5, digest: 4, seat, rules };
                PreparedDuel { duel, ticket }
            };
            let prepared = make(&mut wh, Seat::Host);
            let id = prepared.world().pickups.iter().position(|p| p.active && p.is_weapon
                && p.subtype == WEAP_SUB_SNIPER).unwrap();
            let origin = prepared.world().pickups[id].pos;
            prepared.duel.world.bipeds[1].pos = origin;
            let mut host = prepared.into_network();
            let mut guest = make(&mut wg, Seat::Guest).into_network();
            let first = start_host(&mut host);
            guest.receive(0, Packet { tick: 84, body: Body::Countdown, ..first });
            emit(&mut guest, 0);
            transmit(first, &mut guest, host.ticket(), 200);
            let request = Movement::from(ControlValues { use_action: true, ..ControlValues::default() });
            let mut delayed = None;
            for t in 0..=6 {
                let now = 200 + t*33;
                if t > 0 {
                    if let Some(snapshot) = host.step(2800+now, Movement::default()).unwrap() {
                        if t == 6 { delayed = Some(snapshot); }
                        else { transmit(snapshot, &mut guest, host.ticket(), now); }
                    }
                }
                let input = guest.step(now, if t == 2 { request } else { Movement::default() }).unwrap().unwrap();
                // The original request is lost. Recover it from the next bundle.
                if t != 2 { transmit(input, &mut host, guest.ticket(), now+2801); }
                if t == 2 {
                    assert!(guest.world().pickup_hud.prompt_active, "{name}");
                    assert_eq!(guest.world().pickup_hud.prompt_pickup_idx as usize, id);
                }
            }
            // Tick 6 carries the first change. Tick 8 must recover it before the delayed copy.
            assert!(host.step(3231, Movement::default()).unwrap().is_none());
            // Queue tick 9 while the guest still has the old inventory.
            let input = guest.step(431, Movement { fire: true, ..Movement::default() }).unwrap().unwrap();
            assert_eq!(input.tick, 9);
            transmit(input, &mut host, guest.ticket(), 3232);
            let current = emit(&mut host, 3264);
            transmit(current, &mut guest, host.ticket(), 464);
            transmit(delayed.unwrap(), &mut guest, host.ticket(), 465);
            transmit(current, &mut guest, host.ticket(), 466);
            assert!(!host.world().pickups[id].active, "{name}");
            assert_eq!(guest.world().pickup_hud.flash_kind, 5);
            assert_eq!(host.world().pickup_hud.flash_kind, 0);
            assert_eq!(guest.world().bipeds[1].weapons[0].kind as u8, WEAP_SUB_SNIPER);
            for idx in [id, MAP_ITEMS] {
                let a = host.world().pickups[idx];
                let b = guest.world().pickups[idx];
                assert_eq!((a.active,a.subtype,a.pos,a.respawn_ticks), (b.active,b.subtype,b.pos,b.respawn_ticks));
            }
            assert_eq!(guest.presentation(Seat::Guest, 466).pickup.notice, 1);
            assert_eq!(guest.world().pickups[MAP_ITEMS].subtype, WEAP_SUB_AR);

            // The host resolves the action with the newly collected item.
            assert!(host.step(3297, Movement::default()).unwrap().is_none());
            let launch = emit(&mut host, 3330);
            transmit(launch, &mut guest, host.ticket(), 530);
            let active = guest.world().projectiles[0];
            assert!(active.active, "{name}");
            assert_eq!(active.kind, crate::ProjectileKind::SniperBullet);
            assert_eq!(active.owner_biped, 1);
            assert_eq!(active.pos, host.world().projectiles[0].pos);
            assert_eq!(host.world().world_state_hash(), guest.world().world_state_hash(), "{name}");
            for t in 11..=18 {
                if let Some(p) = host.step(3000+t*33, Movement::default()).unwrap() {
                    transmit(p, &mut guest, host.ticket(), 200+t*33);
                }
            }
            transmit(launch, &mut guest, host.ticket(), 800);
            assert!(!guest.world().projectiles.iter().any(|p| p.active), "{name}");
            assert_eq!(guest.presentation(Seat::Guest, 800).shots.fired, 1);
            assert_eq!(host.world().wall_crossings, 0, "{name}");
        }
    }

    #[test]
    fn mp08d_pickup_guest_recovers_one_overshield_notice_and_decay_is_silent() {
        use pack_format::SoundId;
        let tris = floor();
        let mut wh = World::new([0.; 3], 0.);
        let mut wg = World::new([0.; 3], 0.);
        let make = |w, seat| {
            let mut d = duel(w, &tris, seat);
            fixture(&mut d, false, EQIP_SUB_OVERSHIELD, 0, 0);
            d.items.records[0].period = 1800;
            d.world.bipeds[1].pos[0] = 0.;
            let ticket = LoadTicket { session: 8, attempt: 7, revision: 6, round: 5, digest: 4, seat, rules: Rules::DUEL };
            PreparedDuel { duel: d, ticket }.into_network()
        };
        let mut host = make(&mut wh, Seat::Host);
        let mut guest = make(&mut wg, Seat::Guest);
        let first = start_host(&mut host);
        guest.receive(0, Packet { tick: 84, body: Body::Countdown, ..first });
        emit(&mut guest, 0);
        transmit(first, &mut guest, host.ticket(), 200);
        emit(&mut guest, 200);
        let mut sounds = 0;
        for t in 1..=60 {
            let now = 200+t*33;
            if let Some(snapshot) = host.step(now+2800, Movement::default()).unwrap() {
                if t > 2 {
                    transmit(snapshot, &mut guest, host.ticket(), now);
                    transmit(snapshot, &mut guest, host.ticket(), now);
                    assert_eq!(guest.world().bipeds[1].shield, host.world().bipeds[1].shield);
                    assert_eq!(guest.world().pickups[0].respawn_ticks, 1800-t as u16);
                }
            }
            emit(&mut guest, now);
            for event in guest.world().audio_queue.slice() {
                assert_ne!(event.sound_id, SoundId::ShieldHit);
                if event.sound_id == SoundId::OvershieldPickup { sounds += 1; }
            }
        }
        assert_eq!(sounds, 1);
        assert_eq!(guest.world().pickup_hud.flash_kind, 2);
        assert_eq!(host.world().pickup_hud.flash_kind, 0);
        assert!(guest.world().bipeds[1].shield < 225.);
        assert_eq!(guest.world().bipeds[1].overshield_charge_ticks, 0);
    }

    #[test]
    fn mp08d_pickup_rejects_wrong_layout_expired_prompts_and_impossible_quantities() {
        let tris = floor();
        let mut w = World::new([0.; 3], 0.);
        let mut d = duel(&mut w, &tris, Seat::Host);
        fixture(&mut d, true, WEAP_SUB_SNIPER, 4, 16);
        let mut players = [Player { health: 75., ..Player::default() }; 2];
        let mut state = d.items.snapshot(d.world());
        assert!(d.items.accepts(d.world(), &state, &players));
        state.count = 2;
        assert!(!d.items.accepts(d.world(), &state, &players));
        state.count = 1;
        for bad in [Availability::Remaining(21), Availability::Waiting(9)] {
            state.map[0] = bad;
            assert!(!d.items.accepts(d.world(), &state, &players));
        }
        state.map[0] = Availability::Waiting(7);
        for invalid in [0, 1, MAP_ITEMS as u8, 255] {
            players[0].pickup.prompt = Some(invalid);
            assert!(!d.items.accepts(d.world(), &state, &players));
        }
    }
}
