//! Network Slayer extension to BSP 0. The base HPAK and its offsets stay
//! unchanged. A fixed tail lets the PSP check the last chunk in its existing
//! preflight buffer and stream the rest of the file exactly once.
//!
//! v1, little endian: magic, version, mission, BSP, count, base byte length,
//! 32 padded rows of (x, y, z, facing), then FNV-1a over everything preceding
//! the checksum, including the base BSP. This checks compatibility, not trust.
use crate::campaign::{MpMatchConfig, SlayerStart};

const MAGIC: [u8; 4] = *b"SLYR";
const VERSION: u8 = 1;
const ROW_BYTES: usize = 16;
const ROWS: usize = 12;
pub const MAX_STARTS: usize = 32;
const CHECKSUM: usize = ROWS + MAX_STARTS * ROW_BYTES;
pub const TAIL_BYTES: usize = CHECKSUM + 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Missing,
    Version,
    WrongMap,
    Length,
    Count,
    Row,
    Checksum,
}

#[derive(Clone, Copy)]
pub struct Fingerprint(u32);

impl Fingerprint {
    pub const EMPTY: Self = Self(0x811c_9dc5);

    pub fn extend(mut self, bytes: &[u8]) -> Self {
        for &byte in bytes {
            self.0 = (self.0 ^ byte as u32).wrapping_mul(0x0100_0193);
        }
        self
    }

    pub fn value(self) -> u32 { self.0 }
}

/// Canonical order for the current handheld HPAK installation. Preflight
/// and the incremental check of the loaded bytes must frame files identically.
pub const FILES: [&str; 3] = ["bsp0.hpak", "shared.hpak", "props.hpak"];

pub fn map_digest(mission: u8, files: [(u32, u32); 3]) -> u32 {
    let mut hash = Fingerprint::EMPTY.extend(&[mission]);
    for (name, (size, digest)) in FILES.into_iter().zip(files) {
        hash = hash.extend(name.as_bytes()).extend(&size.to_le_bytes()).extend(&digest.to_le_bytes());
    }
    hash.value().max(1)
}

/// Verify the actual staged bytes without another card read or a second
/// copy. Continue pumping the network between calls. The caller must still
/// validate the loaded geometry and construct the duel before reporting success.
pub struct MapCheck<'a> {
    mission: u8,
    files: [&'a [u8]; 3],
    digests: [(u32, u32); 3],
    index: usize,
    offset: usize,
    hash: Fingerprint,
    base_hash: Option<Fingerprint>,
}

impl<'a> MapCheck<'a> {
    pub const CHUNK: usize = 16 * 1024;

    pub fn new(mission: u8, bsp: &'a [u8], shared: &'a [u8], props: &'a [u8]) -> Option<Self> {
        let files = [bsp, shared, props];
        if !MpMatchConfig::is_networkable_mission(mission)
            || files.iter().any(|bytes| bytes.is_empty() || bytes.len() > u32::MAX as usize) {
            return None;
        }
        Some(Self {
            mission, files, digests: [(0, 0); 3], index: 0, offset: 0, hash: Fingerprint::EMPTY,
            base_hash: None,
        })
    }

    pub fn step(&mut self) -> Option<u32> {
        if let Some(file) = self.files.get(self.index) {
            let end = self.offset.saturating_add(Self::CHUNK).min(file.len());
            // Save the hash at the exact end of the geometry, even when
            // the Slayer tail straddles two chunks. No second full BSP pass.
            if self.index == 0 {
                let at = file.len().saturating_sub(TAIL_BYTES);
                if self.offset < at && at <= end {
                    self.hash = self.hash.extend(&file[self.offset..at]);
                    self.base_hash = Some(self.hash);
                    self.offset = at;
                }
            }
            self.hash = self.hash.extend(&file[self.offset..end]);
            self.offset = end;
            if end == file.len() {
                self.digests[self.index] = (end as u32, self.hash.value());
                self.index += 1;
                self.offset = 0;
                self.hash = Fingerprint::EMPTY;
            }
        }
        (self.index == self.files.len()).then(|| map_digest(self.mission, self.digests))
    }

    pub fn checked_bsp(&self) -> Result<(&'a [u8], Table<'a>), Error> {
        if self.index != self.files.len() { return Err(Error::Length); }
        let hash = self.base_hash.ok_or(Error::Missing)?;
        let bsp = self.files[0];
        let (base, tail) = bsp.split_at(bsp.len() - TAIL_BYTES);
        Ok((base, verify_tail(self.mission, base.len(), hash, tail)?))
    }
}

/// Rows are decoded by value so the asset need not be aligned for float loads.
#[derive(Debug)]
pub struct Table<'a>(&'a [u8]);

impl Table<'_> {
    pub fn iter(&self) -> impl ExactSizeIterator<Item = SlayerStart> + '_ {
        self.0.chunks_exact(ROW_BYTES).map(|row| {
            let word = |i: usize| f32::from_le_bytes(row[i..i + 4].try_into().unwrap());
            SlayerStart { position: [word(0), word(4), word(8)], facing: word(12) }
        })
    }
}

fn check_rows(table: &Table<'_>) -> Result<(), Error> {
    let mut rows = table.iter();
    let first = rows.next().ok_or(Error::Count)?;
    let mut distinct = false;
    for row in core::iter::once(first).chain(rows) {
        if !row.position.into_iter().all(f32::is_finite) || !row.facing.is_finite()
            || row.facing.abs() > core::f32::consts::TAU {
            return Err(Error::Row);
        }
        distinct |= row.position != first.position;
    }
    if !distinct { return Err(Error::Row); }
    Ok(())
}

/// Called after the base BSP has been hashed by the streaming reader.
pub fn verify_tail(
    mission: u8, base_bytes: usize, base_hash: Fingerprint, tail: &[u8],
) -> Result<Table<'_>, Error> {
    if tail.len() != TAIL_BYTES || tail[..4] != MAGIC { return Err(Error::Missing); }
    if tail[4] != VERSION { return Err(Error::Version); }
    if !MpMatchConfig::is_networkable_mission(mission) || tail[5] != mission || tail[6] != 0 {
        return Err(Error::WrongMap);
    }
    if base_bytes == 0 || base_bytes != u32::from_le_bytes(tail[8..12].try_into().unwrap()) as usize {
        return Err(Error::Length);
    }
    let count = tail[7] as usize;
    if !(2..=MAX_STARTS).contains(&count) { return Err(Error::Count); }
    if base_hash.extend(&tail[..CHECKSUM]).value().to_le_bytes() != tail[CHECKSUM..] {
        return Err(Error::Checksum);
    }
    let end = ROWS + count * ROW_BYTES;
    if tail[end..CHECKSUM].iter().any(|&byte| byte != 0) { return Err(Error::Row); }
    let table = Table(&tail[ROWS..end]);
    check_rows(&table)?;
    Ok(table)
}

/// Return the base separately so legacy offset validation cannot address the tail.
pub fn split(mission: u8, pack: &[u8]) -> Result<(&[u8], Table<'_>), Error> {
    let at = pack.len().checked_sub(TAIL_BYTES).ok_or(Error::Missing)?;
    let (base, tail) = pack.split_at(at);
    let table = verify_tail(mission, at, Fingerprint::EMPTY.extend(base), tail)?;
    Ok((base, table))
}

pub fn encode(mission: u8, base: &[u8], rows: &[SlayerStart]) -> Result<[u8; TAIL_BYTES], Error> {
    if !MpMatchConfig::is_networkable_mission(mission) { return Err(Error::WrongMap); }
    if !(2..=MAX_STARTS).contains(&rows.len()) { return Err(Error::Count); }
    let size = u32::try_from(base.len()).map_err(|_| Error::Length)?;
    if size == 0 { return Err(Error::Length); }
    let mut tail = [0; TAIL_BYTES];
    tail[..4].copy_from_slice(&MAGIC);
    tail[4..8].copy_from_slice(&[VERSION, mission, 0, rows.len() as u8]);
    tail[8..12].copy_from_slice(&size.to_le_bytes());
    let end = ROWS + rows.len() * ROW_BYTES;
    for (dst, row) in tail[ROWS..end].chunks_exact_mut(ROW_BYTES).zip(rows) {
        let [x, y, z] = row.position;
        for (bytes, value) in dst.chunks_exact_mut(4).zip([x, y, z, row.facing]) {
            bytes.copy_from_slice(&value.to_le_bytes());
        }
    }
    check_rows(&Table(&tail[ROWS..end]))?;
    let hash = Fingerprint::EMPTY.extend(base).extend(&tail[..CHECKSUM]);
    tail[CHECKSUM..].copy_from_slice(&hash.value().to_le_bytes());
    Ok(tail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::campaign::BATTLE_CREEK_MISSION_ID as MAP;

    const A: SlayerStart = SlayerStart { position: [-4., 1., 0.5], facing: 1.25 };
    const B: SlayerStart = SlayerStart { position: [4., 1., 0.5], facing: -1.25 };

    #[test]
    fn mp08a_layout_is_little_endian_and_works_at_an_unaligned_offset() {
        let mut bytes = [0u8; 3 + TAIL_BYTES];
        bytes[..3].copy_from_slice(b"abc");
        let tail = encode(MAP, &bytes[..3], &[A, B]).unwrap();
        assert_eq!(TAIL_BYTES, 528);
        assert_eq!(&tail[..12], b"SLYR\x01\x0b\x00\x02\x03\0\0\0");
        assert_eq!(&tail[12..16], &[0, 0, 128, 192]);
        assert_eq!(&tail[24..28], &[0, 0, 160, 63]);
        assert!(tail[44..CHECKSUM].iter().all(|&v| v == 0));
        bytes[3..].copy_from_slice(&tail);
        assert!(split(MAP, &bytes).unwrap().1.iter().eq([A, B]));
        for len in 0..bytes.len() {
            assert!(split(MAP, &bytes[..len]).is_err());
        }
    }

    #[test]
    fn mp08a_bad_rows_counts_and_noncanonical_padding_are_rejected() {
        let base = b"HPAK";
        assert_eq!(encode(MAP, base, &[A]), Err(Error::Count));
        assert_eq!(encode(MAP, base, &[A; MAX_STARTS + 1]), Err(Error::Count));
        assert_eq!(encode(MAP, base, &[A, A]), Err(Error::Row));
        assert_eq!(encode(0, base, &[A, B]), Err(Error::WrongMap));
        let mut rows = [A; MAX_STARTS];
        rows[MAX_STARTS - 1] = B;
        let hash = Fingerprint::EMPTY.extend(base);
        let full = encode(MAP, base, &rows).unwrap();
        assert!(verify_tail(MAP, base.len(), hash, &full).unwrap().iter().eq(rows));
        for (offset, word) in [(12, f32::NAN), (24, f32::INFINITY), (24, 100.), (44, 1.)] {
            let mut bad = encode(MAP, base, &[A, B]).unwrap();
            bad[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
            // Recompute the checksum to exercise the decoder's semantic checks.
            let digest = hash.extend(&bad[..CHECKSUM]).value();
            bad[CHECKSUM..].copy_from_slice(&digest.to_le_bytes());
            assert_eq!(verify_tail(MAP, base.len(), hash, &bad).unwrap_err(), Error::Row);
        }
    }
}
