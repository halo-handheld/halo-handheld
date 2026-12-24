//! Phase 9 Step 9.3: Deterministic `game_save` / Checkpoint serialization (`checkpoint-v2.bin`).
//!
//! Pure `#![no_std]`, zero `alloc`. Writes a CRC32-verified snapshot of `World` plus mission/BSP ID
//! into a caller-supplied buffer (zero heap allocation, zero arena drift!).

use crate::controls::crc32_ieee;
use crate::World;

pub const CHECKPOINT_MAGIC: [u8; 4] = *b"HCHK";
pub const CHECKPOINT_VERSION: u16 = 2;
pub const CHECKPOINT_HEADER_BYTES: usize = 20;
pub const CHECKPOINT_MAX_BYTES: usize = CHECKPOINT_HEADER_BYTES + core::mem::size_of::<World>() + 4;

#[derive(Clone, Copy, Debug)]
pub struct CheckpointMeta {
    pub map_id: u8,
    pub active_bsp: u16,
    pub tick_count: u32,
    pub world_hash: u32,
}

/// Save `world` + `(map_id, active_bsp)` into `out`, returning exact byte length written.
/// Reject snapshots whose saved player is dead or mid-revert (prevents infinite death loops even on legacy saves).
pub fn checkpoint_player_alive(bytes: &[u8]) -> bool {
    let w_sz = core::mem::size_of::<World>();
    if bytes.len() < CHECKPOINT_HEADER_BYTES + w_sz {
        return false;
    }
    unsafe {
        let base = bytes.as_ptr().add(CHECKPOINT_HEADER_BYTES);
        let pi = core::ptr::read_unaligned(base.add(core::mem::offset_of!(World, player_index)) as *const usize);
        if pi >= crate::MAX_BIPEDS {
            return false;
        }
        let dcam = core::ptr::read_unaligned(base.add(core::mem::offset_of!(World, death_cam_ticks)) as *const u16);
        let prev = core::ptr::read_unaligned(base.add(core::mem::offset_of!(World, pending_death_revert)) as *const bool);
        let bip_off = core::mem::offset_of!(World, bipeds)
            + pi * core::mem::size_of::<crate::Biped>()
            + core::mem::offset_of!(crate::Biped, health);
        let hp = core::ptr::read_unaligned(base.add(bip_off) as *const f32);
        hp.is_finite() && hp > 0.0 && dcam == 0 && !prev
    }
}

pub fn save_checkpoint(world: &World, map_id: u8, active_bsp: u16, out: &mut [u8]) -> Option<usize> {
    let pi = world.player_index;
    if pi >= crate::MAX_BIPEDS
        || !world.bipeds[pi].active
        || world.bipeds[pi].health <= 0.0
        || world.death_cam_ticks > 0
        || world.pending_death_revert
    {
        return None;
    }
    let w_sz = core::mem::size_of::<World>();
    let total = CHECKPOINT_HEADER_BYTES + w_sz + 4;
    if out.len() < total {
        return None;
    }
    let hash = world.world_state_hash() as u32;
    out[0..4].copy_from_slice(&CHECKPOINT_MAGIC);
    out[4..6].copy_from_slice(&CHECKPOINT_VERSION.to_le_bytes());
    out[6] = map_id;
    out[7] = 0;
    out[8..10].copy_from_slice(&active_bsp.to_le_bytes());
    out[10..12].copy_from_slice(&0u16.to_le_bytes());
    out[12..16].copy_from_slice(&world.tick_count.to_le_bytes());
    out[16..20].copy_from_slice(&hash.to_le_bytes());

    // Exact deterministic byte copy of POD-like fixed-array World state (same target/endianness)
    let w_bytes = unsafe { core::slice::from_raw_parts((world as *const World) as *const u8, w_sz) };
    out[CHECKPOINT_HEADER_BYTES..CHECKPOINT_HEADER_BYTES + w_sz].copy_from_slice(w_bytes);

    let crc = crc32_ieee(&out[..total - 4]);
    out[total - 4..total].copy_from_slice(&crc.to_le_bytes());
    Some(total)
}

/// Validate the envelope before the loader chooses a mission or touches a live slot.
pub fn checkpoint_meta(bytes: &[u8]) -> Option<CheckpointMeta> {
    let w_sz = core::mem::size_of::<World>();
    let total = CHECKPOINT_HEADER_BYTES + w_sz + 4;
    if bytes.len() != total {
        return None;
    }
    if bytes[0..4] != CHECKPOINT_MAGIC {
        return None;
    }
    let ver = u16::from_le_bytes([bytes[4], bytes[5]]);
    if ver != CHECKPOINT_VERSION {
        return None;
    }
    let stored_crc = u32::from_le_bytes([
        bytes[total - 4],
        bytes[total - 3],
        bytes[total - 2],
        bytes[total - 1],
    ]);
    if stored_crc != crc32_ieee(&bytes[..total - 4]) {
        return None;
    }

    let map_id = bytes[6];
    let active_bsp = u16::from_le_bytes([bytes[8], bytes[9]]);
    let tick_count = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    let world_hash = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);

    if map_id >= pack_format::campaign::BLOOD_GULCH_MISSION_ID || active_bsp >= 16 {
        return None;
    }
    if !checkpoint_player_alive(bytes) {
        return None;
    }
    Some(CheckpointMeta {
        map_id,
        active_bsp,
        tick_count,
        world_hash,
    })
}

/// Validate the complete snapshot before changing any live state.
pub fn load_checkpoint(world: &mut World, bytes: &[u8]) -> Option<CheckpointMeta> {
    let meta = checkpoint_meta(bytes)?;
    let w_sz = core::mem::size_of::<World>();
    unsafe {
        core::ptr::copy_nonoverlapping(
            bytes.as_ptr().add(CHECKPOINT_HEADER_BYTES),
            (world as *mut World) as *mut u8,
            w_sz,
        );
    }
    // Clear one-shot audio queue & transient checkpoint/death flags so reload starts clean
    world.audio_queue.clear_tick();
    world.death_cam_ticks = 0;
    world.spectate_target = None;
    world.pending_death_revert = false;
    world.script_vm.pending_checkpoint = false;
    world.script_vm.banner_ticks = 0;
    world.script_vm.banner_kind = crate::script::BANNER_NONE;
    Some(meta)
}

#[cfg(test)]
mod phase9_checkpoint_tests {
    use super::*;
    use crate::controls::ControlValues;
    use pack_format::PackCollisionTri;

    #[test]
    fn step_9_3_checkpoint_save_load_900_ticks_bit_identical() {
        let floor = [
            PackCollisionTri {
                v0: [-20.0, -20.0, 0.0],
                v1: [20.0, -20.0, 0.0],
                v2: [20.0, 20.0, 0.0],
                normal: [0.0, 0.0, 1.0],
                flags: 0, _p1: 0.0, _p2: 0.0, d: 0.0,
            },
            PackCollisionTri {
                v0: [-20.0, -20.0, 0.0],
                v1: [20.0, 20.0, 0.0],
                v2: [-20.0, 20.0, 0.0],
                normal: [0.0, 0.0, 1.0],
                flags: 0, _p1: 0.0, _p2: 0.0, d: 0.0,
            },
        ];

        let mut world_a = World::new([0.0, 0.0, 0.1], 0.0);
        let _ = world_a.spawn_enemy(3, [4.0, 1.0, 0.1], 3.14, None);
        let mut cv = ControlValues::default();
        cv.move_forward = 0.8;
        cv.fire = true;
        for _ in 0..30 {
            world_a.tick_controls(cv, &floor);
        }

        // Save checkpoint
        let mut buf = [0u8; CHECKPOINT_MAX_BYTES];
        let n = save_checkpoint(&world_a, 0, 1, &mut buf).expect("save failed");
        assert_eq!(n, CHECKPOINT_MAX_BYTES);

        // Load into a completely fresh World
        let mut world_b = World::new([-10.0, -10.0, 5.0], 1.5);
        let meta = load_checkpoint(&mut world_b, &buf).expect("load failed");
        assert_eq!(meta.map_id, 0);
        assert_eq!(meta.active_bsp, 1);
        assert_eq!(world_a.world_state_hash(), world_b.world_state_hash());

        // Step BOTH worlds for 900 ticks (30 seconds) with identical input and assert bit-exact parity!
        for t in 0..900u32 {
            let mut step_cv = ControlValues::default();
            step_cv.move_forward = if (t % 90) < 45 { 1.0 } else { -0.5 };
            step_cv.look_yaw = if (t % 60) < 30 { 0.4 } else { -0.4 };
            step_cv.fire = (t % 15) == 0;
            step_cv.jump = (t % 120) == 10;
            world_a.tick_controls(step_cv, &floor);
            world_b.tick_controls(step_cv, &floor);
        }
        assert_eq!(
            world_a.world_state_hash(),
            world_b.world_state_hash(),
            "checkpoint loaded world diverged after 900 ticks!"
        );

        // Corrupt checkpoint -> must reject cleanly
        buf[100] ^= 0x55;
        assert!(load_checkpoint(&mut world_b, &buf).is_none());
    }

    #[test]
    fn dead_or_unsafe_checkpoints_are_rejected_preventing_respawn_loops() {
        let mut w = World::new([0.0, 0.0, 0.5], 0.0);
        w.bipeds[0].on_ground = true;
        assert!(w.is_safe_to_save(), "Healthy grounded player must be safe to save");

        // Low shield or incoming hostile bolt must block safe checkpoint
        w.bipeds[0].shield = 10.0;
        assert!(!w.is_safe_to_save(), "Depleted shield must block checkpoint save");
        w.bipeds[0].shield = w.bipeds[0].max_shield;
        let _ = w.spawn_projectile(crate::ProjectileKind::PlasmaBolt, 99, [2.0, 0.0, 0.5], [-10.0, 0.0, 0.0], 20);
        assert!(!w.is_safe_to_save(), "Incoming hostile plasma bolt within 4.5 wu must block checkpoint save");
        w.projectiles[0].active = false;

        // Dead player MUST NEVER be saved into a checkpoint!
        w.bipeds[0].health = 0.0;
        let mut buf = [0u8; CHECKPOINT_MAX_BYTES];
        assert!(save_checkpoint(&w, 3, 0, &mut buf).is_none(), "save_checkpoint must refuse dead player");

        // Even if a legacy corrupt checkpoint-v2.bin on disk had health=0 with valid CRC, checkpoint_meta must reject it!
        w.bipeds[0].health = 75.0;
        let n = save_checkpoint(&w, 3, 0, &mut buf).expect("healthy save succeeds");
        assert!(checkpoint_meta(&buf[..n]).is_some());
        let hp_off = CHECKPOINT_HEADER_BYTES
            + core::mem::offset_of!(World, bipeds)
            + core::mem::offset_of!(crate::Biped, health);
        buf[hp_off..hp_off + 4].copy_from_slice(&0.0f32.to_le_bytes());
        let new_crc = crc32_ieee(&buf[..n - 4]);
        buf[n - 4..n].copy_from_slice(&new_crc.to_le_bytes());
        assert!(checkpoint_meta(&buf[..n]).is_none(), "checkpoint_meta must reject legacy dead-player snapshot");
        let mut dst = World::new([1.0, 1.0, 1.0], 0.0);
        assert!(load_checkpoint(&mut dst, &buf[..n]).is_none(), "load_checkpoint must reject legacy dead-player snapshot");
    }
}
