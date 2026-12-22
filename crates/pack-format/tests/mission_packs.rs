use pack_format::*;

#[test]
fn validate_installed_mission_data() {
    let Some(dir) = std::env::var_os("HALO_TEST_PACKS") else { return };
    for name in ["a10", "a30", "b30", "bloodgulch", "beavercreek", "hangemhigh", "chillout", "wizard", "damnation"] {
        let base = std::path::Path::new(&dir).join(name);
        if !base.exists() && name.len() > 3 { continue; }
        let mut count = 0;
        for file in std::fs::read_dir(&base).unwrap() {
            let path = file.unwrap().path();
            if !path.file_name().unwrap().to_string_lossy().starts_with("bsp")
                || path.extension().is_none_or(|e| e != "hpak") {
                continue;
            }
            let mut bytes = std::fs::read(&path).unwrap();
            let h = *validate_bsp(&bytes).unwrap_or_else(|reason| panic!("{path:?} {reason}"));
            assert!(h.collision_offset != 0, "{path:?}");
            count += 1;
            if let Some(t) = pack_textures(&bytes, &h).unwrap().first() {
                let mut damaged = *t;
                damaged.pixels_offset = u32::MAX - 15;
                let at = h.textures_offset as usize;
                bytes[at..at + size_of::<PackTexture>()].copy_from_slice(bytemuck::bytes_of(&damaged));
                assert_eq!(validate_bsp(&bytes).unwrap_err(), "INVALID BSP TEXELS");
            }
        }
        assert!(count > 0);
        if name.len() == 3 {
            let b = std::fs::read(base.join("shared.hpak")).unwrap();
            let hdr = parse_shared_header(&b).unwrap();
            assert!(valid_scenario_groups(&b, hdr, 256));
            assert!(!valid_scenario_groups(&b, hdr, 0));
        }
    }
}

#[test]
fn a_header_alone_cannot_publish_a_streamed_section() {
    let mut h = PackHeader {
        magic: PACK_MAGIC, version: PACK_VERSION, cluster_count: 0, clusters_offset: 0,
        texture_count: 0, textures_offset: 0, visibility_offset: 0, collision_offset: 0,
        far_tiles_offset: 0, pathfinding_offset: 0,
    };
    assert_eq!(validate_bsp(bytemuck::bytes_of(&h)).unwrap_err(), "INVALID BSP COLLISION");
    h.collision_offset = u32::MAX - 3;
    assert_eq!(validate_bsp(bytemuck::bytes_of(&h)).unwrap_err(), "INVALID BSP COLLISION");
    h.far_tiles_offset = u32::MAX - 3;
    assert_eq!(validate_bsp(bytemuck::bytes_of(&h)).unwrap_err(), "INVALID BSP TILES");
    h.cluster_count = u32::MAX;
    assert_eq!(validate_bsp(bytemuck::bytes_of(&h)).unwrap_err(), "INVALID BSP CLUSTERS");
    h.texture_count = 1;
    assert_eq!(validate_bsp(bytemuck::bytes_of(&h)).unwrap_err(), "INVALID BSP TEXTURES");
}
