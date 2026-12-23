//! Pure-Rust, zero-dependency reader for original Xbox ISO / XISO (XDVDFS) images.
//!
//! Supports both raw/trimmed XISO images (volume descriptor at offset `0x10000`) and
//! full-disc Redump-style Xbox DVD images (game partition offsets such as `0x18300000`).
//! Only reads directory tables and streams requested `.map` files straight out of the
//! user's own legal backup — no external `extract-xiso` tool required.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

pub const SECTOR_SIZE: u64 = 2048;
const XISO_MAGIC: &[u8; 20] = b"MICROSOFT*XBOX*MEDIA";
const VOL_DESC_SECTOR: u64 = 32;

/// Common byte offsets where the Xbox XDVDFS game partition begins inside `.iso`/`.xiso` files.
const CANDIDATE_PARTITIONS: &[u64] = &[
    0x0000_0000, // Raw XISO (extract-xiso / trimmed)
    0x1830_0000, // Standard Redump Xbox XGD1 game partition
    0x0FD9_0000, // Alternate XGD2 partition offset
    0x0208_0000, // Rare padded variant
    0x0020_8000, // Alternate XGD3-style offset
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IsoEntry {
    /// Full path inside the ISO using `/` separators (e.g., `maps/bloodgulch.map`).
    pub path: String,
    /// File name without directory (e.g., `bloodgulch.map`).
    pub name: String,
    /// Start sector relative to the XDVDFS partition base.
    pub start_sector: u32,
    /// File size in bytes.
    pub size: u32,
}

impl IsoEntry {
    /// Lowercase file stem without `.map` extension, if this entry is a `.map` file.
    pub fn map_stem(&self) -> Option<String> {
        let lower = self.name.to_ascii_lowercase();
        lower.strip_suffix(".map").map(|s| s.to_string())
    }
}

pub struct XisoReader {
    file: File,
    partition_base: u64,
    root_sector: u32,
    root_size: u32,
}

impl XisoReader {
    /// Open an original Xbox `.iso` or `.xiso` file and locate its XDVDFS volume descriptor.
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut file = File::open(path)
            .map_err(|e| format!("Could not open {}: {}", path.display(), e))?;
        let file_len = file
            .metadata()
            .map_err(|e| format!("Could not read size of {}: {}", path.display(), e))?
            .len();

        let mut magic_buf = [0u8; 20];
        let mut tail_buf = [0u8; 20];
        let mut header_meta = [0u8; 8];

        for &base in CANDIDATE_PARTITIONS {
            let desc_off = base.saturating_add(VOL_DESC_SECTOR * SECTOR_SIZE);
            if desc_off.saturating_add(SECTOR_SIZE) > file_len {
                continue;
            }
            if file.seek(SeekFrom::Start(desc_off)).is_err() {
                continue;
            }
            if file.read_exact(&mut magic_buf).is_err() {
                continue;
            }
            if &magic_buf != XISO_MAGIC {
                continue;
            }
            if file.read_exact(&mut header_meta).is_err() {
                continue;
            }
            if file.seek(SeekFrom::Start(desc_off + 0x7EC)).is_err() {
                continue;
            }
            if file.read_exact(&mut tail_buf).is_err() || &tail_buf != XISO_MAGIC {
                continue;
            }
            let root_sector = u32::from_le_bytes([
                header_meta[0],
                header_meta[1],
                header_meta[2],
                header_meta[3],
            ]);
            let root_size = u32::from_le_bytes([
                header_meta[4],
                header_meta[5],
                header_meta[6],
                header_meta[7],
            ]);
            if root_size == 0 || root_size > 32 * 1024 * 1024 {
                continue;
            }
            return Ok(Self {
                file,
                partition_base: base,
                root_sector,
                root_size,
            });
        }

        Err(format!(
            "{} is not a recognized original Xbox Halo ISO/XISO (missing MICROSOFT*XBOX*MEDIA header).",
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string())
        ))
    }

    pub fn partition_base(&self) -> u64 {
        self.partition_base
    }

    /// List all `.map` files anywhere inside the ISO image.
    pub fn list_maps(&mut self) -> Result<Vec<IsoEntry>, String> {
        let mut all = Vec::new();
        self.walk_dir(self.root_sector, self.root_size, "", 0, &mut all)?;
        Ok(all
            .into_iter()
            .filter(|e| e.name.to_ascii_lowercase().ends_with(".map"))
            .collect())
    }

    /// Read and validate the first 2048-byte Halo map header directly inside the ISO.
    /// Returns the map version (expected `5` for original Xbox Halo CE).
    pub fn read_map_version(&mut self, entry: &IsoEntry) -> Result<u32, String> {
        if entry.size < 2048 {
            return Err("file is too small to be a Halo map".to_string());
        }
        let off = self
            .partition_base
            .checked_add((entry.start_sector as u64) * SECTOR_SIZE)
            .ok_or_else(|| "ISO sector offset overflow".to_string())?;
        self.file
            .seek(SeekFrom::Start(off))
            .map_err(|e| format!("seek failed: {}", e))?;
        let mut hdr = [0u8; 8];
        self.file
            .read_exact(&mut hdr)
            .map_err(|e| format!("read failed: {}", e))?;
        if &hdr[0..4] != b"daeh" {
            return Err("not a Halo map file (missing header signature)".to_string());
        }
        Ok(u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]))
    }

    /// Stream a single file out of the ISO to `dest` using a 64 KiB buffer.
    pub fn extract_file(&mut self, entry: &IsoEntry, dest: &Path) -> Result<(), String> {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create {}: {}", parent.display(), e))?;
        }
        let off = self
            .partition_base
            .checked_add((entry.start_sector as u64) * SECTOR_SIZE)
            .ok_or_else(|| "ISO sector offset overflow".to_string())?;
        self.file
            .seek(SeekFrom::Start(off))
            .map_err(|e| format!("Seek failed for {}: {}", entry.path, e))?;
        let mut out = File::create(dest)
            .map_err(|e| format!("Could not create {}: {}", dest.display(), e))?;
        let mut remaining = entry.size as u64;
        let mut buf = vec![0u8; 64 * 1024];
        while remaining > 0 {
            let chunk = remaining.min(buf.len() as u64) as usize;
            self.file
                .read_exact(&mut buf[..chunk])
                .map_err(|e| format!("Read failed for {}: {}", entry.path, e))?;
            out.write_all(&buf[..chunk])
                .map_err(|e| format!("Write failed for {}: {}", dest.display(), e))?;
            remaining -= chunk as u64;
        }
        Ok(())
    }

    fn walk_dir(
        &mut self,
        dir_sector: u32,
        dir_size: u32,
        prefix: &str,
        depth: usize,
        out: &mut Vec<IsoEntry>,
    ) -> Result<(), String> {
        if depth > 16 {
            return Err("ISO directory nesting exceeded maximum depth".to_string());
        }
        if dir_size == 0 {
            return Ok(());
        }
        if dir_size > 32 * 1024 * 1024 {
            return Err("ISO directory table is unexpectedly large".to_string());
        }
        let off = self
            .partition_base
            .checked_add((dir_sector as u64) * SECTOR_SIZE)
            .ok_or_else(|| "ISO directory offset overflow".to_string())?;
        self.file
            .seek(SeekFrom::Start(off))
            .map_err(|e| format!("Seek failed reading ISO directory: {}", e))?;
        let mut table = vec![0u8; dir_size as usize];
        self.file
            .read_exact(&mut table)
            .map_err(|e| format!("Read failed reading ISO directory: {}", e))?;

        let mut stack = vec![0usize];
        let mut visited = std::collections::HashSet::new();
        while let Some(node_off) = stack.pop() {
            if node_off.saturating_add(14) > table.len() || !visited.insert(node_off) {
                continue;
            }
            let left = u16::from_le_bytes([table[node_off], table[node_off + 1]]);
            let right = u16::from_le_bytes([table[node_off + 2], table[node_off + 3]]);
            if left == 0xFFFF && right == 0xFFFF {
                continue;
            }
            let start_sector = u32::from_le_bytes([
                table[node_off + 4],
                table[node_off + 5],
                table[node_off + 6],
                table[node_off + 7],
            ]);
            let file_size = u32::from_le_bytes([
                table[node_off + 8],
                table[node_off + 9],
                table[node_off + 10],
                table[node_off + 11],
            ]);
            let attrs = table[node_off + 12];
            let name_len = table[node_off + 13] as usize;
            if name_len == 0 || node_off + 14 + name_len > table.len() {
                continue;
            }
            let name = String::from_utf8_lossy(&table[node_off + 14..node_off + 14 + name_len])
                .into_owned();
            let full = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{}/{}", prefix, name)
            };

            if (attrs & 0x10) != 0 {
                if name != "." && name != ".." {
                    self.walk_dir(start_sector, file_size, &full, depth + 1, out)?;
                }
            } else {
                out.push(IsoEntry {
                    path: full,
                    name,
                    start_sector,
                    size: file_size,
                });
            }

            if right != 0 && right != 0xFFFF {
                stack.push((right as usize) * 4);
            }
            if left != 0 && left != 0xFFFF {
                stack.push((left as usize) * 4);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_entry(buf: &mut Vec<u8>, left: u16, right: u16, sector: u32, size: u32, attrs: u8, name: &str) -> u16 {
        let off = (buf.len() / 4) as u16;
        buf.extend_from_slice(&left.to_le_bytes());
        buf.extend_from_slice(&right.to_le_bytes());
        buf.extend_from_slice(&sector.to_le_bytes());
        buf.extend_from_slice(&size.to_le_bytes());
        buf.push(attrs);
        buf.push(name.len() as u8);
        buf.extend_from_slice(name.as_bytes());
        while buf.len() % 4 != 0 {
            buf.push(0xFF);
        }
        off
    }

    #[test]
    fn reads_synthetic_xiso_nested_maps_and_validates_versions() {
        let tmp = std::env::temp_dir().join(format!("halo_xiso_test_{}.iso", std::process::id()));
        let mut img = vec![0u8; 40 * SECTOR_SIZE as usize];

        // Put two fake Halo maps at sectors 35 and 37
        let mut map_v5 = vec![0xABu8; 2048];
        map_v5[0..4].copy_from_slice(b"daeh");
        map_v5[4..8].copy_from_slice(&5u32.to_le_bytes());
        img[35 * 2048..35 * 2048 + 2048].copy_from_slice(&map_v5);

        let mut map_v7 = vec![0xCDu8; 2048];
        map_v7[0..4].copy_from_slice(b"daeh");
        map_v7[4..8].copy_from_slice(&7u32.to_le_bytes());
        img[37 * 2048..37 * 2048 + 2048].copy_from_slice(&map_v7);

        // Subdir `maps/` at sector 34 with a BST containing `bloodgulch.map` (root) and `ui.map` (right)
        let mut sub_dir = Vec::new();
        let _root_idx = write_entry(&mut sub_dir, 0, 0, 35, 2048, 0x20, "bloodgulch.map");
        let ui_idx = write_entry(&mut sub_dir, 0, 0, 37, 2048, 0x20, "ui.map");
        sub_dir[2..4].copy_from_slice(&ui_idx.to_le_bytes());
        img[34 * 2048..34 * 2048 + sub_dir.len()].copy_from_slice(&sub_dir);

        // Root dir at sector 33 containing `maps` dir
        let mut root_dir = Vec::new();
        write_entry(&mut root_dir, 0, 0, 34, sub_dir.len() as u32, 0x10, "maps");
        img[33 * 2048..33 * 2048 + root_dir.len()].copy_from_slice(&root_dir);

        // Volume descriptor at sector 32
        let vd = 32 * 2048;
        img[vd..vd + 20].copy_from_slice(XISO_MAGIC);
        img[vd + 20..vd + 24].copy_from_slice(&33u32.to_le_bytes());
        img[vd + 24..vd + 28].copy_from_slice(&(root_dir.len() as u32).to_le_bytes());
        img[vd + 0x7EC..vd + 0x7EC + 20].copy_from_slice(XISO_MAGIC);

        fs::write(&tmp, &img).unwrap();

        let mut reader = XisoReader::open(&tmp).expect("open xiso");
        let maps = reader.list_maps().expect("list maps");
        assert_eq!(maps.len(), 2);
        let bg = maps.iter().find(|m| m.name == "bloodgulch.map").unwrap();
        let ui = maps.iter().find(|m| m.name == "ui.map").unwrap();
        assert_eq!(reader.read_map_version(bg).unwrap(), 5);
        assert_eq!(reader.read_map_version(ui).unwrap(), 7);

        let extracted = std::env::temp_dir().join(format!("halo_xiso_bg_{}.map", std::process::id()));
        reader.extract_file(bg, &extracted).expect("extract");
        assert_eq!(fs::read(&extracted).unwrap(), map_v5);

        let _ = fs::remove_file(&tmp);
        let _ = fs::remove_file(&extracted);
    }
}
