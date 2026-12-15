//! Read each installed multiplayer pack once before opening WLAN. Keep only
//! Catalog for the menu visit. No pack reads in the lobby or network tick.
use core::mem::size_of;
use halo_net::lobby::{Manifest, Maps, Map, Capabilities, SIMULATION_REVISION};
use pack_format::{
    campaign::mission_by_id,
    slayer::{self, Fingerprint},
    prop_pack::{self, PackObjectName, PackPropModel, PackPropPlacement, PackPropTex, PropPackHeader},
    PackCluster, PackCollisionHeader, PackModel, PackModelTexture, PackTexture,
};
use psp::sys::{self, IoOpenFlags, IoWhence};

const PACKS: [&str; 3] = ["bsp0.hpak", "shared.hpak", "props.hpak"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Scratch,
    Open(i32),
    Size,
    Read(i32),
    Header,
    Starts(slayer::Error),
    Close(i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Problem {
    pub file: &'static str,
    pub reason: Failure,
}

type Digest = Result<u32, Problem>;

pub struct Catalog {
    pub maps: Maps<Digest>,
}

impl Catalog {
    /// Borrow existing aligned staging space during preflight. Never reuse
    /// a live map slot. A problem with one installation leaves the other usable.
    pub fn prepare(scratch: &mut [u8]) -> Self {
        Self {
            maps: Maps::from_fn(|map| fingerprint(map, scratch)),
        }
    }

    pub fn manifest(&self) -> Manifest {
        Manifest {
            simulation: SIMULATION_REVISION,
            maps: self.maps.map(|result| result.unwrap_or(0)),
            // Initial network capability is two humans in free-for-all.
            capabilities: Capabilities::DUEL,
        }
    }
}

// Hash each file once. Frame the three full-file hashes with their names,
// lengths and map ID. Retain only the resulting compatibility digest.
fn fingerprint(map: Map, scratch: &mut [u8]) -> Digest {
    let id = map as u8;
    let mut hash = Fingerprint::EMPTY.extend(&[id]);
    let mut buf = [0; 96];
    for file in PACKS {
        let path = crate::build_mission_path(mission_by_id(id).code, file, &mut buf);
        let (size, digest) = read_pack(path, file, id, scratch)
            .map_err(|reason| Problem { file, reason })?;
        hash = hash.extend(file.as_bytes()).extend(&size.to_le_bytes()).extend(&digest.to_le_bytes());
    }
    Ok(hash.value().max(1)) // Zero means unavailable in the lobby protocol.
}

fn read_pack(path: &[u8], file: &str, id: u8, scratch: &mut [u8]) -> Result<(u32, u32), Failure> {
    if scratch.len() < size_of::<PropPackHeader>().max(slayer::TAIL_BYTES)
        || scratch.as_ptr() as usize % 4 != 0 {
        return Err(Failure::Scratch);
    }
    let fd = unsafe { sys::sceIoOpen(path.as_ptr(), IoOpenFlags::RD_ONLY, 0) };
    if fd.0 < 0 { return Err(Failure::Open(fd.0)); }
    let result = (|| {
        let size = unsafe { sys::sceIoLseek(fd, 0, IoWhence::End) };
        // Match the maximum BSP, shared and prop allocations for this build.
        let cap = match file {
            "bsp0.hpak" => 7 * 1024 * 1024,
            "shared.hpak" => 3200 * 1024,
            _ => 9216 * 1024,
        };
        if size <= 0 || size > cap || unsafe { sys::sceIoLseek(fd, 0, IoWhence::Set) } != 0 {
            return Err(Failure::Size);
        }
        let read_exact = |dst: &mut [u8]| -> Result<(), Failure> {
            let mut got = 0;
            while got < dst.len() {
                let n = unsafe {
                    sys::sceIoRead(fd, dst[got..].as_mut_ptr().cast(), (dst.len() - got) as u32)
                };
                if n <= 0 || n as usize > dst.len() - got { return Err(Failure::Read(n)); }
                got += n as usize;
            }
            Ok(())
        };
        let is_bsp = file == "bsp0.hpak";
        let body = if is_bsp {
            (size as usize).checked_sub(slayer::TAIL_BYTES).filter(|&len| len > 0)
                .ok_or(Failure::Starts(slayer::Error::Missing))?
        } else {
            size as usize
        };
        let mut hash = Fingerprint::EMPTY;
        let mut remaining = body;
        while remaining > 0 {
            let count = remaining.min(scratch.len()).min(32 * 1024);
            let bytes = &mut scratch[..count];
            read_exact(bytes)?;
            if remaining == body && !valid_header(file, bytes, body) {
                return Err(Failure::Header);
            }
            hash = hash.extend(bytes);
            remaining -= count;
        }
        if is_bsp {
            let tail = &mut scratch[..slayer::TAIL_BYTES];
            read_exact(tail)?;
            slayer::verify_tail(id, body, hash, tail).map_err(Failure::Starts)?;
            hash = hash.extend(tail);
        }
        Ok((size as u32, hash.value()))
    })();
    let closed = unsafe { sys::sceIoClose(fd) };
    if closed < 0 && result.is_ok() { return Err(Failure::Close(closed)); }
    result
}

// Reject bad versions and truncated top-level tables during preflight.
// The mission loader still performs the full validation before using a pack.
fn valid_header(file: &str, bytes: &[u8], len: usize) -> bool {
    fn fits<T>(len: usize, offset: u32, count: u32) -> bool {
        count == 0 || (offset != 0 && offset as usize <= len
            && count as usize <= (len - offset as usize) / size_of::<T>())
    }
    match file {
        "bsp0.hpak" => pack_format::parse_header(bytes).is_some_and(|h| {
            h.cluster_count > 0 && fits::<PackCluster>(len, h.clusters_offset, h.cluster_count)
                && fits::<PackTexture>(len, h.textures_offset, h.texture_count)
                && fits::<PackCollisionHeader>(len, h.collision_offset, 1)
        }),
        "shared.hpak" => pack_format::parse_shared_header(bytes).is_some_and(|h| {
            h.model_count > 0 && fits::<PackModel>(len, h.models_offset, h.model_count)
                && fits::<PackModelTexture>(len, h.textures_offset, h.texture_count)
        }),
        "props.hpak" => prop_pack::parse_prop_header(bytes).is_some_and(|h| {
            fits::<PackPropModel>(len, h.models_off, h.model_count)
                && fits::<PackPropTex>(len, h.tex_off, h.tex_count)
                && fits::<PackPropPlacement>(len, h.placements_off, h.placement_count)
                && fits::<PackObjectName>(len, h.names_off, h.name_count)
        }),
        _ => false,
    }
}
