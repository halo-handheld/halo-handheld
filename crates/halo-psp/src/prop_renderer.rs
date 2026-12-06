//! PSP GE Hardware Renderer for Placed Map Objects (`scen`, `mach`, `weap`, `eqip`, Phase 10D).
//!
//! 100% data-driven across all 10 campaign maps: loads `packs/<map>/props.hpak` into a reusable
//! `1,200 KB` slab in `mission_arena`, culls by active BSP + frustum + distance, sorts visible
//! instances by `model_index` to minimize GE texture changes, animates split-leaf & lift doors
//! using `SimMachine::open_pos`, and respects the strict `15,000` triangle PSP-3000 budget!

use core::ffi::c_void;
use core::ptr;
use halo_prof::Arena;
use halo_sim::World;
use pack_format::prop_pack::{
    parse_prop_header, prop_models, prop_parts, prop_placements, prop_texture_pixels,
    prop_textures, prop_verts, PackPropModel, PackPropTex, PROP_BLEND_ADDITIVE,
    PROP_BLEND_ALPHA_BLEND, PROP_BLEND_ALPHA_TEST, PROP_FLAG_NOT_PLACED_AUTO, PROP_KIND_SCENERY,
    PROP_KIND_SKY, PROP_MODEL_BIPED, PROP_TEX_RGB565,
};
use psp::sys::{
    self, AlphaFunc, BlendFactor, BlendOp, GuPrimitive, GuState, GuTexWrapMode, IoOpenFlags,
    IoWhence, MatrixMode, MipmapLevel, ScePspFVector3, TextureColorComponent, TextureEffect,
    TextureFilter, TexturePixelFormat, VertexType,
};

const PROP_PACK_CAP: usize = 4096 * 1024;
const MAX_VISIBLE_PROPS: usize = 64;

struct PropPackSlot {
    buf_ptr: *mut u8,
    len: usize,
}

static mut PROP_PACK: PropPackSlot = PropPackSlot {
    buf_ptr: ptr::null_mut(),
    len: 0,
};

/// Return the currently loaded `props.hpak` byte slice for zero-alloc simulation collision.
pub unsafe fn loaded_prop_bytes() -> &'static [u8] {
    if PROP_PACK.buf_ptr.is_null() || PROP_PACK.len == 0 {
        &[]
    } else {
        core::slice::from_raw_parts(PROP_PACK.buf_ptr, PROP_PACK.len)
    }
}

/// Return the loaded `PackObjectName` table for zero-alloc HaloScript `*_containing` matching.
pub unsafe fn loaded_object_names() -> &'static [pack_format::prop_pack::PackObjectName] {
    let bytes = loaded_prop_bytes();
    if let Some(hdr) = parse_prop_header(bytes) {
        pack_format::prop_pack::prop_names(bytes, hdr)
    } else {
        &[]
    }
}

/// Return loaded `PackPropPlacement` slice for zero-alloc `objects_can_see_object` checks (Cryo Bay lights!).
pub unsafe fn loaded_prop_placements() -> &'static [pack_format::prop_pack::PackPropPlacement] {
    let bytes = loaded_prop_bytes();
    if let Some(hdr) = parse_prop_header(bytes) {
        prop_placements(bytes, hdr)
    } else {
        &[]
    }
}

/// Allocate the reusable `1,536 KB` prop pack buffer once at boot inside `mission_arena`.
pub unsafe fn alloc_prop_slab(arena: &mut Arena) -> bool {
    if !PROP_PACK.buf_ptr.is_null() {
        return true;
    }
    if let Ok(p) = arena.alloc_aligned(PROP_PACK_CAP, 16) {
        PROP_PACK.buf_ptr = p;
        PROP_PACK.len = 0;
        true
    } else {
        false
    }
}

/// Load `packs/<map>/props.hpak` into the reusable slab and populate `world` machines/pickups/gameplay.
pub unsafe fn load_map_props(
    world: &mut World,
    map_dir: &str,
    apply_unarmed_profile: bool,
) -> (usize, usize) {
    PROP_PACK.len = 0;
    if PROP_PACK.buf_ptr.is_null() {
        return (0, 0);
    }
    let mut path_buf = [0u8; 128];
    let mut wi = 0usize;
    for &b in map_dir.as_bytes() {
        if wi + 16 < path_buf.len() {
            path_buf[wi] = b;
            wi += 1;
        }
    }
    for &b in b"/props.hpak\0" {
        if wi < path_buf.len() {
            path_buf[wi] = b;
            wi += 1;
        }
    }
    let fd = sys::sceIoOpen(path_buf.as_ptr(), IoOpenFlags::RD_ONLY, 0);
    if fd.0 < 0 {
        return (0, 0);
    }
    let sz = sys::sceIoLseek(fd, 0, IoWhence::End) as usize;
    sys::sceIoLseek(fd, 0, IoWhence::Set);
    if sz == 0 || sz > PROP_PACK_CAP {
        sys::sceIoClose(fd);
        return (0, 0);
    }
    let got = sys::sceIoRead(fd, PROP_PACK.buf_ptr as *mut c_void, sz as u32);
    sys::sceIoClose(fd);
    if got <= 0 || got as usize != sz {
        return (0, 0);
    }
    let slice = core::slice::from_raw_parts(PROP_PACK.buf_ptr as *const u8, sz);
    if parse_prop_header(slice).is_none() {
        return (0, 0);
    }
    PROP_PACK.len = sz;
    world.load_props_pack(slice, apply_unarmed_profile)
}

#[inline]
unsafe fn bind_prop_tex(bytes: &[u8], td: &PackPropTex) {
    let Some(px) = prop_texture_pixels(bytes, td) else {
        return;
    };
    let fmt = if td.fmt == PROP_TEX_RGB565 {
        TexturePixelFormat::Psm5650
    } else {
        TexturePixelFormat::Psm4444
    };
    sys::sceGuTexMode(fmt, 0, 0, 0);
    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
    sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
    sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
    sys::sceGuTexImage(
        MipmapLevel::None,
        td.width as i32,
        td.height as i32,
        td.width as i32,
        px.as_ptr() as *const c_void,
    );
}

#[inline]
fn sphere_in_frustum(planes: &[[f32; 4]; 6], pos: [f32; 3], rad: f32) -> bool {
    for p in planes {
        if p[0] * pos[0] + p[1] * pos[1] + p[2] * pos[2] + p[3] < -rad {
            return false;
        }
    }
    true
}

#[derive(Clone, Copy)]
struct DrawInst {
    model_idx: u16,
    priority: u8, // 0 = door/machine/pickup (always first!), 1 = scenery
    dist_sq: f32,
    pos: [f32; 3],
    rot: [f32; 3],
    open_pos: f32,
    scale: f32,
    anim_mode: u8,
    anim_tick: u16,
    name_idx: i16,
    seated: bool,
    cut_anim_idx: u16,
    cut_anim_tick: u16,
}

/// Draw all frustum-visible scenery props, animated doors/machines, and live floor pickups.
/// Automatically enforces `tri_budget` so total frame triangles stay `<= 15,000` at 30 fps!
pub unsafe fn draw_world_props(
    world: &World,
    script_bytes: &[u8],
    frustum_planes: &[[f32; 4]; 6],
    cam_pos: [f32; 3],
    is_outdoor: bool,
    fog_abgr: u32,
    tri_budget: u32,
    tex_changes: &mut u32,
) -> u32 {
    if PROP_PACK.buf_ptr.is_null() || PROP_PACK.len == 0 || tri_budget < 60 {
        return 0;
    }
    let bytes = core::slice::from_raw_parts(PROP_PACK.buf_ptr as *const u8, PROP_PACK.len);
    let Some(hdr) = parse_prop_header(bytes) else {
        return 0;
    };
    let models = prop_models(bytes, hdr);
    let textures = prop_textures(bytes, hdr);
    let placements = prop_placements(bytes, hdr);
    if models.is_empty() {
        return 0;
    }

    let bsp_bit = 1u16 << (world.script_vm.current_bsp.min(15) as u16);
    let in_cin = world.hs_vm.camera_control || world.hs_vm.cinematic_active;
    let max_dist_large = if in_cin { 220.0f32 } else if is_outdoor { 56.0f32 } else { 40.0f32 };
    let max_dist_small = if in_cin { 160.0f32 } else if is_outdoor { 28.0f32 } else { 34.0f32 };

    let mut list = [DrawInst {
        model_idx: 0,
        priority: 1,
        dist_sq: 0.0,
        pos: [0.0; 3],
        rot: [0.0; 3],
        open_pos: 0.0,
        scale: 1.0,
        anim_mode: 0,
        anim_tick: 0,
        name_idx: -1,
        seated: false,
        cut_anim_idx: u16::MAX,
        cut_anim_tick: 0,
    }; MAX_VISIBLE_PROPS];
    let mut cnt = 0usize;

    let mut push_inst = |inst: DrawInst| {
        if cnt < MAX_VISIBLE_PROPS {
            list[cnt] = inst;
            cnt += 1;
        } else {
            // Evict lowest-priority / farthest slot so nearby doors, ships & rocks NEVER phase out!
            let mut worst_i = 0usize;
            for i in 1..MAX_VISIBLE_PROPS {
                let better_drop = (list[i].priority > list[worst_i].priority)
                    || (list[i].priority == list[worst_i].priority && list[i].dist_sq > list[worst_i].dist_sq);
                if better_drop {
                    worst_i = i;
                }
            }
            let inst_beats = (inst.priority < list[worst_i].priority)
                || (inst.priority == list[worst_i].priority && inst.dist_sq < list[worst_i].dist_sq);
            if inst_beats {
                list[worst_i] = inst;
            }
        }
    };

    let world_bound = |pos: [f32; 3], rot: [f32; 3], midx: u16, fallback_r: f32| -> ([f32; 3], f32) {
        if let Some(md) = models.get(midx as usize) {
            let (sy, cy) = halo_sim::sim_sin_cos(rot[0]);
            let wc = [
                pos[0] + cy * md.center[0] - sy * md.center[1],
                pos[1] + sy * md.center[0] + cy * md.center[1],
                pos[2] + md.center[2],
            ];
            let br = md.radius.max(fallback_r) + 1.25;
            (wc, br)
        } else {
            (pos, fallback_r.max(1.0) + 1.25)
        }
    };

    // 1. Static & Script-Spawned Scenery/Cutscene placements (rocks, crashed pod, trees, Halo ring, Keyes, Cortana, Marines, Pelicans)
    let in_cinematic = world.hs_vm.camera_control || world.hs_vm.cinematic_active;
    for pl in placements {
        let not_auto = (pl.flags & PROP_FLAG_NOT_PLACED_AUTO) != 0;
        let is_script_mach = not_auto && pl.kind == pack_format::prop_pack::PROP_KIND_MACHINE;
        if (pl.kind != PROP_KIND_SCENERY && !is_script_mach) || pl.model_index == u16::MAX {
            continue;
        }
        if not_auto {
            if pl.name_index < 0 || !world.hs_vm.is_object_created(pl.name_index as u16) {
                continue;
            }
        } else if pl.name_index >= 0 && world.hs_vm.is_object_destroyed(pl.name_index as u16) {
            continue;
        }
        let ov = if pl.name_index >= 0 {
            world.hs_vm.get_obj_override(pl.name_index as u16)
        } else {
            None
        };
        let has_tp = ov.map_or(false, |o| o.has_pos || o.attached_to != u16::MAX);
        // Teleported or attached cutscene objects (e.g. keyes_x10, pipe_x10, chair crew) bypass static bsp_mask!
        if !has_tp && (pl.bsp_mask & bsp_bit) == 0 {
            continue;
        }
        let mut pos = if let Some(o) = ov {
            if o.has_pos {
                o.pos
            } else {
                [pl.pos[0] + o.rec_delta[0], pl.pos[1] + o.rec_delta[1], pl.pos[2] + o.rec_delta[2]]
            }
        } else {
            pl.pos
        };
        let mut rot = pl.rot;
        let mut seated = false;
        if let Some(o) = ov {
            if o.has_yaw {
                rot[0] = o.yaw;
            }
            if o.has_pitch {
                rot[1] = o.pitch;
            }
            seated = o.seated;
            if o.attached_to != u16::MAX {
                let pidx = o.attached_to;
                let mut ppos: Option<[f32; 3]> = None;
                let mut pyaw: f32 = 0.0;
                if let Some(pov) = world.hs_vm.get_obj_override(pidx) {
                    if pov.has_pos {
                        ppos = Some(pov.pos);
                        pyaw = pov.yaw;
                    } else {
                        for ppl in placements {
                            if ppl.name_index == pidx as i16 {
                                ppos = Some([
                                    ppl.pos[0] + pov.rec_delta[0],
                                    ppl.pos[1] + pov.rec_delta[1],
                                    ppl.pos[2] + pov.rec_delta[2],
                                ]);
                                pyaw = if pov.has_yaw { pov.yaw } else { ppl.rot[0] };
                                break;
                            }
                        }
                    }
                } else {
                    for ppl in placements {
                        if ppl.name_index == pidx as i16 {
                            ppos = Some(ppl.pos);
                            pyaw = ppl.rot[0];
                            break;
                        }
                    }
                }
                if let Some(pp) = ppos {
                    let (sy, cy) = halo_sim::sim_sin_cos(pyaw);
                    let ao = o.attach_offset;
                    pos = [
                        pp[0] + cy * ao[0] - sy * ao[1],
                        pp[1] + sy * ao[0] + cy * ao[1],
                        pp[2] + ao[2],
                    ];
                    rot[0] = pyaw;
                }
            }
        }
        let obj_scale = ov.map_or(1.0, |o| if o.has_scale { o.scale } else { 1.0 });
        let anim_mode = ov.map_or(0u8, |o| o.anim_mode);
        let anim_tick = ov.map_or(0u16, |o| o.anim_tick);
        let (wc, br) = world_bound(pos, rot, pl.model_index, pl.radius * obj_scale);
        let dx = wc[0] - cam_pos[0];
        let dy = wc[1] - cam_pos[1];
        let dz = wc[2] - cam_pos[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        let lim = if (not_auto && in_cinematic) || pl.radius >= 15.0 {
            2500.0 + br
        } else if pl.radius >= 1.2 {
            max_dist_large + br
        } else {
            max_dist_small + br
        };
        if d2 > lim * lim {
            continue;
        }
        let close_guard = br + 3.5;
        if !(not_auto && in_cinematic && pl.radius >= 8.0)
            && d2 > close_guard * close_guard
            && !sphere_in_frustum(frustum_planes, wc, br)
        {
            continue;
        }
        let prio = if (not_auto && in_cinematic) || d2 <= 14.0 * 14.0 { 0u8 } else { 1u8 };
        push_inst(DrawInst {
            model_idx: pl.model_index,
            priority: prio,
            dist_sq: d2,
            pos,
            rot,
            open_pos: 0.0,
            scale: obj_scale,
            anim_mode,
            anim_tick,
            name_idx: pl.name_index,
            seated,
            cut_anim_idx: ov.map_or(u16::MAX, |o| o.cut_anim_idx),
            cut_anim_tick: ov.map_or(0, |o| o.cut_anim_tick),
        });
    }

    // 2. Live Animated Machines & Doors
    for m in &world.machines {
        if !m.active || m.model_index == u16::MAX || (m.bsp_mask & bsp_bit) == 0 {
            continue;
        }
        let (wc, br) = world_bound(m.pos, m.rot, m.model_index, m.radius);
        let dx = wc[0] - cam_pos[0];
        let dy = wc[1] - cam_pos[1];
        let dz = wc[2] - cam_pos[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        let lim = if m.radius >= 1.5 { max_dist_large + br } else { 32.0 + br };
        if d2 > lim * lim {
            continue;
        }
        let close_guard = br + 3.5;
        if d2 > close_guard * close_guard && !sphere_in_frustum(frustum_planes, wc, br) {
            continue;
        }
        push_inst(DrawInst {
            model_idx: m.model_index,
            priority: 0,
            dist_sq: d2,
            pos: m.pos,
            rot: m.rot,
            open_pos: m.open_pos,
            scale: 1.0,
            anim_mode: 0,
            anim_tick: 0,
            name_idx: m.name_index,
            seated: false,
            cut_anim_idx: u16::MAX,
            cut_anim_tick: 0,
        });
    }

    // 3. Live Pickups (Weapons, Health Packs, Overshield, Ammo, Enemy Drops)
    let spin = (world.tick_count as f32) * 0.04;
    for pk in &world.pickups {
        if !pk.active || pk.model_index == u16::MAX || (pk.bsp_mask & bsp_bit) == 0 {
            continue;
        }
        let dx = pk.pos[0] - cam_pos[0];
        let dy = pk.pos[1] - cam_pos[1];
        let dz = pk.pos[2] - cam_pos[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        if d2 > max_dist_small * max_dist_small {
            continue;
        }
        if !sphere_in_frustum(frustum_planes, pk.pos, 0.75) {
            continue;
        }
        let bob = if pk.is_dynamic_drop { 0.05 } else { 0.0 };
        push_inst(DrawInst {
            model_idx: pk.model_index,
            priority: 0,
            dist_sq: d2,
            pos: [pk.pos[0], pk.pos[1], pk.pos[2] + bob],
            rot: [if pk.is_dynamic_drop { pk.yaw + spin * 0.35 } else { pk.yaw }, 0.0, 0.0],
            open_pos: 0.0,
            scale: 1.0,
            anim_mode: 0,
            anim_tick: 0,
            name_idx: -1,
            seated: false,
            cut_anim_idx: u16::MAX,
            cut_anim_tick: 0,
        });
    }

    if cnt == 0 {
        return 0;
    }

    // 1. Sort by `(priority, dist_sq)` so nearby doors, cryo tubes, pickups & hero props ALWAYS fit in tri_budget!
    for i in 1..cnt {
        let key = list[i];
        let mut j = i;
        while j > 0
            && (list[j - 1].priority > key.priority
                || (list[j - 1].priority == key.priority && list[j - 1].dist_sq > key.dist_sq))
        {
            list[j] = list[j - 1];
            j -= 1;
        }
        list[j] = key;
    }
    // 2. Select whole watertight models that fit inside `tri_budget` (never draw half a model!)
    let mut keep_cnt = 0usize;
    let mut planned_tris = 0u32;
    for i in 0..cnt {
        let inst = list[i];
        let Some(model) = models.get(inst.model_idx as usize) else { continue };
        let mut mtris = 0u32;
        for part in prop_parts(bytes, model) {
            mtris += (part.vert_count / 3) as u32;
        }
        if mtris == 0 || planned_tris + mtris > tri_budget {
            continue;
        }
        planned_tris += mtris;
        list[keep_cnt] = inst;
        keep_cnt += 1;
    }
    cnt = keep_cnt;
    if cnt == 0 {
        return 0;
    }
    // 3. Re-sort selected watertight instances by `model_idx` so identical trees/doors/rocks share ONE texture bind!
    for i in 1..cnt {
        let key = list[i];
        let mut j = i;
        while j > 0 && list[j - 1].model_idx > key.model_idx {
            list[j] = list[j - 1];
            j -= 1;
        }
        list[j] = key;
    }

    sys::sceGuEnable(GuState::Texture2D);
    sys::sceGuTexScale(16.0, 16.0);

    let mut tris_drawn = 0u32;
    let mut last_tex: u16 = u16::MAX;
    let mut last_blend: u8 = 0xFF;

    for inst in &list[..cnt] {
        if tris_drawn >= tri_budget {
            break;
        }
        let Some(model): Option<&PackPropModel> = models.get(inst.model_idx as usize) else {
            continue;
        };
        let parts = prop_parts(bytes, model);
        if parts.is_empty() {
            continue;
        }
        let mut model_tris = 0u32;
        for part in parts {
            model_tris += (prop_verts(bytes, part).len() / 3) as u32;
        }
        if model_tris == 0 || (tris_drawn > 0 && tris_drawn + model_tris > tri_budget) {
            continue;
        }

        for part in parts {
            let verts = prop_verts(bytes, part);
            let pt_tris = (verts.len() / 3) as u32;
            if pt_tris == 0 {
                continue;
            }

            if part.tex_index != last_tex {
                if let Some(td) = textures.get(part.tex_index as usize) {
                    bind_prop_tex(bytes, td);
                    *tex_changes += 1;
                    last_tex = part.tex_index;
                }
            }

            if part.blend != last_blend {
                match part.blend {
                    PROP_BLEND_ALPHA_TEST => {
                        sys::sceGuEnable(GuState::AlphaTest);
                        sys::sceGuAlphaFunc(AlphaFunc::Greater, 0x60, 0xFF);
                        sys::sceGuDisable(GuState::Blend);
                        sys::sceGuDepthMask(0);
                        sys::sceGuDisable(GuState::CullFace);
                        sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
                    }
                    PROP_BLEND_ALPHA_BLEND => {
                        sys::sceGuDisable(GuState::AlphaTest);
                        sys::sceGuEnable(GuState::Blend);
                        sys::sceGuBlendFunc(
                            BlendOp::Add,
                            BlendFactor::SrcAlpha,
                            BlendFactor::OneMinusSrcAlpha,
                            0,
                            0,
                        );
                        sys::sceGuDepthMask(1);
                        sys::sceGuDisable(GuState::CullFace);
                        sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
                    }
                    PROP_BLEND_ADDITIVE => {
                        sys::sceGuDisable(GuState::AlphaTest);
                        sys::sceGuEnable(GuState::Blend);
                        sys::sceGuBlendFunc(
                            BlendOp::Add,
                            BlendFactor::SrcAlpha,
                            BlendFactor::Fix,
                            0,
                            0xFFFF_FFFF,
                        );
                        sys::sceGuDepthMask(1);
                        sys::sceGuDisable(GuState::CullFace);
                        sys::sceGuSendCommandi(sys::GeCommand::FogColor, 0);
                    }
                    _ => {
                        sys::sceGuDisable(GuState::AlphaTest);
                        sys::sceGuDisable(GuState::Blend);
                        sys::sceGuDepthMask(0);
                        sys::sceGuEnable(GuState::CullFace);
                        sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
                    }
                }
                last_blend = part.blend;
            }

            // World transform: Translate(pos) * RotZ(yaw) * RotY(pitch) * RotX(roll) * [DoorSlide] * Translate(center) * Scale(scale)
            sys::sceGumMatrixMode(MatrixMode::Model);
            sys::sceGumLoadIdentity();
            let wp = ScePspFVector3 { x: inst.pos[0], y: inst.pos[1], z: inst.pos[2] };
            sys::sceGumTranslate(&wp);
            if inst.rot[0] != 0.0 {
                sys::sceGumRotateZ(inst.rot[0]);
            }
            if inst.rot[1] != 0.0 {
                sys::sceGumRotateY(inst.rot[1]);
            }
            if inst.rot[2] != 0.0 {
                sys::sceGumRotateX(inst.rot[2]);
            }
            if (model.flags & PROP_MODEL_BIPED) != 0 && part.leaf_side >= 10 {
                let h = (model.scale[2] * 2.0).max(0.5);
                let z_min = model.center[2] - model.scale[2];
                // Tier 1: Real cooked Bungie `antr` cutscene skeletal animation (`PackCutAnimClip`)!
                let mut used_real_antr = false;
                if inst.cut_anim_idx != u16::MAX && !script_bytes.is_empty() {
                    if let Some(shdr) = pack_format::script_pack::parse_script_header(script_bytes) {
                        let clips = pack_format::script_pack::script_cut_anims(script_bytes, shdr);
                        let frames = pack_format::script_pack::script_cut_frames(script_bytes, shdr);
                        if let Some(clip) = clips.get(inst.cut_anim_idx as usize) {
                            let fc = clip.frame_count as usize;
                            let fs = clip.frame_start as usize;
                            if fc > 0 && fs + fc <= frames.len() {
                                let kf_f = if clip.orig_ticks > 1 && fc > 1 {
                                    (inst.cut_anim_tick.min(clip.orig_ticks) as f32 / clip.orig_ticks as f32) * (fc - 1) as f32
                                } else {
                                    0.0
                                };
                                let f0 = (kf_f as usize).min(fc - 1);
                                let f1 = (f0 + 1).min(fc - 1);
                                let frac = (kf_f - f0 as f32).clamp(0.0, 1.0);
                                let fr0 = &frames[fs + f0];
                                let fr1 = &frames[fs + f1];
                                // Apply root pelvis translation delta
                                let rdx = ((fr0.root_delta[0] as f32) + ((fr1.root_delta[0] - fr0.root_delta[0]) as f32) * frac) * 0.01;
                                let rdy = ((fr0.root_delta[1] as f32) + ((fr1.root_delta[1] - fr0.root_delta[1]) as f32) * frac) * 0.01;
                                let rdz = ((fr0.root_delta[2] as f32) + ((fr1.root_delta[2] - fr0.root_delta[2]) as f32) * frac) * 0.01;
                                if rdx.abs() > 1e-4 || rdy.abs() > 1e-4 || rdz.abs() > 1e-4 {
                                    let rv = ScePspFVector3 { x: rdx, y: rdy, z: rdz };
                                    sys::sceGumTranslate(&rv);
                                }
                                let limb_i = ((part.leaf_side - 10) as usize).min(6);
                                let to_rad = core::f32::consts::PI * (1.0 / 127.0);
                                let rx = ((fr0.limb_euler[limb_i][0] as f32) + ((fr1.limb_euler[limb_i][0] - fr0.limb_euler[limb_i][0]) as f32) * frac) * to_rad;
                                let ry = ((fr0.limb_euler[limb_i][1] as f32) + ((fr1.limb_euler[limb_i][1] - fr0.limb_euler[limb_i][1]) as f32) * frac) * to_rad;
                                let rz = ((fr0.limb_euler[limb_i][2] as f32) + ((fr1.limb_euler[limb_i][2] - fr0.limb_euler[limb_i][2]) as f32) * frac) * to_rad;
                                let pivot = match part.leaf_side {
                                    12 => [model.center[0], model.center[1], z_min + h * 0.84],
                                    11 => [model.center[0], model.center[1], z_min + h * 0.54],
                                    13 => [model.center[0], model.center[1] + model.scale[1] * 0.45, z_min + h * 0.78],
                                    14 => [model.center[0], model.center[1] - model.scale[1] * 0.45, z_min + h * 0.78],
                                    15 => [model.center[0], model.center[1] + model.scale[1] * 0.22, z_min + h * 0.48],
                                    16 => [model.center[0], model.center[1] - model.scale[1] * 0.22, z_min + h * 0.48],
                                    _ => [model.center[0], model.center[1], z_min + h * 0.50],
                                };
                                if rx.abs() > 1e-4 || ry.abs() > 1e-4 || rz.abs() > 1e-4 {
                                    let pv = ScePspFVector3 { x: pivot[0], y: pivot[1], z: pivot[2] };
                                    let npv = ScePspFVector3 { x: -pivot[0], y: -pivot[1], z: -pivot[2] };
                                    sys::sceGumTranslate(&pv);
                                    if rz != 0.0 { sys::sceGumRotateZ(rz); }
                                    if ry != 0.0 { sys::sceGumRotateY(ry); }
                                    if rx != 0.0 { sys::sceGumRotateX(rx); }
                                    sys::sceGumTranslate(&npv);
                                }
                                used_real_antr = true;
                            }
                        }
                    }
                }
                if !used_real_antr {
                let phase = ((world.hs_vm.ticks_executed.wrapping_add(inst.anim_tick as u32) as f32)
                    + (inst.name_idx.max(0) as f32) * 17.0) * (1.0 / 30.0);
                let is_talking = inst.anim_mode == halo_sim::hs_vm::HS_ANIM_CUSTOM || world.hs_vm.active_sound_ticks > 0;
                let is_walking = inst.anim_mode == halo_sim::hs_vm::HS_ANIM_RECORDING;
                let (pivot, rx, ry, rz) = match part.leaf_side {
                    12 => {
                        let (s1, _) = halo_sim::sim_sin_cos(phase * if is_talking { 4.2 } else { 1.1 });
                        let (s2, _) = halo_sim::sim_sin_cos(phase * 1.7 + 0.8);
                        ([model.center[0], model.center[1], z_min + h * 0.84], 0.0, s1 * if is_talking { 0.16 } else { 0.05 }, s2 * 0.24)
                    }
                    11 => {
                        let (s1, _) = halo_sim::sim_sin_cos(phase * if is_talking { 2.4 } else { 1.4 });
                        ([model.center[0], model.center[1], z_min + h * 0.54], 0.0, s1 * if is_talking { 0.07 } else { 0.025 }, s1 * 0.05)
                    }
                    13 => {
                        let (sw, _) = halo_sim::sim_sin_cos(phase * if is_walking { 5.5 } else if is_talking { 3.6 } else { 1.3 });
                        let pitch = if is_walking { sw * 0.42 } else if is_talking { -0.22 + sw * 0.28 } else { sw * 0.06 };
                        ([model.center[0], model.center[1] + model.scale[1] * 0.45, z_min + h * 0.78], sw * 0.08, pitch, 0.0)
                    }
                    14 => {
                        let (sw, _) = halo_sim::sim_sin_cos(phase * if is_walking { 5.5 } else if is_talking { 3.1 } else { 1.3 } + 1.4);
                        let pitch = if is_walking { -sw * 0.42 } else if is_talking { -0.28 + sw * 0.34 } else { sw * 0.06 };
                        ([model.center[0], model.center[1] - model.scale[1] * 0.45, z_min + h * 0.78], -sw * 0.08, pitch, 0.0)
                    }
                    15 => {
                        let (sw, _) = halo_sim::sim_sin_cos(phase * 5.5);
                        let pitch = if inst.seated { -1.15 } else if is_walking { -sw * 0.48 } else { 0.0 };
                        ([model.center[0], model.center[1] + model.scale[1] * 0.22, z_min + h * 0.48], 0.0, pitch, 0.0)
                    }
                    16 => {
                        let (sw, _) = halo_sim::sim_sin_cos(phase * 5.5);
                        let pitch = if inst.seated { -1.15 } else if is_walking { sw * 0.48 } else { 0.0 };
                        ([model.center[0], model.center[1] - model.scale[1] * 0.22, z_min + h * 0.48], 0.0, pitch, 0.0)
                    }
                    _ => {
                        let (s1, _) = halo_sim::sim_sin_cos(phase * 11.0);
                        let bob = if is_walking { s1.abs() * 0.03 } else { 0.0 };
                        if bob > 0.001 {
                            let bv = ScePspFVector3 { x: 0.0, y: 0.0, z: bob };
                            sys::sceGumTranslate(&bv);
                        }
                        ([0.0; 3], 0.0, 0.0, 0.0)
                    }
                };
                if rx.abs() > 1e-4 || ry.abs() > 1e-4 || rz.abs() > 1e-4 {
                    let pv = ScePspFVector3 { x: pivot[0], y: pivot[1], z: pivot[2] };
                    let npv = ScePspFVector3 { x: -pivot[0], y: -pivot[1], z: -pivot[2] };
                    sys::sceGumTranslate(&pv);
                    if rz != 0.0 { sys::sceGumRotateZ(rz); }
                    if ry != 0.0 { sys::sceGumRotateY(ry); }
                    if rx != 0.0 { sys::sceGumRotateX(rx); }
                    sys::sceGumTranslate(&npv);
                }
                }
            } else if inst.open_pos > 0.001 && part.leaf_side != 0 && model.door_slide_dist > 0.0 {
                let d = (part.leaf_side as f32) * model.door_slide_dist * inst.open_pos;
                let slide = ScePspFVector3 {
                    x: model.door_slide_axis[0] * d,
                    y: model.door_slide_axis[1] * d,
                    z: model.door_slide_axis[2] * d,
                };
                sys::sceGumTranslate(&slide);
            }
            if (inst.scale - 1.0).abs() > 0.005 {
                let os = ScePspFVector3 { x: inst.scale, y: inst.scale, z: inst.scale };
                sys::sceGumScale(&os);
            }
            let ctr = ScePspFVector3 { x: model.center[0], y: model.center[1], z: model.center[2] };
            let scl = ScePspFVector3 { x: model.scale[0], y: model.scale[1], z: model.scale[2] };
            sys::sceGumTranslate(&ctr);
            sys::sceGumScale(&scl);

            sys::sceGumDrawArray(
                GuPrimitive::Triangles,
                VertexType::TEXTURE_16BIT
                    | VertexType::COLOR_5650
                    | VertexType::VERTEX_16BIT
                    | VertexType::TRANSFORM_3D,
                verts.len() as i32,
                ptr::null_mut(),
                verts.as_ptr() as *const c_void,
            );
            tris_drawn += pt_tris;
        }
    }

    // Draw glowing Cryo Bay look-calibration beacons (`looking_panel_*`, model_index == u16::MAX lens flares)
    if !in_cinematic && world.hs_vm.loaded {
        let mut drew_beacon = false;
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct BVert { color: u32, x: f32, y: f32, z: f32 }
        static mut BEACON_VERTS: [BVert; 12] = [BVert { color: 0, x: 0.0, y: 0.0, z: 0.0 }; 12];
        let pulse = ((world.tick_count / 6) & 1) == 0;
        for pl in placements {
            if pl.model_index != u16::MAX || pl.name_index < 0 || pl.name_index > 9 || (pl.bsp_mask & bsp_bit) == 0 {
                continue;
            }
            let nidx = pl.name_index as u16;
            if !world.hs_vm.is_object_created(nidx) {
                continue;
            }
            let dx = pl.pos[0] - cam_pos[0];
            let dy = pl.pos[1] - cam_pos[1];
            let dz = pl.pos[2] - cam_pos[2];
            if dx * dx + dy * dy + dz * dz > 16.0 * 16.0 {
                continue;
            }
            if !drew_beacon {
                sys::sceGuDisable(GuState::Texture2D);
                sys::sceGuDisable(GuState::CullFace);
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
                sys::sceGuDepthMask(1);
                drew_beacon = true;
            }
            let col = if nidx >= 5 {
                0xFF40_FF60u32
            } else if pulse {
                0xFF60_F8FFu32
            } else {
                0xFFFF_E840u32
            };
            let r = 0.14f32;
            let p0 = pl.pos;
            BEACON_VERTS = [
                BVert { color: col, x: p0[0] - r, y: p0[1], z: p0[2] },
                BVert { color: col, x: p0[0], y: p0[1], z: p0[2] + r },
                BVert { color: col, x: p0[0] + r, y: p0[1], z: p0[2] },
                BVert { color: col, x: p0[0] - r, y: p0[1], z: p0[2] },
                BVert { color: col, x: p0[0] + r, y: p0[1], z: p0[2] },
                BVert { color: col, x: p0[0], y: p0[1], z: p0[2] - r },
                BVert { color: col, x: p0[0], y: p0[1] - r, z: p0[2] },
                BVert { color: col, x: p0[0], y: p0[1], z: p0[2] + r },
                BVert { color: col, x: p0[0], y: p0[1] + r, z: p0[2] },
                BVert { color: col, x: p0[0], y: p0[1] - r, z: p0[2] },
                BVert { color: col, x: p0[0], y: p0[1] + r, z: p0[2] },
                BVert { color: col, x: p0[0], y: p0[1], z: p0[2] - r },
            ];
            sys::sceGumMatrixMode(MatrixMode::Model);
            sys::sceGumLoadIdentity();
            sys::sceGumDrawArray(
                GuPrimitive::Triangles,
                VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                12,
                ptr::null_mut(),
                &raw const BEACON_VERTS as *const c_void,
            );
            tris_drawn += 4;
        }
        if drew_beacon {
            sys::sceGuEnable(GuState::Texture2D);
        }
    }

    sys::sceGuDepthMask(0);
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuDisable(GuState::AlphaTest);
    sys::sceGuEnable(GuState::CullFace);
    sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
    sys::sceGuTexScale(1.0, 1.0);
    sys::sceGumMatrixMode(MatrixMode::Model);
    sys::sceGumLoadIdentity();
    tris_drawn
}

/// Draw the retail Halo CE scenario skybox model (`PROP_KIND_SKY`: Threshold gas giant + Basis moon
/// in `a10` `x10`, or the curving Halo Ring sky dome in `a30`) centered on `cam_pos` with zero depth writes.
pub unsafe fn draw_sky_prop(
    bytes: &[u8],
    cam_pos: [f32; 3],
    preferred_sky_idx: u8,
    target_radius: f32,
    tex_changes: &mut u32,
) -> u32 {
    let Some(hdr) = parse_prop_header(bytes) else {
        return 0;
    };
    let models = prop_models(bytes, hdr);
    let textures = prop_textures(bytes, hdr);
    let placements = prop_placements(bytes, hdr);

    let mut chosen_midx: Option<u16> = None;
    for pl in placements {
        if pl.kind == PROP_KIND_SKY && pl.model_index != u16::MAX {
            if pl.subtype == preferred_sky_idx {
                chosen_midx = Some(pl.model_index);
                break;
            }
            if chosen_midx.is_none() {
                chosen_midx = Some(pl.model_index);
            }
        }
    }
    let Some(midx) = chosen_midx else { return 0 };
    let Some(model) = models.get(midx as usize) else { return 0 };
    let parts = prop_parts(bytes, model);
    if parts.is_empty() {
        return 0;
    }

    let norm_scale = target_radius / model.radius.max(1.0);

    sys::sceGuDisable(GuState::Fog);
    sys::sceGuDisable(GuState::DepthTest);
    sys::sceGuDepthMask(1);
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGuEnable(GuState::Texture2D);
    sys::sceGuTexScale(16.0, 16.0);

    sys::sceGumMatrixMode(MatrixMode::Model);
    sys::sceGumLoadIdentity();
    let wp = ScePspFVector3 { x: cam_pos[0], y: cam_pos[1], z: cam_pos[2] };
    sys::sceGumTranslate(&wp);
    let ns = ScePspFVector3 { x: norm_scale, y: norm_scale, z: norm_scale };
    sys::sceGumScale(&ns);
    let ctr = ScePspFVector3 { x: model.center[0], y: model.center[1], z: model.center[2] };
    let scl = ScePspFVector3 { x: model.scale[0], y: model.scale[1], z: model.scale[2] };
    sys::sceGumTranslate(&ctr);
    sys::sceGumScale(&scl);

    let mut tris = 0u32;
    let mut last_tex: u16 = u16::MAX;
    let mut last_blend: u8 = 0xFF;

    for part in parts {
        let verts = prop_verts(bytes, part);
        let pt_tris = (verts.len() / 3) as u32;
        if pt_tris == 0 {
            continue;
        }
        if part.tex_index != last_tex {
            if let Some(td) = textures.get(part.tex_index as usize) {
                bind_prop_tex(bytes, td);
                *tex_changes += 1;
                last_tex = part.tex_index;
            }
        }
        if part.blend != last_blend {
            match part.blend {
                PROP_BLEND_ALPHA_TEST => {
                    sys::sceGuEnable(GuState::AlphaTest);
                    sys::sceGuAlphaFunc(AlphaFunc::Greater, 0x40, 0xFF);
                    sys::sceGuDisable(GuState::Blend);
                }
                PROP_BLEND_ALPHA_BLEND => {
                    sys::sceGuDisable(GuState::AlphaTest);
                    sys::sceGuEnable(GuState::Blend);
                    sys::sceGuBlendFunc(
                        BlendOp::Add,
                        BlendFactor::SrcAlpha,
                        BlendFactor::OneMinusSrcAlpha,
                        0,
                        0,
                    );
                }
                PROP_BLEND_ADDITIVE => {
                    sys::sceGuDisable(GuState::AlphaTest);
                    sys::sceGuEnable(GuState::Blend);
                    sys::sceGuBlendFunc(
                        BlendOp::Add,
                        BlendFactor::SrcAlpha,
                        BlendFactor::Fix,
                        0,
                        0xFFFF_FFFF,
                    );
                }
                _ => {
                    sys::sceGuDisable(GuState::AlphaTest);
                    sys::sceGuDisable(GuState::Blend);
                }
            }
            last_blend = part.blend;
        }

        sys::sceGumDrawArray(
            GuPrimitive::Triangles,
            VertexType::TEXTURE_16BIT
                | VertexType::COLOR_5650
                | VertexType::VERTEX_16BIT
                | VertexType::TRANSFORM_3D,
            verts.len() as i32,
            ptr::null_mut(),
            verts.as_ptr() as *const c_void,
        );
        tris += pt_tris;
    }

    sys::sceGuDisable(GuState::AlphaTest);
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuTexScale(1.0, 1.0);
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuDepthMask(0);
    sys::sceGuEnable(GuState::CullFace);
    tris
}
