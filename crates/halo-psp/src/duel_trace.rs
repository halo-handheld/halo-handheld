//! PPSSPP crossing check only. Capture the actual render overrides in RAM.
//! The main thread writes once when the test pauses after combat.
use halo_sim::multiplayer::NetworkDuel;

const CAP: usize = 512;
const WORDS: usize = 15;
static mut FRAMES: [[u32; WORDS]; CAP] = [[0; WORDS]; CAP];
static mut COUNT: usize = 0;

/// Only the render thread accesses this buffer, once per frame in one round.
pub unsafe fn record(
    game: &NetworkDuel<'_>,
    local: [f32; 3],
    yaw: f32,
    remote: [f32; 3],
    paused: bool,
) {
    if COUNT >= CAP {
        return;
    }
    let tick = game.world().tick_count;
    if paused && tick > 60 {
        let data = core::slice::from_raw_parts(
            core::ptr::addr_of!(FRAMES).cast::<u8>(),
            COUNT * WORDS * 4,
        );
        super::write_raw_bin(b"ms0:/PSP/GAME/HALO/crossing.bin\0", data);
        COUNT = CAP;
        return;
    }
    let (next, corrected, fired, hits) = game.trace_view();
    let (cursor, position) = corrected.unwrap_or((u32::MAX, [0.; 3]));
    let [x, y, z] = local.map(f32::to_bits);
    let [rx, ry, rz] = remote.map(f32::to_bits);
    let [cx, cy, cz] = position.map(f32::to_bits);
    FRAMES[COUNT] = [
        tick,
        next,
        x,
        y,
        z,
        yaw.to_bits(),
        rx,
        ry,
        rz,
        cursor,
        cx,
        cy,
        cz,
        fired as u32,
        hits as u32,
    ];
    COUNT += 1;
}
