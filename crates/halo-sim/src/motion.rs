//! Recorded actor movement. One game tick selects one pose and its root delta.
use pack_format::script_pack::PackCutAnimFrame;

/// A new actor, a cut across the set or a stale slot cannot share a pose.
pub fn continuous(last: [f32; 3], pos: [f32; 3], elapsed: u32) -> bool {
    if elapsed > 30 { return false; }
    let dx = pos[0] - last[0];
    let dy = pos[1] - last[1];
    let dz = pos[2] - last[2];
    let bound = 0.5 * elapsed.max(1) as f32;
    dx * dx + dy * dy + dz * dz <= bound * bound
}

/// Frame-info translations are cumulative, including frame zero's own
/// displacement. At the seam the next step starts at the cycle origin.
pub fn root_step(frames: &[PackCutAnimFrame], index: usize) -> [f32; 2] {
    let Some(frame) = frames.get(index) else { return [0.; 2] };
    let prev = if index == 0 { [0; 3] } else { frames[index - 1].root_pos };
    core::array::from_fn(|i| (frame.root_pos[i] as f32 - prev[i] as f32) * 0.001)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_and_slot_reuse_break_the_blend() {
        let p = [1., 2., 3.];
        assert!(continuous(p, [1.08, 2., 3.], 1));
        assert!(continuous(p, p, 0));
        assert!(!continuous(p, [1., 2., 5.], 1));
        assert!(!continuous(p, p, u32::MAX));
    }

    #[test]
    fn root_steps_telescope_across_the_seam() {
        let mut frames = [PackCutAnimFrame::default(); 3];
        frames[0].root_pos = [15, 1, 0];
        frames[1].root_pos = [42, -1, 0];
        frames[2].root_pos = [60, 0, 0];
        let mut total = [0.; 2];
        for i in 0..6 {
            let step = root_step(&frames, i % 3);
            total[0] += step[0];
            total[1] += step[1];
        }
        assert!((total[0] - 0.12).abs() < 0.00001);
        assert!(total[1].abs() < 0.00001);
    }
}
