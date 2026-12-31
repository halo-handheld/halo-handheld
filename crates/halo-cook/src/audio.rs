//! Phase 7 Audio Cooker: Xbox `snd!` -> `sounds.hbnk` + `*.hstr` streams (Steps 7.1, 7.8, 7.9, 7.11).

use bytemuck::bytes_of;
use halo_tags::audio::{extract_sound_by_name, extract_sound_chain_by_perm_name, has_dialogue_subtitles, ExtractedSound};
use halo_tags::HaloMap;
use pack_format::adpcm::{
    decode_mono_block, decode_stereo_block, encode_mono_block, encode_stereo_block,
    XBOX_ADPCM_BLOCK_SAMPLES, XBOX_ADPCM_MONO_BLOCK_BYTES, XBOX_ADPCM_STEREO_BLOCK_BYTES,
};
use pack_format::{
    SoundClass,
    PackSoundEntry, ScriptAudioEntry, ScriptAudioHeader, SoundBankHeader, SoundId, StreamHeader,
    AUDIO_BUDGET_KB, SCRIPT_AUDIO_MAGIC, SCRIPT_AUDIO_VERSION,
    DEFAULT_STREAM_LENGTH_LIMIT_MS, SOUND_BANK_MAGIC, SOUND_BANK_VERSION, SOUND_FLAG_LOOPING,
    SOUND_FLAG_STREAM, STREAM_MAGIC, STREAM_TOTAL_BUF_KB, STREAM_VERSION,
};

pub struct CookedStreamFile {
    pub filename: String,
    pub sound_id: SoundId,
    pub duration_ms: u32,
    pub bytes: Vec<u8>,
}

pub struct CookedAudioStats {
    pub entry_count: usize,
    pub resident_count: usize,
    pub stream_count: usize,
    pub bank_bytes: usize,
    pub stream_buf_kb: u32,
    pub total_audio_ram_kb: u32,
    pub stream_disk_bytes: usize,
    pub music_snr_db: f32,
    pub has_subtitles: bool,
    pub length_limit_ms: u32,
}

pub struct CookedAudioMission {
    pub bank_bytes: Vec<u8>,
    pub streams: Vec<CookedStreamFile>,
    pub stats: CookedAudioStats,
}

fn sound_queries(id: SoundId) -> (&'static [&'static str], bool, bool) {
    // (candidate tag paths, chain_all_perms, is_looping)
    match id {
        SoundId::AssaultRifleFire => (&[r"sound\sfx\weapons\assault rifle\fire"], false, false),
        SoundId::AssaultRifleDryFire => (&[r"sound\sfx\weapons\assault rifle\dryfire"], false, false),
        SoundId::AssaultRifleReload => (&[r"sound\sfx\weapons\weapon_anims\ar_reload"], false, false),
        SoundId::AssaultRifleReady => (&[r"sound\sfx\weapons\assault rifle\weapon ready"], false, false),
        SoundId::PistolFire => (&[r"sound\sfx\weapons\pistol\fire"], false, false),
        SoundId::PistolReload => (&[r"sound\sfx\weapons\weapon_anims\pistol_reload", r"sound\sfx\weapons\weapon_anims\ar_reload"], false, false),
        SoundId::PlasmaRifleFire => (&[r"sound\sfx\weapons\plasma rifle\fire"], false, false),
        SoundId::PlasmaRifleHit => (&[r"sound\sfx\weapons\plasma rifle\plasmahit"], false, false),
        SoundId::PlasmaPistolFire => (&[r"sound\sfx\weapons\plasma rifle\chargefire", r"sound\sfx\weapons\plasma rifle\fire"], false, false),
        SoundId::FragThrow => (&[r"sound\sfx\weapons\frag grenade\throwgren"], false, false),
        SoundId::FragBounce => (&[r"sound\sfx\weapons\frag grenade\bouncedirt"], false, false),
        SoundId::FragExplode => (&[r"sound\sfx\weapons\frag grenade\expl"], false, false),
        SoundId::MeleeImpact => (&[r"sound\sfx\impulse\melee\assault_impact"], false, false),
        SoundId::BulletImpact => (&[r"sound\sfx\weapons\shield fx\hits"], false, false),
        SoundId::ShieldHit => (&[r"sound\sfx\ui\shield_hit"], false, false),
        SoundId::ShieldLow => (&[r"sound\sfx\ui\shield_low"], false, false),
        SoundId::ShieldDepleted => (&[r"sound\sfx\ui\shield_depleted"], false, false),
        SoundId::ShieldCharge => (&[r"sound\sfx\ui\shield_charge"], false, false),
        SoundId::Footstep => (&[r"sound\sfx\impulse\footsteps\cyborg\grtcement\walk", r"sound\sfx\impulse\footsteps\cyborg\dirt\walk"], false, false),
        SoundId::ElitePain => (&[r"sound\dialog\elite\conditional\combat2\involuntary\painmajor", r"sound\dialog\elite\conditional\combat2\involuntary\painminor"], false, false),
        SoundId::EliteDeath => (&[r"sound\dialog\elite\conditional\combat2\involuntary\deathviolent", r"sound\dialog\elite\conditional\combat2\involuntary\deathinstant", r"sound\dialog\elite\conditional\combat2\involuntary\deathquiet"], false, false),
        SoundId::GruntPain => (&[r"sound\dialog\grunt\conditional\combat2\involuntary\pain_body_major", r"sound\dialog\grunt\conditional\combat2\involuntary\pain_body_minor"], false, false),
        SoundId::GruntDeath => (&[r"sound\dialog\grunt\conditional\combat2\involuntary\death_violent", r"sound\dialog\grunt\conditional\combat2\involuntary\death_instant", r"sound\dialog\grunt\conditional\combat2\involuntary\death_quiet"], false, false),
        SoundId::GruntFlee => (&[r"sound\dialog\grunt\conditional\combat2\armsflailing\panic_run_away"], false, false),
        SoundId::JackalPain => (&[r"sound\dialog\jackal\combat2\involuntary\pain_body_major", r"sound\dialog\jackal\combat2\involuntary\scream_pain", r"sound\dialog\jackal\combat2\involuntary\pain_body_minor"], false, false),
        SoundId::JackalDeath => (&[r"sound\dialog\jackal\combat2\involuntary\death_violent", r"sound\dialog\jackal\combat2\involuntary\death_instant", r"sound\dialog\jackal\combat2\involuntary\death_quiet"], false, false),
        SoundId::HunterPain => (&[r"sound\dialog\hunter\involuntary\pain_major", r"sound\dialog\hunter\involuntary\pain_minor"], false, false),
        SoundId::HunterDeath => (&[r"sound\dialog\hunter\involuntary\death_violent", r"sound\dialog\hunter\involuntary\death_instant_1", r"sound\dialog\hunter\involuntary\death_falling"], false, false),
        SoundId::NeedlerFire => (&[r"sound\sfx\weapons\needler\fire"], false, false),
        SoundId::NeedlerSupercombine => (&[r"sound\sfx\impulse\impacts\needler_super_expl", r"sound\sfx\weapons\needler\expl"], false, false),
        SoundId::MarinePain => (&[r"sound\dialog\marines\bisenti\conditional\combat2\involuntary\painmajor"], false, false),
        SoundId::WarthogEngine => (&[r"sound\sfx\vehicles\warthog_7_engine"], false, true),
        SoundId::WarthogChaingun => (&[r"sound\sfx\weapons\chaingun\fire"], false, false),
        SoundId::BansheeEngine => (&[r"sound\sfx\vehicles\banshee_engine", r"sound\sfx\vehicles\warthog_7_engine"], false, true),
        SoundId::PelicanEngine => (&[r"sound\sfx\vehicles\pelican_engine"], false, true),
        SoundId::MusicLoop => (&[r"sound\music\haloperc\loops", r"sound\music\strnglp2\loops"], true, true),
        SoundId::DialogIntro => (&[r"sound\dialog\a10\a10_080_cryotech", r"sound\dialog\a30\a30_040_cortana"], false, false),
        SoundId::DialogCombat => (&[r"sound\dialog\a10\a10_682_cortana", r"sound\dialog\a30\a30_060_cortana"], false, false),
        SoundId::SniperFire => (&[r"sound\sfx\weapons\sniper rifle\fire", r"sound\sfx\weapons\pistol\fire"], false, false),
        SoundId::RocketFire => (&[r"sound\sfx\weapons\rocket launcher\fire", r"sound\sfx\weapons\grenade\frag_expl"], false, false),
        SoundId::ShieldPopExt => (&[r"sound\sfx\weapons\shield fx\deplete", r"sound\sfx\weapons\plasma rifle\sparks_plasma", r"sound\sfx\weapons\shield fx\hits"], false, false),
        SoundId::OvershieldPickup => (&[r"sound\sfx\ui\pickup_dbl_shield", r"sound\sfx\ui\shield_charge"], false, false),
        SoundId::HealthPackPickup => (&[r"sound\sfx\ui\pickup_health", r"sound\sfx\ui\shield_charge"], false, false),
        SoundId::AnnSlayer => (&[r"sound\dialog\multiplayer1\slayer"], false, false),
        SoundId::AnnTeamSlayer => (&[r"sound\dialog\multiplayer1\team_slayer"], false, false),
        SoundId::AnnDoubleKill => (&[r"sound\dialog\multiplayer1\double_kill"], false, false),
        SoundId::AnnTripleKill => (&[r"sound\dialog\multiplayer1\triple_kill"], false, false),
        SoundId::AnnKilltacular => (&[r"sound\dialog\multiplayer1\killtacular"], false, false),
        SoundId::AnnKillingSpree => (&[r"sound\dialog\multiplayer1\killing_spree"], false, false),
        SoundId::AnnRunningRiot => (&[r"sound\dialog\multiplayer1\running_riot"], false, false),
        SoundId::AnnGameOver => (&[r"sound\dialog\multiplayer1\game_over"], false, false),
        SoundId::ChiefDeathViolent => (&[r"sound\dialog\chief\deathviolent", r"sound\dialog\chief\deathquiet"], false, false),
        SoundId::ChiefDeathQuiet => (&[r"sound\dialog\chief\deathquiet", r"sound\dialog\chief\deathviolent"], false, false),
        SoundId::WarthogEnter => (&[r"sound\sfx\vehicles\warthog_7_in", r"sound\sfx\vehicles\warthog_engine_start"], false, false),
        SoundId::WarthogExit => (&[r"sound\sfx\vehicles\warthog_7_out", r"sound\sfx\vehicles\warthog_engine_stop"], false, false),
        SoundId::WarthogSkid => (&[r"sound\sfx\impulse\impacts\dirt_skid"], false, false),
        SoundId::WarthogSuspension => (&[r"sound\sfx\impulse\impacts\warthog_suspension"], false, false),
        SoundId::WarthogImpact => (&[r"sound\sfx\impulse\impacts\jeep_hit_solid", r"sound\sfx\impulse\impacts\vehicle_impact"], false, false),
        SoundId::GhostEngine => (&[r"sound\sfx\vehicles\ghost_lp", r"sound\sfx\vehicles\banshee_engine"], false, true),
        SoundId::TeleporterActivate => (&[r"sound\sfx\ui\teleporter_activate", r"sound\sfx\ui\shield_charge"], false, false),
        SoundId::ShotgunFire => (&[r"sound\sfx\weapons\shotgun\fire", r"sound\sfx\weapons\pistol\fire"], false, false),
        SoundId::ShotgunReload => (&[r"sound\sfx\weapons\weapon_anims\shotgun_reload1_1", r"sound\sfx\weapons\pistol\reload"], false, false),
        SoundId::ActiveCamoPickup => (&[r"sound\sfx\ui\pickup_invis", r"sound\sfx\ui\pickup_dbl_shield"], false, false),
        SoundId::RespawnCountdown => (&[r"sound\sfx\ui\countdown_for_respawn", r"sound\sfx\ui\countdown_timer"], false, false),
        SoundId::PlayerRespawn => (&[r"sound\sfx\ui\player_respawn", r"sound\sfx\ui\countdown_timer_end"], false, false),
        SoundId::MatchCountdown => (&[r"sound\sfx\ui\countdown_for_respawn", r"sound\sfx\ui\countdown_timer"], false, false),
        SoundId::MatchCountdownEnd => (&[r"sound\sfx\ui\player_respawn", r"sound\sfx\ui\countdown_timer_end"], false, false),
        SoundId::HitmarkerKill => (&[r"sound\sfx\ui\forward", r"sound\sfx\ui\pickup_dbl_time"], false, false),
        SoundId::MedalChime => (&[r"sound\sfx\ui\hill_move", r"sound\sfx\ui\pickup_dbl_time", r"sound\sfx\ui\forward"], false, false),
        SoundId::AnnCtf => (&[r"sound\dialog\multiplayer1\capture_the_flag"], false, false),
        SoundId::AnnFlagTakenRed => (&[r"sound\dialog\multiplayer1\red_team_has_the_flag"], false, false),
        SoundId::AnnFlagTakenBlue => (&[r"sound\dialog\multiplayer1\blue_team_has_the_flag"], false, false),
        SoundId::AnnFlagReturnedRed => (&[r"sound\dialog\multiplayer1\red_team_flag_returned"], false, false),
        SoundId::AnnFlagReturnedBlue => (&[r"sound\dialog\multiplayer1\blue_team_flag_returned"], false, false),
        SoundId::AnnRedScore => (&[r"sound\dialog\multiplayer1\red_team_score"], false, false),
        SoundId::AnnBlueScore => (&[r"sound\dialog\multiplayer1\blue_team_score"], false, false),
        SoundId::AnnFlagDropped => (&[r"sound\sfx\ui\flag_failure", r"sound\sfx\ui\hill_move"], false, false),
        SoundId::AnnKoth => (&[r"sound\dialog\multiplayer1\king_of_the_hill"], false, false),
        SoundId::AnnHillControlled => (&[r"sound\dialog\multiplayer1\hill_controlled"], false, false),
        SoundId::AnnHillContested => (&[r"sound\dialog\multiplayer1\hill_contested"], false, false),
        SoundId::AnnHillMoved => (&[r"sound\sfx\ui\hill_move"], false, false),
        SoundId::ScorpionCannon => (&[r"sound\sfx\impulse\impacts\scorpion_projectile", r"sound\sfx\weapons\rocket launcher\fire"], false, false),
        SoundId::FuelRodFire => (&[r"sound\sfx\weapons\fuel rod gun\fire", r"sound\sfx\weapons\plasma rifle\chargefire"], false, false),
        SoundId::FlagMelee => (&[r"sound\sfx\weapons\weapon_anims\flag_melee", r"sound\sfx\impulse\melee\assault_impact"], false, false),
        SoundId::FlagReady => (&[r"sound\sfx\weapons\weapon_anims\flag_ready", r"sound\sfx\weapons\assault rifle\weapon ready"], false, false),
        SoundId::AnnOddball => (&[r"sound\dialog\multiplayer1\oddball"], false, false),
        SoundId::AnnTeamOddball => (&[r"sound\dialog\multiplayer1\team_oddball", r"sound\dialog\multiplayer1\oddball"], false, false),
        SoundId::AnnPlayBall => (&[r"sound\dialog\multiplayer1\play_ball"], false, false),
        SoundId::EliteAlert => (&[
            r"sound\dialog\elite\conditional\combat2\groupcomm\sightednewenemy",
            r"sound\dialog\elite\conditional\combat2\actions\taunt",
            r"sound\dialog\elite\conditional\combat2\groupcomm\newenemynearre",
        ], false, false),
        SoundId::EliteBerserk => (&[
            r"sound\dialog\elite\conditional\combat2\exclamations\berserk",
            r"sound\dialog\elite\conditional\combat2\actions\taunt",
            r"sound\dialog\elite\conditional\combat2\involuntary\screampain",
        ], false, false),
        SoundId::EliteGrenade => (&[
            r"sound\dialog\elite\conditional\combat2\shouting\grenadethrowing",
            r"sound\dialog\elite\conditional\combat2\actions\taunt",
        ], false, false),
        SoundId::EliteMelee => (&[
            r"sound\dialog\elite\conditional\combat2\exclamations\meleeattack",
            r"sound\dialog\elite\conditional\combat2\exclamations\berserk",
        ], false, false),
        SoundId::GruntAlert => (&[
            r"sound\dialog\grunt\conditional\combat2\groupcomm\sighted_new_enemy",
            r"sound\dialog\grunt\conditional\combat2\actions\taunt",
            r"sound\dialog\grunt\conditional\combat2\groupcomm\new_enemy_near_re",
        ], false, false),
        SoundId::GruntGrenade => (&[
            r"sound\dialog\grunt\conditional\combat2\shouting\grenade_throwing",
            r"sound\dialog\grunt\conditional\combat2\actions\taunt",
        ], false, false),
        SoundId::JackalAlert => (&[
            r"sound\dialog\jackal\combat2\groupcomm\sighted_new_enemy",
            r"sound\dialog\jackal\combat2\actions\taunt",
            r"sound\dialog\jackal\combat2\groupcomm\new_enemy_near_re",
        ], false, false),
        SoundId::CovenantDropship => (&[
            r"sound\sfx\vehicles\covydrop",
            r"sound\sfx\vehicles\covydrop2",
        ], false, false),
        SoundId::FloodCombatAlert => (&[
            r"sound\dialog\flood\flood_idle_combat",
            r"sound\dialog\flood\flood_idle_noncombat",
        ], false, false),
        SoundId::FloodCombatLeap => (&[r"sound\dialog\flood\leap"], false, false),
        SoundId::FloodCombatMelee => (&[r"sound\dialog\flood\melee"], false, false),
        SoundId::FloodCombatPain => (&[r"sound\dialog\flood\pain"], false, false),
        SoundId::FloodCombatDeath => (&[r"sound\dialog\flood\death"], false, false),
        SoundId::FloodCarrierAlert => (&[
            r"sound\sfx\impulse\flood\carrier\idle",
            r"sound\sfx\impulse\flood\carrier\idle_27",
        ], false, false),
        SoundId::FloodCarrierSwell => (&[
            r"sound\sfx\impulse\flood\carrier\carrier_die",
            r"sound\dialog\flood\pain",
        ], false, false),
        SoundId::FloodCarrierPop => (&[r"sound\sfx\impulse\flood\carrier\carrier_boom"], false, false),
        SoundId::FloodInfectionMove => (&[r"sound\sfx\impulse\flood\infection\move"], false, false),
        SoundId::FloodInfectionMelee => (&[r"sound\sfx\impulse\flood\infection\stand_unarmed_melee"], false, false),
        SoundId::FloodInfectionPop => (&[r"sound\sfx\impulse\flood\infection\die"], false, false),
        SoundId::FirefightSparkMusic => (&[
            r"sound\music\nightmare\loops",
            r"sound\music\spooky3\loops",
        ], true, true),
        SoundId::FirefightSparkAmbience => (&[
            r"sound\sfx\ambience\exteriors\loops\daymarsh2",
            r"sound\sfx\ambience\exteriors\loops\rainleaves2",
        ], true, true),
    }
}

/// Compute Signal-to-Noise Ratio in dB between reference PCM and decoded PCM (Step 7.1).
pub fn compute_snr_db(reference: &[i16], decoded: &[i16]) -> f32 {
    let n = reference.len().min(decoded.len());
    if n == 0 {
        return 0.0;
    }
    let mut sig = 0.0f64;
    let mut err = 0.0f64;
    for i in 0..n {
        let r = reference[i] as f64;
        let d = (reference[i] as f64) - (decoded[i] as f64);
        sig += r * r;
        err += d * d;
    }
    if err < 1e-9 {
        return 99.0;
    }
    (10.0 * (sig / err).log10()) as f32
}

/// Downsample 44.1 kHz stereo Xbox IMA ADPCM to 22.05 kHz stereo Xbox IMA ADPCM,
/// returning `(encoded_bytes, snr_db)`.
fn resample_stereo_44k_to_22k(adpcm_44k: &[u8]) -> (Vec<u8>, f32) {
    let blk_cnt = adpcm_44k.len() / XBOX_ADPCM_STEREO_BLOCK_BYTES;
    let mut l_44 = Vec::with_capacity(blk_cnt * XBOX_ADPCM_BLOCK_SAMPLES);
    let mut r_44 = Vec::with_capacity(blk_cnt * XBOX_ADPCM_BLOCK_SAMPLES);
    let mut dl = [0i16; XBOX_ADPCM_BLOCK_SAMPLES];
    let mut dr = [0i16; XBOX_ADPCM_BLOCK_SAMPLES];
    for bi in 0..blk_cnt {
        let off = bi * XBOX_ADPCM_STEREO_BLOCK_BYTES;
        let blk: &[u8; XBOX_ADPCM_STEREO_BLOCK_BYTES] = adpcm_44k[off..off + 72].try_into().unwrap();
        decode_stereo_block(blk, &mut dl, &mut dr);
        l_44.extend_from_slice(&dl);
        r_44.extend_from_slice(&dr);
    }
    // 2:1 box-filtered decimation to 22,050 Hz
    let n22 = l_44.len() / 2;
    let mut l_22 = Vec::with_capacity(n22);
    let mut r_22 = Vec::with_capacity(n22);
    for i in 0..n22 {
        l_22.push(((l_44[i * 2] as i32 + l_44[i * 2 + 1] as i32) >> 1) as i16);
        r_22.push(((r_44[i * 2] as i32 + r_44[i * 2 + 1] as i32) >> 1) as i16);
    }
    // Encode to 72-byte stereo Xbox IMA ADPCM blocks & measure round-trip SNR
    let out_blocks = n22 / XBOX_ADPCM_BLOCK_SAMPLES;
    let mut out = Vec::with_capacity(out_blocks * XBOX_ADPCM_STEREO_BLOCK_BYTES);
    let mut il = 0i32;
    let mut ir = 0i32;
    let mut sig = 0.0f64;
    let mut err = 0.0f64;
    for bi in 0..out_blocks {
        let s = bi * XBOX_ADPCM_BLOCK_SAMPLES;
        let sl: &[i16; 65] = l_22[s..s + 65].try_into().unwrap();
        let sr: &[i16; 65] = r_22[s..s + 65].try_into().unwrap();
        let mut enc = [0u8; XBOX_ADPCM_STEREO_BLOCK_BYTES];
        encode_stereo_block(sl, sr, &mut il, &mut ir, &mut enc);
        decode_stereo_block(&enc, &mut dl, &mut dr);
        for j in 0..65 {
            let el = (sl[j] as f64) - (dl[j] as f64);
            let er = (sr[j] as f64) - (dr[j] as f64);
            sig += (sl[j] as f64).powi(2) + (sr[j] as f64).powi(2);
            err += el * el + er * er;
        }
        out.extend_from_slice(&enc);
    }
    let snr = if err < 1e-9 {
        99.0
    } else {
        (10.0 * (sig / err).log10()) as f32
    };
    (out, snr)
}

/// Normalize an extracted sound to 22,050 Hz Xbox IMA ADPCM (mono for SFX/dialog, stereo for music).
fn decode_sound_mono_22k(snd: &ExtractedSound) -> Vec<i16> {
    let mut mono = Vec::new();
    if snd.channels == 2 {
        let cnt = snd.adpcm_data.len() / 72;
        let mut dl = [0i16; 65];
        let mut dr = [0i16; 65];
        for bi in 0..cnt {
            let blk: &[u8; 72] = snd.adpcm_data[bi * 72..bi * 72 + 72].try_into().unwrap();
            decode_stereo_block(blk, &mut dl, &mut dr);
            for j in 0..65 {
                mono.push(((dl[j] as i32 + dr[j] as i32) >> 1) as i16);
            }
        }
    } else {
        let cnt = snd.adpcm_data.len() / 36;
        let mut dm = [0i16; 65];
        for bi in 0..cnt {
            let blk: &[u8; 36] = snd.adpcm_data[bi * 36..bi * 36 + 36].try_into().unwrap();
            decode_mono_block(blk, &mut dm);
            mono.extend_from_slice(&dm);
        }
    }
    if snd.sample_rate == 44_100 {
        let mut down = Vec::with_capacity(mono.len() / 2);
        for i in 0..(mono.len() / 2) {
            down.push(((mono[i * 2] as i32 + mono[i * 2 + 1] as i32) >> 1) as i16);
        }
        mono = down;
    }
    mono
}

fn encode_mono_22k_adpcm(mono: &[i16]) -> (Vec<u8>, f32) {
    let out_blocks = mono.len() / 65;
    let mut out = Vec::with_capacity(out_blocks * 36);
    let mut idx = 0i32;
    let mut decoded_all = Vec::with_capacity(out_blocks * 65);
    let mut dm = [0i16; 65];
    for bi in 0..out_blocks {
        let sl: &[i16; 65] = mono[bi * 65..bi * 65 + 65].try_into().unwrap();
        let mut enc = [0u8; 36];
        encode_mono_block(sl, &mut idx, &mut enc);
        decode_mono_block(&enc, &mut dm);
        decoded_all.extend_from_slice(&dm);
        out.extend_from_slice(&enc);
    }
    let snr = compute_snr_db(&mono[..decoded_all.len()], &decoded_all);
    (out, snr)
}

fn rms_pcm(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sq: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sq / samples.len() as f64).sqrt() as f32
}

/// Gently RMS-normalize a mono 22.05 kHz clip up to `target_rms` (capped at `max_gain` & peak-safe).
fn normalize_mono_rms_22k(snd: &ExtractedSound, target_rms: f32, max_gain: f32) -> (Vec<u8>, u8, f32) {
    let mut mono = decode_sound_mono_22k(snd);
    let cur = rms_pcm(&mono);
    if cur > 40.0 && cur < target_rms {
        let peak = mono.iter().map(|&s| (s as i32).abs()).max().unwrap_or(1) as f32;
        let g = (target_rms / cur).min(max_gain).min(28000.0 / peak.max(1.0));
        if g > 1.05 {
            for s in &mut mono {
                *s = ((*s as f32) * g).clamp(-32767.0, 32767.0) as i16;
            }
        }
    }
    let (adpcm, snr) = encode_mono_22k_adpcm(&mono);
    (adpcm, 1, snr)
}

/// Mix two retail 22.05 kHz looping ambient stems (`rainleaves2` rain pattering on swamp canopy
/// + `daymarsh2` eerie marsh night bed) into one seamless single-stream `ff_spark_ambience.hstr`
/// with RMS-balanced levels so steady 343 Guilty Spark rain is clearly audible on PSP with zero
/// extra `ms0:` file handles.
fn mix_ambient_loops_mono_22k(
    rain_snd: &ExtractedSound,
    marsh_snd: &ExtractedSound,
    target_rain_rms: f32,
    target_marsh_rms: f32,
) -> (Vec<u8>, u8, f32) {
    let rain = decode_sound_mono_22k(rain_snd);
    let marsh = decode_sound_mono_22k(marsh_snd);
    if rain.is_empty() && marsh.is_empty() {
        return (Vec::new(), 1, 0.0);
    }
    let r_rms = rms_pcm(&rain).max(40.0);
    let m_rms = rms_pcm(&marsh).max(40.0);
    let rain_gain = (target_rain_rms / r_rms).clamp(0.4, 5.0);
    let marsh_gain = (target_marsh_rms / m_rms).clamp(0.3, 3.5);
    let len = rain.len().max(marsh.len()).max(22_050 * 6);
    let mut mixed = Vec::with_capacity(len);
    for i in 0..len {
        let r = if rain.is_empty() { 0.0 } else { rain[i % rain.len()] as f32 };
        let m = if marsh.is_empty() { 0.0 } else { marsh[i % marsh.len()] as f32 };
        let s = (r * rain_gain + m * marsh_gain).clamp(-26000.0, 26000.0);
        mixed.push(s as i16);
    }
    // Short 256-sample wrap-around crossfade at the very end so loop wrap has zero click
    let xfade = 256usize.min(len / 8);
    if xfade > 8 {
        for i in 0..xfade {
            let t = (i as f32) / (xfade as f32);
            let a = mixed[len - xfade + i] as f32;
            let b = mixed[i] as f32;
            mixed[len - xfade + i] = (a * (1.0 - t) + b * t).clamp(-26000.0, 26000.0) as i16;
        }
    }
    let (adpcm, snr) = encode_mono_22k_adpcm(&mixed);
    (adpcm, 1, snr)
}

fn normalize_sound(snd: &ExtractedSound, want_stereo: bool) -> (Vec<u8>, u8, f32) {
    if snd.sample_rate == 22_050 && snd.channels == 1 && !want_stereo {
        // Already exact 22.05 kHz mono Xbox IMA ADPCM — zero generational loss!
        let aligned = (snd.adpcm_data.len() / XBOX_ADPCM_MONO_BLOCK_BYTES) * XBOX_ADPCM_MONO_BLOCK_BYTES;
        return (snd.adpcm_data[..aligned].to_vec(), 1, 99.0);
    }
    if snd.sample_rate == 44_100 && snd.channels == 2 && want_stereo {
        let (out, snr) = resample_stereo_44k_to_22k(&snd.adpcm_data);
        return (out, 2, snr);
    }
    if snd.sample_rate == 22_050 && snd.channels == 2 && want_stereo {
        let aligned = (snd.adpcm_data.len() / XBOX_ADPCM_STEREO_BLOCK_BYTES) * XBOX_ADPCM_STEREO_BLOCK_BYTES;
        return (snd.adpcm_data[..aligned].to_vec(), 2, 99.0);
    }
    // Generic decode -> mono 22.05 kHz -> encode
    let mono = decode_sound_mono_22k(snd);
    let (out, snr) = encode_mono_22k_adpcm(&mono);
    (out, 1, snr)
}

pub fn stream_filename_for(id: SoundId) -> String {
    match id {
        SoundId::MusicLoop => "music.hstr".to_string(),
        SoundId::DialogIntro => "dialog_intro.hstr".to_string(),
        SoundId::DialogCombat => "dialog_combat.hstr".to_string(),
        SoundId::FirefightSparkMusic => "ff_spark_music.hstr".to_string(),
        SoundId::FirefightSparkAmbience => "ff_spark_ambience.hstr".to_string(),
        other => format!("stream_{}.hstr", other as u16),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AudioCookMode {
    Mission,
    FirefightHalo,
    FirefightSpark,
}

/// Cook `sounds.hbnk` + `*.hstr` stream files for a mission map (`a10` / `a30` / MP).
/// Enforces Step 7.9 (all streams > `length_limit_ms`) and Step 7.11 (bank + stream bufs <= 5,120 KB).
pub fn cook_mission_audio(map: &HaloMap) -> Result<CookedAudioMission, String> {
    cook_mission_audio_with_extra(map, None)
}

/// Cook standalone Covenant Firefight audio bank (`sounds.hbnk`):
/// Strips Cortana campaign dialog & Marine/Pelican/Warthog campaign sounds, while pulling
/// Jeff Steitzer MP Announcer + Respawn chimes from `mp_map` (`bloodgulch.map`/`beavercreek.map`)!
pub fn cook_firefight_audio(
    map: &HaloMap,
    mp_map: Option<&HaloMap>,
) -> Result<CookedAudioMission, String> {
    cook_mission_audio_inner(map, None, mp_map, AudioCookMode::FirefightHalo)
}

/// Cook standalone Flood Firefight audio bank (`ff_spark/sounds.hbnk` + `ff_spark_music.hstr` + `ff_spark_ambience.hstr`):
/// Strips Cortana campaign dialog, Covenant speech & vehicles; extracts Flood Combat/Infection + creepy
/// `c10` music & swamp ambiance from `c10.map`, Flood Carrier vocalizations/pop from `c20_map`, and
/// Jeff Steitzer Firefight Announcer + Respawn chimes from `mp_map` (`bloodgulch.map`).
pub fn cook_firefight_spark_audio(
    map: &HaloMap,
    c20_map: Option<&HaloMap>,
    mp_map: Option<&HaloMap>,
) -> Result<CookedAudioMission, String> {
    cook_mission_audio_inner(map, c20_map, mp_map, AudioCookMode::FirefightSpark)
}

/// Cook the mission's audio bank (`sounds.hbnk`) and any stream files (`*.hstr`), optionally
/// falling back to `extra_map` for cross-map retail vehicle/weapon sounds (e.g. `a30.map` Banshee
/// sound tags when cooking `bloodgulch.map`).
pub fn cook_mission_audio_with_extra(
    map: &HaloMap,
    extra_map: Option<&HaloMap>,
) -> Result<CookedAudioMission, String> {
    cook_mission_audio_inner(map, extra_map, None, AudioCookMode::Mission)
}

fn cook_mission_audio_inner(
    map: &HaloMap,
    extra_map: Option<&HaloMap>,
    mp_map: Option<&HaloMap>,
    mode: AudioCookMode,
) -> Result<CookedAudioMission, String> {
    let firefight_mode = matches!(mode, AudioCookMode::FirefightHalo | AudioCookMode::FirefightSpark);
    let length_limit_ms = DEFAULT_STREAM_LENGTH_LIMIT_MS;
    let has_subtitles = if firefight_mode { false } else { has_dialogue_subtitles(map) };

    let mut entries: Vec<PackSoundEntry> = Vec::new();
    let mut resident_payload: Vec<u8> = Vec::new();
    let mut streams: Vec<CookedStreamFile> = Vec::new();
    let mut music_snr_db = 99.0f32;

    for raw_id in 0..SoundId::COUNT {
        let id = SoundId::from_u16(raw_id as u16).unwrap();
        if mode == AudioCookMode::Mission
            && matches!(id, SoundId::FirefightSparkMusic | SoundId::FirefightSparkAmbience)
        {
            continue;
        }
        if mode == AudioCookMode::FirefightHalo
            && matches!(
                id,
                SoundId::DialogIntro
                    | SoundId::DialogCombat
                    | SoundId::MarinePain
                    | SoundId::PelicanEngine
                    | SoundId::WarthogEngine
                    | SoundId::WarthogChaingun
                    | SoundId::WarthogEnter
                    | SoundId::WarthogExit
                    | SoundId::WarthogSkid
                    | SoundId::WarthogSuspension
                    | SoundId::WarthogImpact
                    | SoundId::BansheeEngine
                    | SoundId::GhostEngine
                    | SoundId::MusicLoop
                    | SoundId::FirefightSparkMusic
                    | SoundId::FirefightSparkAmbience
                    | SoundId::FloodCombatAlert
                    | SoundId::FloodCombatLeap
                    | SoundId::FloodCombatMelee
                    | SoundId::FloodCombatPain
                    | SoundId::FloodCombatDeath
                    | SoundId::FloodCarrierAlert
                    | SoundId::FloodCarrierSwell
                    | SoundId::FloodCarrierPop
                    | SoundId::FloodInfectionMove
                    | SoundId::FloodInfectionMelee
                    | SoundId::FloodInfectionPop
            )
        {
            continue;
        }
        if mode == AudioCookMode::FirefightSpark
            && matches!(
                id,
                SoundId::DialogIntro
                    | SoundId::DialogCombat
                    | SoundId::MarinePain
                    | SoundId::PelicanEngine
                    | SoundId::WarthogEngine
                    | SoundId::WarthogChaingun
                    | SoundId::WarthogEnter
                    | SoundId::WarthogExit
                    | SoundId::WarthogSkid
                    | SoundId::WarthogSuspension
                    | SoundId::WarthogImpact
                    | SoundId::BansheeEngine
                    | SoundId::GhostEngine
                    | SoundId::ScorpionCannon
                    | SoundId::CovenantDropship
                    | SoundId::MusicLoop
                    | SoundId::ElitePain
                    | SoundId::EliteDeath
                    | SoundId::EliteAlert
                    | SoundId::EliteBerserk
                    | SoundId::EliteGrenade
                    | SoundId::EliteMelee
                    | SoundId::GruntPain
                    | SoundId::GruntDeath
                    | SoundId::GruntFlee
                    | SoundId::GruntAlert
                    | SoundId::GruntGrenade
                    | SoundId::JackalPain
                    | SoundId::JackalDeath
                    | SoundId::JackalAlert
                    | SoundId::HunterPain
                    | SoundId::HunterDeath
                    | SoundId::AnnSlayer
                    | SoundId::AnnTeamSlayer
                    | SoundId::AnnCtf
                    | SoundId::AnnFlagTakenRed
                    | SoundId::AnnFlagTakenBlue
                    | SoundId::AnnFlagReturnedRed
                    | SoundId::AnnFlagReturnedBlue
                    | SoundId::AnnRedScore
                    | SoundId::AnnBlueScore
                    | SoundId::AnnFlagDropped
                    | SoundId::AnnKoth
                    | SoundId::AnnHillControlled
                    | SoundId::AnnHillContested
                    | SoundId::AnnHillMoved
                    | SoundId::AnnOddball
                    | SoundId::AnnTeamOddball
                    | SoundId::AnnPlayBall
                    | SoundId::FlagMelee
                    | SoundId::FlagReady
            )
        {
            continue;
        }
        let (default_queries, chain_all, is_looping) = sound_queries(id);
        // 343 Guilty Spark (`ff_spark`) wet swamp footsteps: use authentic retail Xbox `c10.map`
        // water/marsh sloshing footsteps instead of dry concrete (`grtcement\walk`)!
        let spark_footstep_queries: &[&str] = &[
            r"sound\sfx\impulse\footsteps\cyborg\water\run",
            r"sound\sfx\impulse\footsteps\cyborg\water\walk",
            r"sound\sfx\impulse\footsteps\cyborg\dirt\walk",
        ];
        let queries = if mode == AudioCookMode::FirefightSpark && id == SoundId::Footstep {
            spark_footstep_queries
        } else {
            default_queries
        };
        let mut extracted: Option<ExtractedSound> = None;
        for q in queries {
            if let Some(s) = extract_sound_by_name(map, q, chain_all) {
                extracted = Some(s);
                break;
            }
            let allow_extra = if firefight_mode {
                true
            } else {
                matches!(id, SoundId::BansheeEngine | SoundId::FuelRodFire)
            };
            if allow_extra {
                if let Some(em) = extra_map {
                    if let Some(s) = extract_sound_by_name(em, q, chain_all) {
                        extracted = Some(s);
                        break;
                    }
                }
                if let Some(mm) = mp_map {
                    if let Some(s) = extract_sound_by_name(mm, q, chain_all) {
                        extracted = Some(s);
                        break;
                    }
                }
            }
        }
        let Some(snd) = extracted else {
            continue;
        };

        let want_stereo = matches!(id, SoundId::MusicLoop | SoundId::FirefightSparkMusic);
        // For `ff_spark_ambience.hstr`, mix retail 343 Guilty Spark rain pattering on swamp leaves
        // (`rainleaves2`, target RMS 2500) with the eerie marsh night loop (`daymarsh2`, target RMS 1150)
        // into one seamless stream; and normalize wet water footsteps (`cyborg\water\run`) cleanly!
        let (mut adpcm, channels, snr) =
            if mode == AudioCookMode::FirefightSpark && id == SoundId::FirefightSparkAmbience {
                if let Some(rain_snd) = extract_sound_by_name(map, r"sound\sfx\ambience\exteriors\loops\rainleaves2", true) {
                    mix_ambient_loops_mono_22k(&rain_snd, &snd, 2500.0, 1150.0)
                } else {
                    normalize_mono_rms_22k(&snd, 2400.0, 4.0)
                }
            } else if mode == AudioCookMode::FirefightSpark && id == SoundId::Footstep {
                normalize_mono_rms_22k(&snd, 4200.0, 3.2)
            } else {
                normalize_sound(&snd, want_stereo)
            };
        if matches!(id, SoundId::MusicLoop | SoundId::FirefightSparkMusic) {
            music_snr_db = snr;
        }
        let blk_sz = if channels == 2 { 72 } else { 36 };
        // Keep CovenantDropship resident in `sounds.hbnk` (~4.0s / ~48 KB) so Spirit
        // approach & hover play as true 3D spatialized audio without hijacking the
        // dialogue stream voice or opening extra `ms0:` handles during Firefight waves.
        if matches!(id, SoundId::CovenantDropship) {
            let max_blocks = (22_050usize * 4) / XBOX_ADPCM_BLOCK_SAMPLES;
            let max_bytes = max_blocks * blk_sz;
            if adpcm.len() > max_bytes {
                adpcm.truncate(max_bytes);
            }
        }
        let blocks = adpcm.len() / blk_sz;
        let samples = blocks * XBOX_ADPCM_BLOCK_SAMPLES;
        let duration_ms = ((samples as u64 * 1000) / 22_050) as u32;

        // Step 7.9: sounds longer than `length_limit_ms` (5,000 ms) stream from Memory Stick!
        let is_stream = duration_ms > length_limit_ms;
        let mut flags: u16 = 0;
        if is_stream {
            flags |= SOUND_FLAG_STREAM;
        }
        if is_looping {
            flags |= SOUND_FLAG_LOOPING;
        }

        let (def_min, def_max) = id.default_range();
        let (min_dist, max_dist) = if snd.max_dist > snd.min_dist && snd.max_dist > 0.1 {
            (snd.min_dist, snd.max_dist)
        } else {
            (def_min, def_max)
        };

        if is_stream {
            // Write standalone `.hstr` file next to packs
            let sh = StreamHeader {
                magic: STREAM_MAGIC,
                version: STREAM_VERSION,
                sound_id: id as u16,
                channels,
                is_looping: if is_looping { 1 } else { 0 },
                sample_rate: 22_050,
                data_bytes: adpcm.len() as u32,
                duration_ms,
            };
            let mut sbuf = Vec::with_capacity(core::mem::size_of::<StreamHeader>() + adpcm.len());
            sbuf.extend_from_slice(bytes_of(&sh));
            sbuf.extend_from_slice(&adpcm);
            streams.push(CookedStreamFile {
                filename: stream_filename_for(id),
                sound_id: id,
                duration_ms,
                bytes: sbuf,
            });
            entries.push(PackSoundEntry {
                sound_id: id as u16,
                class: id.default_class() as u8,
                channels,
                sample_rate: 22_050,
                flags,
                min_dist,
                max_dist,
                data_offset: 0,
                data_bytes: adpcm.len() as u32,
                duration_ms,
            });
        } else {
            // Resident in `sounds.hbnk` (4-byte aligned offset)
            while resident_payload.len() % 4 != 0 {
                resident_payload.push(0);
            }
            let rel_off = resident_payload.len() as u32;
            resident_payload.extend_from_slice(&adpcm);
            entries.push(PackSoundEntry {
                sound_id: id as u16,
                class: id.default_class() as u8,
                channels,
                sample_rate: 22_050,
                flags,
                min_dist,
                max_dist,
                data_offset: rel_off,
                data_bytes: adpcm.len() as u32,
                duration_ms,
            });
        }
    }

    let hdr_sz = core::mem::size_of::<SoundBankHeader>();
    let tbl_sz = entries.len() * core::mem::size_of::<PackSoundEntry>();
    let data_base = (hdr_sz + tbl_sz) as u32;
    for e in &mut entries {
        if (e.flags & SOUND_FLAG_STREAM) == 0 {
            e.data_offset += data_base;
        }
    }

    let total_bank_bytes = (data_base as usize) + resident_payload.len();
    let hdr = SoundBankHeader {
        magic: SOUND_BANK_MAGIC,
        version: SOUND_BANK_VERSION,
        entry_count: entries.len() as u16,
        stream_count: streams.len() as u16,
        stream_buf_budget_kb: STREAM_TOTAL_BUF_KB as u16,
        length_limit_ms,
        total_bytes: total_bank_bytes as u32,
        _pad: 0,
    };

    let mut bank_bytes = Vec::with_capacity(total_bank_bytes);
    bank_bytes.extend_from_slice(bytes_of(&hdr));
    for e in &entries {
        bank_bytes.extend_from_slice(bytes_of(e));
    }
    bank_bytes.extend_from_slice(&resident_payload);

    let bank_kb = ((bank_bytes.len() + 1023) / 1024) as u32;
    let total_audio_ram_kb = bank_kb + STREAM_TOTAL_BUF_KB;
    if total_audio_ram_kb > AUDIO_BUDGET_KB {
        return Err(format!(
            "Step 7.11 audio memory budget exceeded: {} KB (bank {} KB + stream bufs {} KB) > {} KB",
            total_audio_ram_kb, bank_kb, STREAM_TOTAL_BUF_KB, AUDIO_BUDGET_KB
        ));
    }

    // Step 7.9 invariant: every stream file must exceed length_limit_ms
    for st in &streams {
        if st.duration_ms <= length_limit_ms {
            return Err(format!(
                "Step 7.9 stream {} duration {} ms <= length limit {} ms",
                st.filename, st.duration_ms, length_limit_ms
            ));
        }
    }

    let stream_disk_bytes: usize = streams.iter().map(|s| s.bytes.len()).sum();
    let stats = CookedAudioStats {
        entry_count: entries.len(),
        resident_count: entries.len() - streams.len(),
        stream_count: streams.len(),
        bank_bytes: bank_bytes.len(),
        stream_buf_kb: STREAM_TOTAL_BUF_KB,
        total_audio_ram_kb,
        stream_disk_bytes,
        music_snr_db,
        has_subtitles,
        length_limit_ms,
    };

    Ok(CookedAudioMission {
        bank_bytes,
        streams,
        stats,
    })
}

/// Cook `packs/ui/sounds.hbnk` (4 Bungie UI SFX from `ui.map`, plus optional iconic MP
/// countdown beeps from a sibling MP `.map`) + `packs/ui/music.hstr`
/// (chained Gregorian Chant `monks1b_title` + iconic Halo Theme `halo_orig_title`) from `ui.map`.
pub fn cook_ui_audio(map: &HaloMap) -> Result<CookedAudioMission, String> {
    cook_ui_audio_with_mp(map, None)
}

pub fn cook_ui_audio_with_mp(map: &HaloMap, mp_map: Option<&HaloMap>) -> Result<CookedAudioMission, String> {
    let mut entries: Vec<PackSoundEntry> = Vec::new();
    let mut resident_payload: Vec<u8> = Vec::new();
    let mut streams: Vec<CookedStreamFile> = Vec::new();
    let mut music_snr_db = 99.0f32;

    let mut ui_sfx: Vec<(u16, &HaloMap, &str)> = vec![
        (0, map, "sound\\sfx\\ui\\cursor"),
        (1, map, "sound\\sfx\\ui\\forward"),
        (2, map, "sound\\sfx\\ui\\back"),
        (3, map, "sound\\sfx\\ui\\flag_failure"),
    ];
    if let Some(mp) = mp_map {
        ui_sfx.push((4, mp, "sound\\sfx\\ui\\countdown_for_respawn"));
        ui_sfx.push((5, mp, "sound\\sfx\\ui\\player_respawn"));
    }
    for (sid, src_map, query) in ui_sfx {
        let Some(snd) = extract_sound_by_name(src_map, query, false) else {
            continue;
        };
        let want_st = snd.channels == 2;
        let (adpcm, channels, _snr) = normalize_sound(&snd, want_st);
        let blk_sz = if channels == 2 { 72 } else { 36 };
        let blocks = adpcm.len() / blk_sz;
        let duration_ms = ((blocks * XBOX_ADPCM_BLOCK_SAMPLES) as u64 * 1000 / 22_050) as u32;
        while resident_payload.len() % 4 != 0 {
            resident_payload.push(0);
        }
        let rel_off = resident_payload.len() as u32;
        resident_payload.extend_from_slice(&adpcm);
        entries.push(PackSoundEntry {
            sound_id: sid,
            class: SoundClass::UiShield as u8,
            channels,
            sample_rate: 22_050,
            flags: 0,
            min_dist: 0.0,
            max_dist: 0.0,
            data_offset: rel_off,
            data_bytes: adpcm.len() as u32,
            duration_ms,
        });
    }

    let mut combined_44k = Vec::new();
    let mut sr_44k = 44_100u32;
    let mut ch_in = 2u8;
    if let Some(intro) = extract_sound_by_name(map, "sound\\music\\title1\\in", true) {
        sr_44k = intro.sample_rate;
        ch_in = intro.channels;
        combined_44k.extend_from_slice(&intro.adpcm_data);
    }
    if let Some(main_loop) = extract_sound_chain_by_perm_name(map, "sound\\music\\title1\\loops", "halo_orig_title") {
        combined_44k.extend_from_slice(&main_loop.adpcm_data);
    }
    if !combined_44k.is_empty() {
        let fake = ExtractedSound {
            tag_name: "sound\\music\\title1".to_string(),
            halo_class: 0,
            sample_rate: sr_44k,
            channels: ch_in,
            compression: 1,
            min_dist: 0.0,
            max_dist: 0.0,
            adpcm_data: combined_44k,
            permutation_count: 1,
            longest_permutation_ms: 0,
        };
        let (adpcm, channels, snr) = normalize_sound(&fake, true);
        music_snr_db = snr;
        let blk_sz = if channels == 2 { 72 } else { 36 };
        let blocks = adpcm.len() / blk_sz;
        let duration_ms = ((blocks * XBOX_ADPCM_BLOCK_SAMPLES) as u64 * 1000 / 22_050) as u32;
        let sh = StreamHeader {
            magic: STREAM_MAGIC,
            version: STREAM_VERSION,
            sound_id: SoundId::MusicLoop as u16,
            channels,
            is_looping: 1,
            sample_rate: 22_050,
            data_bytes: adpcm.len() as u32,
            duration_ms,
        };
        let mut sbuf = Vec::with_capacity(core::mem::size_of::<StreamHeader>() + adpcm.len());
        sbuf.extend_from_slice(bytes_of(&sh));
        sbuf.extend_from_slice(&adpcm);
        streams.push(CookedStreamFile {
            filename: "music.hstr".to_string(),
            sound_id: SoundId::MusicLoop,
            duration_ms,
            bytes: sbuf,
        });
        entries.push(PackSoundEntry {
            sound_id: SoundId::MusicLoop as u16,
            class: SoundClass::Music as u8,
            channels,
            sample_rate: 22_050,
            flags: SOUND_FLAG_STREAM | SOUND_FLAG_LOOPING,
            min_dist: 0.0,
            max_dist: 0.0,
            data_offset: 0,
            data_bytes: adpcm.len() as u32,
            duration_ms,
        });
    }

    let hdr_sz = core::mem::size_of::<SoundBankHeader>();
    let tbl_sz = entries.len() * core::mem::size_of::<PackSoundEntry>();
    let data_base = (hdr_sz + tbl_sz) as u32;
    for e in &mut entries {
        if (e.flags & SOUND_FLAG_STREAM) == 0 {
            e.data_offset += data_base;
        }
    }
    let total_bank_bytes = (data_base as usize) + resident_payload.len();
    let hdr = SoundBankHeader {
        magic: SOUND_BANK_MAGIC,
        version: SOUND_BANK_VERSION,
        entry_count: entries.len() as u16,
        stream_count: streams.len() as u16,
        stream_buf_budget_kb: STREAM_TOTAL_BUF_KB as u16,
        length_limit_ms: DEFAULT_STREAM_LENGTH_LIMIT_MS,
        total_bytes: total_bank_bytes as u32,
        _pad: 0,
    };
    let mut bank_bytes = Vec::with_capacity(total_bank_bytes);
    bank_bytes.extend_from_slice(bytes_of(&hdr));
    for e in &entries {
        bank_bytes.extend_from_slice(bytes_of(e));
    }
    bank_bytes.extend_from_slice(&resident_payload);

    let stream_disk_bytes: usize = streams.iter().map(|s| s.bytes.len()).sum();
    let resident_count = entries.iter().filter(|e| (e.flags & SOUND_FLAG_STREAM) == 0).count();
    let stream_count = streams.len();
    let bank_kb = ((bank_bytes.len() + 1023) / 1024) as u32;
    Ok(CookedAudioMission {
        bank_bytes,
        streams,
        stats: CookedAudioStats {
            entry_count: entries.len(),
            bank_bytes: total_bank_bytes,
            stream_buf_kb: STREAM_TOTAL_BUF_KB,
            total_audio_ram_kb: bank_kb + STREAM_TOTAL_BUF_KB,
            resident_count,
            stream_count,
            stream_disk_bytes,
            music_snr_db,
            length_limit_ms: DEFAULT_STREAM_LENGTH_LIMIT_MS,
            has_subtitles: false,
        },
    })
}


/// Cook `packs/<map>/script_audio.hpak`: indexed IMA-ADPCM sub-streams for EVERY
/// `sound_impulse_start` (dialogue/SFX) and `sound_looping_start` (cutscene/mission music)
/// referenced by retail `scnr` HaloScript! Streams from Memory Stick with only 4 KB RAM.
pub fn cook_script_audio_pack(map: &HaloMap) -> Result<(Vec<u8>, usize), String> {
    use std::collections::HashMap;
    use pack_format::prop_pack::fnv1a_lower;

    let sp = halo_tags::script::extract_full_script_pack(map)?;
    let sdata = &sp.string_data;
    let read_str = |off: u32| -> &str {
        let o = off as usize;
        if o >= sdata.len() {
            return "";
        }
        let end = sdata[o..].iter().position(|&b| b == 0).map(|i| o + i).unwrap_or(sdata.len());
        core::str::from_utf8(&sdata[o..end]).unwrap_or("")
    };

    // Collect unique `(path_lower, is_loop)` pairs referenced by HaloScript
    let mut wanted: Vec<(String, bool)> = Vec::new();
    let mut seen: HashMap<u32, usize> = HashMap::new();
    for node in &sp.nodes {
        if !node.valid || (node.flags & 1) != 0 {
            continue;
        }
        let child = (node.data & 0xFFFF) as usize;
        if child >= sp.nodes.len() {
            continue;
        }
        let fn_node = &sp.nodes[child];
        let fn_name = read_str(fn_node.str_off);
        let is_loop = if fn_name == "sound_impulse_start" {
            false
        } else if fn_name == "sound_looping_start" {
            true
        } else {
            continue;
        };
        let arg0 = fn_node.next_node as usize;
        if arg0 >= sp.nodes.len() {
            continue;
        }
        let snd_path = read_str(sp.nodes[arg0].str_off).trim();
        if snd_path.is_empty() || snd_path.eq_ignore_ascii_case("none") {
            continue;
        }
        let h = fnv1a_lower(snd_path.as_bytes());
        if !seen.contains_key(&h) && wanted.len() < 256 {
            seen.insert(h, wanted.len());
            wanted.push((snd_path.to_string(), is_loop));
        }
    }
    // Tier 1: Also cook every retail voice line referenced by `scnr.ai_conversations`!
    for cv in &sp.ai_convs {
        for ln in &cv.lines {
            if !ln.sound_path.is_empty() && wanted.len() < 256 {
                let h = fnv1a_lower(ln.sound_path.as_bytes());
                if !seen.contains_key(&h) {
                    seen.insert(h, wanted.len());
                    wanted.push((ln.sound_path.clone(), false));
                }
            }
        }
    }

    // Helper: resolve an `lsnd` tag path to `(snd_path, should_loop)`.
    // Exact Halo CE Xbox `sound_looping_track` (160 B) tag_reference ID offsets:
    //   +0x3C = start (`in`), +0x4C = loop (`loops`), +0x5C = end (`out` 3-5s fade-out!),
    //   +0x8C = alt_loop (`alt_loops`), +0x9C = alt_end (`alt_out`).
    // Cutscene foley / sinomatixx cues (`a10_cryoexit_foley`, `a30_insertion_foley`, etc.)
    // are one-shot tracks (never called with `sound_looping_stop`) and MUST NOT loop!
    let resolve_lsnd_snd = |lsnd_path: &str| -> Option<(String, bool)> {
        let lp_low = lsnd_path.to_ascii_lowercase();
        let is_oneshot_cue = lp_low.contains("foley")
            || lp_low.contains("cryoexit")
            || lp_low.contains("sinomatixx");
        if let Some(ltag) = map.tags.iter().find(|t| t.class == *b"dnsl" && t.path.eq_ignore_ascii_case(lsnd_path)) {
            if ltag.data_va >= map.magic_delta {
                let lo = (ltag.data_va - map.magic_delta) as usize;
                if lo + 0x44 <= map.data.len() {
                    let tcnt = u32::from_le_bytes(map.data[lo + 0x3C..lo + 0x40].try_into().ok()?) as usize;
                    let tva = u32::from_le_bytes(map.data[lo + 0x40..lo + 0x44].try_into().ok()?);
                    if tcnt > 0 && tva >= map.magic_delta {
                        let tb = (tva - map.magic_delta) as usize;
                        // Prefer +0x4C (`loop`) FIRST, NEVER +0x5C (`out` 3.6s fade-out sting)!
                        for (off, loops_here) in [(0x4Cusize, true), (0x8C, true), (0x3C, false), (0x5C, false), (0x9C, false)] {
                            if tb + off + 4 <= map.data.len() {
                                let tid = u32::from_le_bytes(map.data[tb + off..tb + off + 4].try_into().ok()?);
                                if let Some(st) = map.tags.iter().find(|t| t.id == tid && t.class == *b"!dns") {
                                    return Some((st.path.clone(), loops_here && !is_oneshot_cue));
                                }
                            }
                        }
                        for off in (0..160usize).step_by(4) {
                            if tb + off + 4 <= map.data.len() {
                                let tid = u32::from_le_bytes(map.data[tb + off..tb + off + 4].try_into().ok()?);
                                if let Some(st) = map.tags.iter().find(|t| t.id == tid && t.class == *b"!dns") {
                                    return Some((st.path.clone(), !is_oneshot_cue));
                                }
                            }
                        }
                    }
                }
            }
        }
        // Fallback: direct `snd!` tag with exact same path
        if let Some(t) = map.tags.iter().find(|t| t.class == *b"!dns" && t.path.eq_ignore_ascii_case(lsnd_path)) {
            return Some((t.path.clone(), !is_oneshot_cue));
        }
        None
    };

    let mut entries: Vec<ScriptAudioEntry> = Vec::new();
    let mut payloads: Vec<Vec<u8>> = Vec::new();

    for (path, is_loop) in &wanted {
        let (snd_opt, actual_loop) = if *is_loop {
            if let Some((sp, should_loop)) = resolve_lsnd_snd(path) {
                (extract_sound_by_name(map, &sp, true), should_loop)
            } else {
                (None, false)
            }
        } else {
            (extract_sound_by_name(map, path, false), false)
        };
        let Some(snd) = snd_opt else {
            continue;
        };
        if snd.adpcm_data.is_empty() {
            continue;
        }
        // Normalize to 22,050 Hz mono 4-bit IMA-ADPCM (11 KB/s, clean on PSP & tiny on Memory Stick!)
        let (mut adpcm, channels, _snr) = normalize_sound(&snd, false);
        let blk_sz = if channels == 2 { XBOX_ADPCM_STEREO_BLOCK_BYTES } else { XBOX_ADPCM_MONO_BLOCK_BYTES };
        // Cap long looping tracks at 90s (~1 MB) and dialogue/one-shots at 45s so pack stays compact
        let max_blocks = if *is_loop { (90 * 22_050) / XBOX_ADPCM_BLOCK_SAMPLES } else { (45 * 22_050) / XBOX_ADPCM_BLOCK_SAMPLES };
        if adpcm.len() > max_blocks * blk_sz {
            adpcm.truncate(max_blocks * blk_sz);
        }
        let blocks = adpcm.len() / blk_sz;
        if blocks == 0 {
            continue;
        }
        let duration_ms = ((blocks * XBOX_ADPCM_BLOCK_SAMPLES) as u64 * 1000 / 22_050) as u32;
        // Exact OpenCE `game_sound.c:542` (`definition->longest_permutation_length * TICKS_PER_SECOND / 1000`)
        // so HaloScript `(sleep (sound_impulse_time ...))` matches retail Halo CE to the exact tick!
        let duration_ticks = if !*is_loop && snd.longest_permutation_ms > 0 && snd.longest_permutation_ms < 120_000 {
            ((snd.longest_permutation_ms as u64 * 30) / 1000).clamp(1, 6000) as u16
        } else {
            ((duration_ms as u64 * 30 + 500) / 1000).clamp(15, 6000) as u16
        };
        let sh = StreamHeader {
            magic: STREAM_MAGIC,
            version: STREAM_VERSION,
            sound_id: if *is_loop { SoundId::MusicLoop as u16 } else { SoundId::DialogIntro as u16 },
            channels,
            is_looping: if actual_loop { 1 } else { 0 },
            sample_rate: 22_050,
            data_bytes: adpcm.len() as u32,
            duration_ms,
        };
        let mut sub = Vec::with_capacity(core::mem::size_of::<StreamHeader>() + adpcm.len());
        sub.extend_from_slice(bytes_of(&sh));
        sub.extend_from_slice(&adpcm);
        // 4-byte align sub-stream
        while (sub.len() & 3) != 0 {
            sub.push(0);
        }
        entries.push(ScriptAudioEntry {
            name_hash: fnv1a_lower(path.as_bytes()),
            sub_offset: 0,
            sub_bytes: sub.len() as u32,
            channels,
            is_loop: if actual_loop { 1 } else { 0 },
            duration_ticks,
        });
        payloads.push(sub);
    }

    let hdr_sz = core::mem::size_of::<ScriptAudioHeader>();
    let tbl_sz = entries.len() * core::mem::size_of::<ScriptAudioEntry>();
    let mut cur_off = (hdr_sz + tbl_sz) as u32;
    for (e, sub) in entries.iter_mut().zip(payloads.iter()) {
        e.sub_offset = cur_off;
        cur_off += sub.len() as u32;
    }

    let hdr = ScriptAudioHeader {
        magic: SCRIPT_AUDIO_MAGIC,
        version: SCRIPT_AUDIO_VERSION,
        entry_count: entries.len() as u32,
        entries_off: hdr_sz as u32,
    };
    let mut out = Vec::with_capacity(cur_off as usize);
    out.extend_from_slice(bytes_of(&hdr));
    for e in &entries {
        out.extend_from_slice(bytes_of(e));
    }
    for sub in &payloads {
        out.extend_from_slice(sub);
    }
    Ok((out, entries.len()))
}
