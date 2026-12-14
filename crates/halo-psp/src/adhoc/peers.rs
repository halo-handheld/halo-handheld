//! Candidates for an explicit host choice after joining a group. A group
//! BSSID, a nickname, and enumeration order are all insufficient to pick one.
use super::{checked, sys, Error, Radio, Result, PORT};
use halo_menu::lobby::protocol::{Endpoint, CONTACT_TIMEOUT_MS};

// The pinned rust-psp PeerInfo ends in a u32. Firmware writes a u64 at
// offset 144. Use the PSP wire layout even on a 64-bit test host.
const RECORD: usize = 152;
const LIMIT: usize = 8;
#[repr(align(8))]
struct Records([u8; RECORD * (LIMIT + 1)]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub endpoint: Endpoint,
    label: [u8; 16],
}

impl Candidate {
    pub fn nickname(&self) -> &str {
        let end = self.label.iter().position(|&b| b == 0).unwrap_or(self.label.len());
        core::str::from_utf8(&self.label[..end]).unwrap_or("").trim()
    }
}

pub struct Candidates {
    entries: [Candidate; LIMIT],
    count: usize,
}

impl Candidates {
    pub fn entries(&self) -> &[Candidate] { &self.entries[..self.count] }
}

impl Radio {
    /// Refresh on the room browser's cadence, then recheck the selected MAC
    /// at handoff to Link. Never reuse an index from an older list.
    pub fn peers(&self) -> Result<Candidates> {
        let stack = self.stack.as_ref().ok_or(Error::Closed)?;
        if stack.socket.is_none() { return Err(Error::Closed); }
        stack.event()?;
        let mut buf = Records([0; RECORD * (LIMIT + 1)]);
        let mut bytes = buf.0.len() as i32;
        checked("peers", unsafe {
            sys::sceNetAdhocctlGetPeerList(&mut bytes, buf.0.as_mut_ptr().cast())
        })?;
        // One extra record detects truncation before accepting a partial list.
        if bytes < 0 || bytes as usize > LIMIT * RECORD || bytes as usize % RECORD != 0 {
            return Err(Error::BadPeers);
        }
        let now = unsafe { sys::sceKernelGetSystemTimeWide() } as u64;
        let mut out = Candidates {
            entries: [Candidate { endpoint: Endpoint { mac: [0; 6], port: PORT }, label: [0; 16] }; LIMIT],
            count: 0,
        };
        let data = &buf.0[..bytes as usize];
        let mut offset = 0;
        let mut visited = 0u16;
        for _ in 0..data.len() / RECORD {
            if offset >= data.len() || offset % RECORD != 0 { return Err(Error::BadPeers); }
            let bit = 1 << (offset / RECORD);
            if visited & bit != 0 { return Err(Error::BadPeers); }
            visited |= bit;
            let row = &data[offset..offset + RECORD];
            let next = u32::from_le_bytes(row[..4].try_into().unwrap());
            let mac = row[132..138].try_into().unwrap();
            let seen = u64::from_le_bytes(row[144..152].try_into().unwrap());
            // Check the address as an offset. Never follow a firmware pointer.
            offset = if next == 0 { data.len() } else {
                next.wrapping_sub(data.as_ptr() as u32) as usize
            };
            if next != 0 && offset >= data.len() { return Err(Error::BadPeers); }
            let endpoint = Endpoint { mac, port: PORT };
            if !stack.remote(endpoint) || seen == 0
                || now.wrapping_sub(seen) >= CONTACT_TIMEOUT_MS as u64 * 1000
                || data.chunks_exact(RECORD).filter(|r| r[132..138] == mac).count() != 1
            {
                continue;
            }
            let mut label = [0; 16];
            for (dst, &c) in label.iter_mut().zip(&row[4..132]) {
                if c == 0 { break; }
                *dst = if (32..=126).contains(&c) { c } else { b'?' };
            }
            out.entries[out.count] = Candidate { endpoint, label };
            out.count += 1;
        }
        if offset != data.len() { return Err(Error::BadPeers); }
        Ok(out)
    }
}
