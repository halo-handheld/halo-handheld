//! Read-only inventory of supplied retail scenario data. No PSP packs are generated.
//! HALO_AUDIT_MAPS=/path/to/maps python3 tools/dev.py test mission_audit --nocapture
use halo_tags::{ai::extract_encounters, gameplay::extract_placed_objects, script::*, HaloMap};
use pack_format::script_pack::{hs_op, script_cstr, HS_FLAG_GLOBAL, HS_FLAG_PRIMITIVE, HS_FLAG_SCRIPT, HS_TYPE_AI};
use std::{collections::BTreeMap, path::PathBuf};

/// Walk child lists, stopping at static script calls (their bodies are separate roots).
/// Count sites once per script, irrespective of loop frequency or branch reachability.
fn inventory<'a>(p: &'a ExtractedScriptPack, root: u16) -> BTreeMap<&'a str, usize> {
    let mut counts = BTreeMap::new();
    let mut seen = vec![false; p.nodes.len()];
    let mut pending = vec![root];
    while let Some(i) = pending.pop() {
        let Some(n) = p.nodes.get(i as usize) else { continue };
        if seen[i as usize] || !n.valid {
            continue;
        }
        seen[i as usize] = true;
        pending.push(n.next_node);
        if n.flags & HS_FLAG_PRIMITIVE != 0 {
            continue;
        }
        let Some(head) = p.nodes.get(n.data as u16 as usize) else { continue };
        pending.push(head.next_node);
        if n.flags & HS_FLAG_SCRIPT == 0 {
            let name = script_cstr(&p.string_data, head.str_off);
            if hs_op::from_name(name) != hs_op::UNKNOWN || !p.scripts.iter().any(|s| s.name == name) {
                *counts.entry(name).or_insert(0) += 1;
            }
        }
    }
    counts
}

#[test]
fn mission_audit_retail_inventory() {
    let Some(dir) = std::env::var_os("HALO_AUDIT_MAPS") else {
        eprintln!("Set HALO_AUDIT_MAPS to scan local Xbox scenarios");
        return;
    };
    for m in ["a10", "a30"] {
        let map = HaloMap::open(PathBuf::from(&dir).join(format!("{m}.map"))).unwrap();
        let bsps = map.extract_bsps().unwrap();
        let p = extract_full_script_pack(&map).unwrap();
        let ai = extract_encounters(&map, &bsps).unwrap();
        let mut objects = BTreeMap::new();
        for o in extract_placed_objects(&map) {
            let v = objects.entry(format!("{:?}", o.kind)).or_insert([0usize; 3]);
            v[0] += 1;
            v[1] += usize::from(o.name_index >= 0);
            v[2] += usize::from(o.not_placed_auto);
        }
        println!("MAP\t{m}\t{}\t{}\t{objects:?}", map.tag_list_sha256(), bsps.len());
        println!("TABLES\t{m}\tscripts={} globals={} volumes={} cameras={} flags={} titles={} hud={} recordings={} devices={} names={} commands={} conversations={} lines={} mouths={}",
            p.scripts.len(), p.globals.len(), p.trigger_volumes.len(), p.cam_points.len(),
            p.flags.len(), p.titles.len(), p.hud_messages.len(), p.recorded_anims.len(),
            p.device_groups.len(), p.obj_name_types.len(), p.cmd_lists.len(), p.ai_convs.len(),
            p.ai_convs.iter().map(|c| c.lines.len()).sum::<usize>(), p.mouth_clips.len());
        let mut references = [0usize; 4];
        for n in &p.nodes {
            if n.valid && n.val_type == HS_TYPE_AI && n.data != u32::MAX
                && n.flags & (HS_FLAG_PRIMITIVE | HS_FLAG_GLOBAL) == HS_FLAG_PRIMITIVE
            {
                references[(n.data >> 30) as usize] += 1;
            }
        }
        println!("AI_REF\t{m}\t{references:?}");
        for r in &p.recorded_anims {
            println!("REC\t{m}\t{}\t{}\t{}", r.name, r.total_ticks, r.keys.len());
        }
        for t in &p.trigger_volumes {
            println!("TRIGGER\t{m}\t{}\t{:?}\t{:?}\t{:?}\t{:?}",
                t.name, t.pos, t.forward, t.up, t.extents);
        }
        for c in &p.cmd_lists {
            println!("COMMAND\t{m}\t{}\t{}\t{}", c.name, c.atoms.len(), c.points.len());
        }
        for (i, e) in ai.encounters.iter().enumerate() {
            println!("ENCOUNTER\t{m}\t{i}\t{}\t{}\t{}\t{}\t{}", e.name, e.bsp_index,
                e.squads.len(), e.total_actors, e.firing_positions.len());
            for s in &e.squads {
                println!("SQUAD\t{m}\t{i}\t{}\t{}\t{}\t{}\t{}\t{}", s.name,
                    s.actor_palette_idx, s.actor_kind, s.team, s.normal_count, s.starts.len());
            }
        }
        for s in &p.scripts {
            let calls = inventory(&p, s.root_node);
            println!("SCRIPT\t{m}\t{}\t{}\t{}", s.name, s.script_type, calls.values().sum::<usize>());
            for (op, count) in calls {
                let known = hs_op::from_name(op) != hs_op::UNKNOWN;
                println!("CALL\t{m}\t{}\t{op}\t{count}\t{known}", s.name);
            }
        }
        assert!(!p.scripts.is_empty() && !ai.encounters.is_empty());
    }
}

/// Run alongside the inventory with HALO_TEST_PACKS pointing at newly cooked packs.
#[test]
fn mission_audit_squad_roundtrip() {
    let (Some(maps), Some(packs)) = (std::env::var_os("HALO_AUDIT_MAPS"), std::env::var_os("HALO_TEST_PACKS")) else {
        return;
    };
    use pack_format::{campaign::Difficulty::*, parse_shared_header, shared_encounters};
    for m in ["a10", "a30", "b30"] {
        let map = HaloMap::open(PathBuf::from(&maps).join(format!("{m}.map"))).unwrap();
        let sources = extract_encounters(&map, &map.extract_bsps().unwrap()).unwrap();
        let bytes = std::fs::read(PathBuf::from(&packs).join(m).join("shared.hpak")).unwrap();
        let (encs, squads, _, _) = shared_encounters(&bytes, parse_shared_header(&bytes).unwrap()).unwrap();
        assert_eq!(sources.encounters.len(), encs.len());
        for (e, src) in encs.iter().zip(&sources.encounters) {
            assert_eq!(e.squad_count as usize, src.squads.len());
            for (i, raw) in src.squads.iter().enumerate() {
                let s = squads[e.squad_offset as usize + i];
                assert_eq!(s.has_group_data, 1);
                assert_eq!((s.platoon_index, s.normal_count, s.max_count), (raw.platoon_index, raw.normal_count, raw.max_count));
            }
        }
        let totals = [Easy, Normal, Heroic, Legendary].map(|d| squads.iter().map(|s| s.population(d)).sum::<usize>());
        println!("SQUAD_TOTALS {m} squads={} grouped={} varying={} counts={totals:?}", squads.len(),
            squads.iter().filter(|s| s.platoon_index >= 0).count(),
            squads.iter().filter(|s| s.normal_count != s.max_count).count());
    }
}
