//! Scenario-defined encounter, platoon and squad membership. The VM's compact
//! object lists and queued commands both carry the same 9-bit group selector.
use crate::Biped;
use pack_format::{PackEncounter, PackSquad};

pub const MAX_SQUADS: usize = 256;
const PLATOON: i16 = 1 << 8;

/// Xbox ai_reference uses bits 30..31 for scope and 16..23 for the local index.
pub fn decode_hs_ai(raw: i32) -> (i16, i16) {
    let enc = raw as i16;
    let index = ((raw >> 16) & 255) as i16;
    match (raw as u32) >> 30 {
        0 => (enc, -1),
        1 => (enc, PLATOON | index),
        2 => (enc, index),
        _ => (-1, -1),
    }
}

pub(crate) fn selected(selector: i16, local: usize, squad: &PackSquad) -> bool {
    match selector {
        -1 => true,
        0..=255 => local == selector as usize,
        256..=511 => {
            // Legacy shared packs lack platoons. Preserve their encounter scope
            // until recooked rather than dropping all their scripted placements.
            squad.has_group_data == 0 || squad.platoon_index == (selector & 255)
        }
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AiGroups<'a> {
    pub encounters: &'a [PackEncounter],
    pub squads: &'a [PackSquad],
}

impl<'a> AiGroups<'a> {
    pub fn global_index(self, enc: i16, local: i16) -> Option<usize> {
        let e = self.encounters.get(enc as usize)?;
        if local < 0 || local as u16 >= e.squad_count {
            return None;
        }
        let index = e.squad_offset as usize + local as usize;
        (index < self.squads.len()).then_some(index)
    }

    fn members(self, enc: i16, selector: i16) -> impl Iterator<Item = (usize, &'a PackSquad)> {
        let (start, count) = self.encounters.get(enc as usize)
            .map_or((0, 0), |e| (e.squad_offset as usize, e.squad_count as usize));
        self.squads.get(start..start + count).unwrap_or_default().iter().enumerate()
            .filter(move |(i, s)| selected(selector, *i, s))
    }

    pub fn matches(self, b: &Biped, enc: i16, selector: i16) -> bool {
        if !b.active || b.is_player || (enc >= 0 && b.encounter_idx != enc) {
            return false;
        }
        if selector < PLATOON {
            return selector == -1 || selector == b.squad_idx;
        }
        self.global_index(enc, b.squad_idx)
            .is_some_and(|i| selected(selector, b.squad_idx as usize, &self.squads[i]))
    }

    /// ai_script.c::ai_scripting_migrate_find_target_squad. Preserve membership
    /// first, then prefer the variant and species available in the cooked data.
    pub fn destination(self, b: &Biped, enc: i16, selector: i16) -> Option<i16> {
        let from = self.global_index(b.encounter_idx, b.squad_idx).map(|i| &self.squads[i]);
        self.members(enc, selector).min_by_key(|(i, s)| {
            if enc == b.encounter_idx && *i as i16 == b.squad_idx {
                0
            } else if from.is_some_and(|f| f.actor_palette_idx >= 0 && f.actor_palette_idx == s.actor_palette_idx) {
                1
            } else if from.is_some_and(|f| f.actor_kind == s.actor_kind) {
                2
            } else {
                3
            }
        }).map(|(i, _)| i as i16)
    }

    /// Original counts survive deaths and corpse recycling. Live departures
    /// (erase or migration) instead remove the actor from the denominator.
    pub fn fraction(self, enc: i16, selector: i16, original: &[u16], bipeds: &[Biped], strength: bool) -> f32 {
        let Some(e) = self.encounters.get(enc as usize) else { return 0.0 };
        let count: u32 = self.members(enc, selector)
            .filter_map(|(i, _)| original.get(e.squad_offset as usize + i))
            .map(|&n| n as u32).sum();
        if count == 0 {
            return 0.0;
        }
        let mut current = 0.0;
        for b in bipeds {
            if b.health > 0.0 && self.matches(b, enc, selector) {
                if !strength {
                    current += 1.0;
                } else if b.max_health > 0.0 {
                    current += (b.health / b.max_health).clamp(0.0, 1.0);
                }
            }
        }
        // encounters.c subtracts STRENGTH_FRACTION_EPSILON only for strength.
        let epsilon = if strength { 0.001 } else { 0.0 };
        (current / count as f32 - epsilon).max(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        checkpoint::{load_checkpoint, save_checkpoint, CHECKPOINT_MAX_BYTES},
        hs_vm::{HsAiCmd, HsAiCmdKind as Op},
        World,
    };
    use pack_format::{campaign::Difficulty::*, PackSpawnPoint};

    fn squad(platoon_index: i16, actor_palette_idx: i16) -> PackSquad {
        PackSquad {
            platoon_index, actor_palette_idx, has_group_data: 1, start_count: 4,
            normal_count: 1, max_count: 4, ..Default::default()
        }
    }

    fn cmd(kind: Op, selector: i16) -> HsAiCmd {
        HsAiCmd { kind, enc_idx: 0, squad_idx: selector, biped_idx: -1 }
    }

    #[test]
    fn references_and_old_packs_do_not_confuse_platoons_with_squads() {
        assert_eq!(decode_hs_ai(7), (7, -1));
        assert_eq!(decode_hs_ai(0x4002_0007), (7, PLATOON | 2));
        assert_eq!(decode_hs_ai(0x8002_0007_u32 as i32), (7, 2));
        assert_eq!(decode_hs_ai(-1), (-1, -1));
        let old = PackSquad { normal_count: 3, ..Default::default() };
        assert_eq!(old.population(Legendary), 3);
        assert!(selected(PLATOON | 3, 0, &old));
        assert!(!selected(PLATOON | 3, 0, &squad(-1, 1)));
        assert_eq!(core::mem::size_of::<PackSquad>(), 16);
    }

    #[test]
    fn platoon_placement_and_same_tick_command_order() {
        let encounters = [PackEncounter { squad_count: 3, ..Default::default() }];
        let squads = [squad(2, 0), squad(1, 1), squad(2, 2)];
        let groups = AiGroups { encounters: &encounters, squads: &squads };
        let spawns = [PackSpawnPoint::default(); 4];
        for (difficulty, expected) in [(Easy, 1), (Normal, 1), (Heroic, 2), (Legendary, 4)] {
            let mut w = World::new([0.0; 3], 0.0);
            w.difficulty = difficulty;
            w.apply_ai_commands(&[
                cmd(Op::Place, 1), cmd(Op::Erase, -1), cmd(Op::Place, PLATOON | 2),
                cmd(Op::Braindead(true), 2),
            ], groups, &spawns, &[]);
            assert_eq!(w.script_vm.original_counts[..3], [expected, 0, expected]);
            assert_eq!(w.bipeds.iter().filter(|b| groups.matches(b, 0, PLATOON | 2)).count(), 2 * expected as usize);
            assert!(w.bipeds.iter().filter(|b| groups.matches(b, 0, -1)).all(|b| b.braindead == (b.squad_idx == 2)));
            assert!(w.player().active);
        }
    }

    #[test]
    fn deaths_migrations_erases_and_checkpoint_preserve_strength() {
        let encounters = [
            PackEncounter { squad_count: 2, ..Default::default() },
            PackEncounter { squad_count: 2, squad_offset: 2, firing_pos_offset: 5, ..Default::default() },
        ];
        let squads = [squad(0, 1), squad(0, 2), squad(1, 3), squad(1, 2)];
        let groups = AiGroups { encounters: &encounters, squads: &squads };
        let spawns = [PackSpawnPoint::default(); 4];
        let mut w = World::new([0.0; 3], 0.0);
        w.difficulty = Normal;
        w.apply_ai_commands(&[cmd(Op::Place, -1), cmd(Op::Kill, 0),
            cmd(Op::SetVitality { hp_frac: 0.5, sh_frac: 1.0 }, 1)], groups, &spawns, &[]);
        let fraction = |w: &World, strength| groups.fraction(0, PLATOON, &w.script_vm.original_counts, &w.bipeds, strength);
        assert_eq!(fraction(&w, false), 0.5);
        assert!((fraction(&w, true) - 0.249).abs() < 1e-6);
        let mut save = [0u8; CHECKPOINT_MAX_BYTES];
        save_checkpoint(&w, 0, 0, &mut save).unwrap();
        w.apply_ai_commands(&[cmd(Op::Migrate { dst_enc: 1, dst_sq: PLATOON | 1 }, -1)], groups, &spawns, &[]);
        assert_eq!(w.script_vm.original_counts[..4], [1, 0, 0, 1]);
        let i = w.bipeds.iter().position(|b| groups.matches(b, 1, 1)).unwrap();
        assert_eq!(w.ai[i].fp_slice_start, 5);
        load_checkpoint(&mut w, &save).unwrap();
        assert_eq!(fraction(&w, false), 0.5);
        w.apply_ai_commands(&[cmd(Op::Erase, -1), cmd(Op::Place, 1)], groups, &spawns, &[]);
        assert_eq!(w.script_vm.original_counts[..4], [1, 1, 0, 0]);
    }
}
