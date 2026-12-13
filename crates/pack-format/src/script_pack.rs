//! Compact binary compiled HaloScript bytecode & cutscene pack (`packs/<map>/scripts.hpak`, Phase 10E).
//!
//! 100% data-driven `#![no_std]` zero-allocation format storing retail Halo CE `scnr` data:
//! - Canonicalized HaloScript AST syntax nodes (`PackHsNode`, 16 bytes each)
//! - Script entry points (`startup`, `dormant`, `continuous`, `static`, `stub`)
//! - Global variable declarations & initializer AST roots
//! - Oriented 3D trigger volumes (`scnr.trigger_volumes`)
//! - Cutscene camera points (`scnr.cutscene_camera_points`, 104-byte retail stride)
//! - Cutscene flags (`scnr.cutscene_flags`) for teleports, facing & nav points
//! - Cutscene titles (`scnr.cutscene_titles`)
//! - Retail HUD messages (`hmt `) converted to ASCII with PSP button prompts
//! - Raw HaloScript string table (`scnr.script_string_data`)

use core::mem::size_of;

pub const SCRIPT_PACK_MAGIC: [u8; 4] = *b"HSCR";
pub const SCRIPT_PACK_VERSION: u32 = 6;

pub const HS_NODE_NONE: u16 = 0xFFFF;

pub const HS_SCRIPT_STARTUP: u8 = 0;
pub const HS_SCRIPT_DORMANT: u8 = 1;
pub const HS_SCRIPT_CONTINUOUS: u8 = 2;
pub const HS_SCRIPT_STATIC: u8 = 3;
pub const HS_SCRIPT_STUB: u8 = 4;

// PackHsNode::flags bits (matching retail Halo CE hs_syntax_node flags + VALID bit)
pub const HS_FLAG_PRIMITIVE: u8 = 1 << 0;
pub const HS_FLAG_SCRIPT: u8 = 1 << 1;
pub const HS_FLAG_GLOBAL: u8 = 1 << 2;
pub const HS_FLAG_VALID: u8 = 1 << 3;

// Retail Halo CE hs_type values
pub const HS_TYPE_FUNCTION_NAME: u8 = 2;
pub const HS_TYPE_VOID: u8 = 4;
pub const HS_TYPE_BOOL: u8 = 5;
pub const HS_TYPE_REAL: u8 = 6;
pub const HS_TYPE_SHORT: u8 = 7;
pub const HS_TYPE_LONG: u8 = 8;
pub const HS_TYPE_STRING: u8 = 9;
pub const HS_TYPE_SCRIPT: u8 = 10;
pub const HS_TYPE_TRIGGER_VOLUME: u8 = 11;
pub const HS_TYPE_CUTSCENE_FLAG: u8 = 12;
pub const HS_TYPE_CUTSCENE_CAMERA_POINT: u8 = 13;
pub const HS_TYPE_CUTSCENE_TITLE: u8 = 14;
pub const HS_TYPE_CUTSCENE_RECORDING: u8 = 15;
pub const HS_TYPE_DEVICE_GROUP: u8 = 16;
pub const HS_TYPE_AI: u8 = 17;
pub const HS_TYPE_AI_COMMAND_LIST: u8 = 18;
pub const HS_TYPE_CONVERSATION: u8 = 20;
pub const HS_TYPE_HUD_MESSAGE: u8 = 22;
pub const HS_TYPE_OBJECT_LIST: u8 = 23;
pub const HS_TYPE_SOUND: u8 = 24;
pub const HS_TYPE_EFFECT: u8 = 25;
pub const HS_TYPE_DAMAGE: u8 = 26;
pub const HS_TYPE_LOOPING_SOUND: u8 = 27;
pub const HS_TYPE_GAME_DIFFICULTY: u8 = 32;
pub const HS_TYPE_TEAM: u8 = 33;
pub const HS_TYPE_OBJECT: u8 = 37;
pub const HS_TYPE_UNIT: u8 = 38;
pub const HS_TYPE_VEHICLE: u8 = 39;
pub const HS_TYPE_WEAPON: u8 = 40;
pub const HS_TYPE_DEVICE: u8 = 41;
pub const HS_TYPE_SCENERY: u8 = 42;
pub const HS_TYPE_OBJECT_NAME: u8 = 43;

/// Canonicalized HaloScript built-in opcode IDs (resolved by name at cook time for O(1) PSP dispatch).
pub mod hs_op {
    pub const UNKNOWN: u16 = 0;

    // Core special forms & control flow (1..39)
    pub const BEGIN: u16 = 1;
    pub const BEGIN_RANDOM: u16 = 2;
    pub const IF: u16 = 3;
    pub const COND: u16 = 4;
    pub const SET: u16 = 5;
    pub const AND: u16 = 6;
    pub const OR: u16 = 7;
    pub const NOT: u16 = 8;
    pub const ADD: u16 = 9;
    pub const SUB: u16 = 10;
    pub const MUL: u16 = 11;
    pub const DIV: u16 = 12;
    pub const MIN: u16 = 13;
    pub const MAX: u16 = 14;
    pub const EQ: u16 = 15;
    pub const NEQ: u16 = 16;
    pub const GT: u16 = 17;
    pub const LT: u16 = 18;
    pub const GTE: u16 = 19;
    pub const LTE: u16 = 20;
    pub const SLEEP: u16 = 21;
    pub const SLEEP_FOREVER: u16 = 22;
    pub const SLEEP_UNTIL: u16 = 23;
    pub const WAKE: u16 = 24;
    pub const RANDOM_RANGE: u16 = 25;
    pub const REAL_RANDOM_RANGE: u16 = 26;
    pub const PRINT: u16 = 27;
    pub const UNIT_CAST: u16 = 28;

    // Players, objects & trigger volumes (40..79)
    pub const PLAYERS: u16 = 40;
    pub const LIST_GET: u16 = 41;
    pub const LIST_COUNT: u16 = 42;
    pub const VOLUME_TEST_OBJECTS: u16 = 43;
    pub const VOLUME_TEST_OBJECTS_ALL: u16 = 44;
    pub const VOLUME_TELEPORT_PLAYERS_NOT_INSIDE: u16 = 45;
    pub const OBJECT_TELEPORT: u16 = 46;
    pub const OBJECT_SET_FACING: u16 = 47;
    pub const OBJECT_CREATE: u16 = 48;
    pub const OBJECT_CREATE_ANEW: u16 = 49;
    pub const OBJECT_DESTROY: u16 = 50;
    pub const OBJECT_DESTROY_ALL: u16 = 51;
    pub const OBJECTS_CAN_SEE_OBJECT: u16 = 52;
    pub const OBJECTS_CAN_SEE_FLAG: u16 = 53;
    pub const OBJECTS_PREDICT: u16 = 54;
    pub const OBJECT_TYPE_PREDICT: u16 = 55;
    pub const EFFECT_NEW: u16 = 56;
    pub const EFFECT_NEW_ON_OBJECT_MARKER: u16 = 57;
    pub const DAMAGE_OBJECT: u16 = 58;
    pub const DAMAGE_NEW: u16 = 59;
    pub const UNIT_SET_ENTERABLE_BY_PLAYER: u16 = 60;
    pub const UNIT_SUSPENDED: u16 = 61;
    pub const UNIT_GET_HEALTH: u16 = 62;
    pub const UNIT_GET_SHIELD: u16 = 63;
    pub const UNIT_GET_TOTAL_GRENADE_COUNT: u16 = 64;
    pub const UNIT_SET_MAXIMUM_VITALITY: u16 = 65;
    pub const UNIT_SET_CURRENT_VITALITY: u16 = 66;
    pub const UNITS_SET_CURRENT_VITALITY: u16 = 67;
    pub const UNIT_HAS_WEAPON_READIED: u16 = 68;
    pub const PLAYER_ENABLE_INPUT: u16 = 69;
    pub const PLAYER_CAMERA_CONTROL: u16 = 70;
    pub const PLAYER_ADD_EQUIPMENT: u16 = 71;
    pub const PLAYER_ACTION_TEST_RESET: u16 = 72;
    pub const PLAYER_ACTION_TEST_PRIMARY_TRIGGER: u16 = 73;
    pub const PLAYER_ACTION_TEST_GRENADE_TRIGGER: u16 = 74;
    pub const PLAYER_ACTION_TEST_ACTION: u16 = 75;
    pub const PLAYER_ACTION_TEST_ACCEPT: u16 = 76;
    pub const PLAYER_ACTION_TEST_BACK: u16 = 77;
    pub const PLAYER_ACTION_TEST_LOOK_UP: u16 = 78;
    pub const PLAYER_ACTION_TEST_LOOK_DOWN: u16 = 79;
    pub const PLAYER_ACTION_TEST_LOOK_LEFT: u16 = 80;
    pub const PLAYER_ACTION_TEST_LOOK_RIGHT: u16 = 81;
    pub const PLAYER_ACTION_TEST_LOOK_ALL: u16 = 82;
    pub const PLAYER0_LOOK_INVERT_PITCH: u16 = 83;
    pub const PLAYER0_LOOK_PITCH_IS_INVERTED: u16 = 84;

    // Devices & doors (90..99)
    pub const DEVICE_SET_POWER: u16 = 90;
    pub const DEVICE_GET_POWER: u16 = 91;
    pub const DEVICE_SET_POSITION: u16 = 92;
    pub const DEVICE_GET_POSITION: u16 = 93;
    pub const DEVICE_SET_POSITION_IMMEDIATE: u16 = 94;
    pub const DEVICE_GROUP_GET: u16 = 95;
    pub const DEVICE_GROUP_SET: u16 = 96;
    pub const DEVICE_OPERATES_AUTOMATICALLY_SET: u16 = 97;

    // AI & vehicles (100..129)
    pub const AI_PLACE: u16 = 100;
    pub const AI_KILL: u16 = 101;
    pub const AI_ERASE: u16 = 102;
    pub const AI_ERASE_ALL: u16 = 103;
    pub const AI_FREE: u16 = 104;
    pub const AI_MIGRATE: u16 = 105;
    pub const AI_ALLEGIANCE: u16 = 106;
    pub const AI_ALLEGIANCE_REMOVE: u16 = 107;
    pub const AI_LIVING_COUNT: u16 = 108;
    pub const AI_LIVING_FRACTION: u16 = 109;
    pub const AI_STRENGTH: u16 = 110;
    pub const AI_ACTORS: u16 = 111;
    pub const AI_COMMAND_LIST: u16 = 112;
    pub const AI_COMMAND_LIST_BY_UNIT: u16 = 113;
    pub const AI_COMMAND_LIST_STATUS: u16 = 114;
    pub const AI_RETREAT: u16 = 115;
    pub const AI_BERSERK: u16 = 116;
    pub const AI_BRAINDEAD: u16 = 117;
    pub const AI_CONVERSATION: u16 = 118;
    pub const AI_CONVERSATION_STATUS: u16 = 119;
    pub const AI_CONVERSATION_STOP: u16 = 120;
    pub const AI_GO_TO_VEHICLE: u16 = 121;
    pub const VEHICLE_LOAD_MAGIC: u16 = 122;
    pub const VEHICLE_UNLOAD: u16 = 123;
    pub const VEHICLE_HOVER: u16 = 124;
    pub const VEHICLE_TEST_SEAT_LIST: u16 = 125;
    pub const VEHICLE_RIDERS: u16 = 126;

    // Camera, cutscenes & recordings (130..154)
    pub const CAMERA_CONTROL: u16 = 130;
    pub const CAMERA_SET: u16 = 131;
    pub const CAMERA_SET_RELATIVE: u16 = 132;
    pub const CAMERA_SET_FIRST_PERSON: u16 = 133;
    pub const CAMERA_TIME: u16 = 134;
    pub const FADE_IN: u16 = 135;
    pub const FADE_OUT: u16 = 136;
    pub const CINEMATIC_START: u16 = 137;
    pub const CINEMATIC_STOP: u16 = 138;
    pub const CINEMATIC_SKIP_START_INTERNAL: u16 = 139;
    pub const CINEMATIC_SKIP_STOP_INTERNAL: u16 = 140;
    pub const GAME_SKIP_TICKS: u16 = 141;
    pub const CINEMATIC_SHOW_LETTERBOX: u16 = 141;
    pub const CINEMATIC_SET_TITLE: u16 = 142;
    pub const RECORDING_PLAY: u16 = 143;
    pub const RECORDING_PLAY_AND_DELETE: u16 = 144;
    pub const RECORDING_PLAY_AND_HOVER: u16 = 145;
    pub const RECORDING_KILL: u16 = 146;
    pub const RECORDING_TIME: u16 = 147;
    pub const CUSTOM_ANIMATION: u16 = 148;
    pub const UNIT_GET_CUSTOM_ANIMATION_TIME: u16 = 149;

    // BSP, game state & checkpoints (155..179)
    pub const SWITCH_BSP: u16 = 155;
    pub const STRUCTURE_BSP_INDEX: u16 = 156;
    pub const GAME_TIME: u16 = 157;
    pub const GAME_DIFFICULTY_GET: u16 = 158;
    pub const GAME_DIFFICULTY_GET_REAL: u16 = 159;
    pub const GAME_WON: u16 = 160;
    pub const GAME_LOST: u16 = 161;
    pub const GAME_SAFE_TO_SAVE: u16 = 162;
    pub const GAME_ALL_QUIET: u16 = 163;
    pub const GAME_SAFE_TO_SPEAK: u16 = 164;
    pub const GAME_IS_COOPERATIVE: u16 = 165;
    pub const GAME_SAVE: u16 = 166;
    pub const GAME_SAVE_NO_TIMEOUT: u16 = 167;
    pub const GAME_SAVE_TOTALLY_UNSAFE: u16 = 168;
    pub const GAME_SAVING: u16 = 169;
    pub const GAME_REVERT: u16 = 170;
    pub const GAME_REVERTED: u16 = 171;

    // Audio & HUD (180..209)
    pub const SOUND_IMPULSE_START: u16 = 180;
    pub const SOUND_IMPULSE_TIME: u16 = 181;
    pub const SOUND_IMPULSE_STOP: u16 = 182;
    pub const SOUND_LOOPING_START: u16 = 183;
    pub const SOUND_LOOPING_STOP: u16 = 184;
    pub const SOUND_LOOPING_SET_ALTERNATE: u16 = 185;
    pub const SHOW_HUD: u16 = 186;
    pub const SHOW_HUD_HELP_TEXT: u16 = 187;
    pub const ENABLE_HUD_HELP_FLASH: u16 = 188;
    pub const HUD_SET_HELP_TEXT: u16 = 189;
    pub const HUD_SET_OBJECTIVE_TEXT: u16 = 190;
    pub const HUD_SHOW_HEALTH: u16 = 191;
    pub const HUD_SHOW_SHIELD: u16 = 192;
    pub const HUD_SHOW_MOTION_SENSOR: u16 = 193;
    pub const HUD_SHOW_CROSSHAIR: u16 = 194;
    pub const ACTIVATE_TEAM_NAV_POINT_FLAG: u16 = 195;
    pub const ACTIVATE_TEAM_NAV_POINT_OBJECT: u16 = 196;
    pub const DEACTIVATE_TEAM_NAV_POINT_FLAG: u16 = 197;
    pub const DEACTIVATE_TEAM_NAV_POINT_OBJECT: u16 = 198;
    pub const OBJECT_CREATE_CONTAINING: u16 = 200;
    pub const OBJECT_CREATE_ANEW_CONTAINING: u16 = 201;
    pub const OBJECT_DESTROY_CONTAINING: u16 = 202;
    pub const OBJECT_SET_SCALE: u16 = 203;
    pub const PLAYER0_JOYSTICK_SET_IS_NORMAL: u16 = 204;
    pub const UNIT_OPEN: u16 = 205;
    pub const UNIT_CLOSE: u16 = 206;

    // Tier 0 High-Parity Opcodes (207..245)
    pub const OBJECTS_ATTACH: u16 = 207;
    pub const OBJECTS_DETACH: u16 = 208;
    pub const UNIT_ENTER_VEHICLE: u16 = 209;
    pub const UNIT_EXIT_VEHICLE: u16 = 210;
    pub const UNIT_SET_SEAT: u16 = 211;
    pub const CINEMATIC_SET_NEAR_CLIP_DISTANCE: u16 = 242;
    pub const UNIT_STOP_CUSTOM_ANIMATION: u16 = 212;
    pub const UNIT_SET_EMOTION: u16 = 213;
    pub const UNIT_DOESNT_DROP_ITEMS: u16 = 214;
    pub const OBJECT_CANNOT_TAKE_DAMAGE: u16 = 215;
    pub const OBJECT_CAN_TAKE_DAMAGE: u16 = 216;
    pub const OBJECT_BEAUTIFY: u16 = 217;
    pub const OBJECT_PVS_ACTIVATE: u16 = 218;
    pub const OBJECT_PVS_SET_CAMERA: u16 = 219;
    pub const AI_LINK_ACTIVATION: u16 = 220;
    pub const AI_MAGICALLY_SEE_ENCOUNTER: u16 = 221;
    pub const AI_MAGICALLY_SEE_PLAYERS: u16 = 222;
    pub const AI_PLAYFIGHT: u16 = 223;
    pub const AI_DEFEND: u16 = 224;
    pub const AI_FOLLOW_TARGET_PLAYERS: u16 = 225;
    pub const AI_TRY_TO_FIGHT: u16 = 226;
    pub const AI_TRY_TO_FIGHT_PLAYER: u16 = 227;
    pub const AI_ATTACH_FREE: u16 = 228;
    pub const AI_DETACH: u16 = 229;
    pub const AI_COMMAND_LIST_ADVANCE: u16 = 230;
    pub const HUD_BLINK_HEALTH: u16 = 231;
    pub const HUD_BLINK_SHIELD: u16 = 232;
    pub const HUD_BLINK_MOTION_SENSOR: u16 = 233;
    pub const CINEMATIC_SCREEN_EFFECT_START: u16 = 234;
    pub const CINEMATIC_SCREEN_EFFECT_SET_CONVOLUTION: u16 = 235;
    pub const CINEMATIC_SCREEN_EFFECT_STOP: u16 = 236;
    // Tier 2 OpenCE hull-breach / explosion camera shake (80 call sites in a10!)
    pub const PLAYER_EFFECT_SET_MAX_TRANSLATION: u16 = 237;
    pub const PLAYER_EFFECT_SET_MAX_ROTATION: u16 = 238;
    pub const PLAYER_EFFECT_SET_MAX_RUMBLE: u16 = 239;
    pub const PLAYER_EFFECT_START: u16 = 240;
    pub const PLAYER_EFFECT_STOP: u16 = 241;

    /// Map a retail HaloScript built-in function name to its canonical `u16` opcode at cook time.
    pub fn from_name(name: &str) -> u16 {
        match name {
            "begin" => BEGIN,
            "begin_random" => BEGIN_RANDOM,
            "if" => IF,
            "cond" => COND,
            "set" => SET,
            "and" => AND,
            "or" => OR,
            "not" => NOT,
            "+" => ADD,
            "-" => SUB,
            "*" => MUL,
            "/" => DIV,
            "min" => MIN,
            "max" => MAX,
            "=" => EQ,
            "!=" => NEQ,
            ">" => GT,
            "<" => LT,
            ">=" => GTE,
            "<=" => LTE,
            "sleep" => SLEEP,
            "sleep_forever" => SLEEP_FOREVER,
            "sleep_until" => SLEEP_UNTIL,
            "wake" => WAKE,
            "random_range" => RANDOM_RANGE,
            "real_random_range" => REAL_RANDOM_RANGE,
            "print" => PRINT,
            "unit" => UNIT_CAST,
            "players" => PLAYERS,
            "list_get" => LIST_GET,
            "list_count" => LIST_COUNT,
            "volume_test_objects" => VOLUME_TEST_OBJECTS,
            "volume_test_objects_all" => VOLUME_TEST_OBJECTS_ALL,
            "volume_teleport_players_not_inside" => VOLUME_TELEPORT_PLAYERS_NOT_INSIDE,
            "object_teleport" => OBJECT_TELEPORT,
            "object_set_facing" => OBJECT_SET_FACING,
            "object_create" => OBJECT_CREATE,
            "object_create_anew" => OBJECT_CREATE_ANEW,
            "object_destroy" => OBJECT_DESTROY,
            "object_destroy_all" => OBJECT_DESTROY_ALL,
            "object_create_containing" => OBJECT_CREATE_CONTAINING,
            "object_create_anew_containing" => OBJECT_CREATE_ANEW_CONTAINING,
            "object_destroy_containing" => OBJECT_DESTROY_CONTAINING,
            "object_set_scale" => OBJECT_SET_SCALE,
            "player0_joystick_set_is_normal" => PLAYER0_JOYSTICK_SET_IS_NORMAL,
            "unit_open" => UNIT_OPEN,
            "unit_close" => UNIT_CLOSE,
            "objects_can_see_object" => OBJECTS_CAN_SEE_OBJECT,
            "objects_can_see_flag" => OBJECTS_CAN_SEE_FLAG,
            "objects_predict" => OBJECTS_PREDICT,
            "object_type_predict" => OBJECT_TYPE_PREDICT,
            "effect_new" => EFFECT_NEW,
            "effect_new_on_object_marker" => EFFECT_NEW_ON_OBJECT_MARKER,
            "damage_object" => DAMAGE_OBJECT,
            "damage_new" => DAMAGE_NEW,
            "unit_set_enterable_by_player" => UNIT_SET_ENTERABLE_BY_PLAYER,
            "unit_suspended" => UNIT_SUSPENDED,
            "unit_get_health" => UNIT_GET_HEALTH,
            "unit_get_shield" => UNIT_GET_SHIELD,
            "unit_get_total_grenade_count" => UNIT_GET_TOTAL_GRENADE_COUNT,
            "unit_set_maximum_vitality" => UNIT_SET_MAXIMUM_VITALITY,
            "unit_set_current_vitality" => UNIT_SET_CURRENT_VITALITY,
            "units_set_current_vitality" => UNITS_SET_CURRENT_VITALITY,
            "unit_has_weapon_readied" => UNIT_HAS_WEAPON_READIED,
            "player_enable_input" => PLAYER_ENABLE_INPUT,
            "player_camera_control" => PLAYER_CAMERA_CONTROL,
            "player_add_equipment" => PLAYER_ADD_EQUIPMENT,
            "player_action_test_reset" => PLAYER_ACTION_TEST_RESET,
            "player_action_test_primary_trigger" => PLAYER_ACTION_TEST_PRIMARY_TRIGGER,
            "player_action_test_grenade_trigger" => PLAYER_ACTION_TEST_GRENADE_TRIGGER,
            "player_action_test_action" => PLAYER_ACTION_TEST_ACTION,
            "player_action_test_accept" => PLAYER_ACTION_TEST_ACCEPT,
            "player_action_test_back" => PLAYER_ACTION_TEST_BACK,
            "player_action_test_look_relative_up" => PLAYER_ACTION_TEST_LOOK_UP,
            "player_action_test_look_relative_down" => PLAYER_ACTION_TEST_LOOK_DOWN,
            "player_action_test_look_relative_left" => PLAYER_ACTION_TEST_LOOK_LEFT,
            "player_action_test_look_relative_right" => PLAYER_ACTION_TEST_LOOK_RIGHT,
            "player_action_test_look_relative_all_directions" => PLAYER_ACTION_TEST_LOOK_ALL,
            "player0_look_invert_pitch" => PLAYER0_LOOK_INVERT_PITCH,
            "player0_look_pitch_is_inverted" => PLAYER0_LOOK_PITCH_IS_INVERTED,
            "device_set_power" => DEVICE_SET_POWER,
            "device_get_power" => DEVICE_GET_POWER,
            "device_set_position" => DEVICE_SET_POSITION,
            "device_get_position" => DEVICE_GET_POSITION,
            "device_set_position_immediate" => DEVICE_SET_POSITION_IMMEDIATE,
            "device_group_get" => DEVICE_GROUP_GET,
            "device_group_set" => DEVICE_GROUP_SET,
            "device_operates_automatically_set" => DEVICE_OPERATES_AUTOMATICALLY_SET,
            "ai_place" => AI_PLACE,
            "ai_kill" => AI_KILL,
            "ai_erase" => AI_ERASE,
            "ai_erase_all" => AI_ERASE_ALL,
            "ai_free" => AI_FREE,
            "ai_migrate" => AI_MIGRATE,
            "ai_allegiance" => AI_ALLEGIANCE,
            "ai_allegiance_remove" => AI_ALLEGIANCE_REMOVE,
            "ai_living_count" => AI_LIVING_COUNT,
            "ai_living_fraction" => AI_LIVING_FRACTION,
            "ai_strength" => AI_STRENGTH,
            "ai_actors" => AI_ACTORS,
            "ai_command_list" => AI_COMMAND_LIST,
            "ai_command_list_by_unit" => AI_COMMAND_LIST_BY_UNIT,
            "ai_command_list_status" => AI_COMMAND_LIST_STATUS,
            "ai_retreat" => AI_RETREAT,
            "ai_berserk" => AI_BERSERK,
            "ai_braindead" => AI_BRAINDEAD,
            "ai_conversation" => AI_CONVERSATION,
            "ai_conversation_status" => AI_CONVERSATION_STATUS,
            "ai_conversation_stop" => AI_CONVERSATION_STOP,
            "ai_go_to_vehicle" => AI_GO_TO_VEHICLE,
            "vehicle_load_magic" => VEHICLE_LOAD_MAGIC,
            "vehicle_unload" => VEHICLE_UNLOAD,
            "vehicle_hover" => VEHICLE_HOVER,
            "vehicle_test_seat_list" => VEHICLE_TEST_SEAT_LIST,
            "vehicle_riders" => VEHICLE_RIDERS,
            "camera_control" => CAMERA_CONTROL,
            "camera_set" => CAMERA_SET,
            "camera_set_relative" => CAMERA_SET_RELATIVE,
            "camera_set_first_person" => CAMERA_SET_FIRST_PERSON,
            "camera_time" => CAMERA_TIME,
            "fade_in" => FADE_IN,
            "fade_out" => FADE_OUT,
            "cinematic_start" => CINEMATIC_START,
            "cinematic_stop" => CINEMATIC_STOP,
            "cinematic_skip_start_internal" => CINEMATIC_SKIP_START_INTERNAL,
            "cinematic_skip_stop_internal" => CINEMATIC_SKIP_STOP_INTERNAL,
            "game_skip_ticks" => GAME_SKIP_TICKS,
            "cinematic_show_letterbox" => CINEMATIC_SHOW_LETTERBOX,
            "cinematic_set_title" => CINEMATIC_SET_TITLE,
            "recording_play" => RECORDING_PLAY,
            "recording_play_and_delete" => RECORDING_PLAY_AND_DELETE,
            "recording_play_and_hover" => RECORDING_PLAY_AND_HOVER,
            "recording_kill" => RECORDING_KILL,
            "recording_time" => RECORDING_TIME,
            "custom_animation" => CUSTOM_ANIMATION,
            "unit_get_custom_animation_time" => UNIT_GET_CUSTOM_ANIMATION_TIME,
            "switch_bsp" => SWITCH_BSP,
            "structure_bsp_index" => STRUCTURE_BSP_INDEX,
            "game_time" => GAME_TIME,
            "game_difficulty_get" => GAME_DIFFICULTY_GET,
            "game_difficulty_get_real" => GAME_DIFFICULTY_GET_REAL,
            "game_won" => GAME_WON,
            "game_lost" => GAME_LOST,
            "game_safe_to_save" => GAME_SAFE_TO_SAVE,
            "game_all_quiet" => GAME_ALL_QUIET,
            "game_safe_to_speak" => GAME_SAFE_TO_SPEAK,
            "game_is_cooperative" => GAME_IS_COOPERATIVE,
            "game_save" => GAME_SAVE,
            "game_save_no_timeout" => GAME_SAVE_NO_TIMEOUT,
            "game_save_totally_unsafe" => GAME_SAVE_TOTALLY_UNSAFE,
            "game_saving" => GAME_SAVING,
            "game_revert" => GAME_REVERT,
            "game_reverted" => GAME_REVERTED,
            "sound_impulse_start" => SOUND_IMPULSE_START,
            "sound_impulse_time" => SOUND_IMPULSE_TIME,
            "sound_impulse_stop" => SOUND_IMPULSE_STOP,
            "sound_looping_start" => SOUND_LOOPING_START,
            "sound_looping_stop" => SOUND_LOOPING_STOP,
            "sound_looping_set_alternate" => SOUND_LOOPING_SET_ALTERNATE,
            "show_hud" => SHOW_HUD,
            "show_hud_help_text" => SHOW_HUD_HELP_TEXT,
            "enable_hud_help_flash" => ENABLE_HUD_HELP_FLASH,
            "hud_set_help_text" => HUD_SET_HELP_TEXT,
            "hud_set_objective_text" => HUD_SET_OBJECTIVE_TEXT,
            "hud_show_health" => HUD_SHOW_HEALTH,
            "hud_show_shield" => HUD_SHOW_SHIELD,
            "hud_show_motion_sensor" => HUD_SHOW_MOTION_SENSOR,
            "hud_show_crosshair" => HUD_SHOW_CROSSHAIR,
            "activate_team_nav_point_flag" => ACTIVATE_TEAM_NAV_POINT_FLAG,
            "activate_team_nav_point_object" => ACTIVATE_TEAM_NAV_POINT_OBJECT,
            "deactivate_team_nav_point_flag" => DEACTIVATE_TEAM_NAV_POINT_FLAG,
            "deactivate_team_nav_point_object" => DEACTIVATE_TEAM_NAV_POINT_OBJECT,
            "objects_attach" => OBJECTS_ATTACH,
            "objects_detach" => OBJECTS_DETACH,
            "unit_enter_vehicle" => UNIT_ENTER_VEHICLE,
            "unit_exit_vehicle" => UNIT_EXIT_VEHICLE,
            "unit_set_seat" => UNIT_SET_SEAT,
            "cinematic_set_near_clip_distance" => CINEMATIC_SET_NEAR_CLIP_DISTANCE,
            "unit_stop_custom_animation" => UNIT_STOP_CUSTOM_ANIMATION,
            "unit_set_emotion" => UNIT_SET_EMOTION,
            "unit_doesnt_drop_items" => UNIT_DOESNT_DROP_ITEMS,
            "object_cannot_take_damage" => OBJECT_CANNOT_TAKE_DAMAGE,
            "object_can_take_damage" => OBJECT_CAN_TAKE_DAMAGE,
            "object_beautify" => OBJECT_BEAUTIFY,
            "object_pvs_activate" => OBJECT_PVS_ACTIVATE,
            "object_pvs_set_camera" => OBJECT_PVS_SET_CAMERA,
            "ai_link_activation" => AI_LINK_ACTIVATION,
            "ai_magically_see_encounter" => AI_MAGICALLY_SEE_ENCOUNTER,
            "ai_magically_see_players" => AI_MAGICALLY_SEE_PLAYERS,
            "ai_playfight" => AI_PLAYFIGHT,
            "ai_defend" => AI_DEFEND,
            "ai_follow_target_players" => AI_FOLLOW_TARGET_PLAYERS,
            "ai_try_to_fight" => AI_TRY_TO_FIGHT,
            "ai_try_to_fight_player" => AI_TRY_TO_FIGHT_PLAYER,
            "ai_attach_free" => AI_ATTACH_FREE,
            "ai_detach" => AI_DETACH,
            "ai_command_list_advance" => AI_COMMAND_LIST_ADVANCE,
            "hud_blink_health" => HUD_BLINK_HEALTH,
            "hud_blink_shield" => HUD_BLINK_SHIELD,
            "hud_blink_motion_sensor" => HUD_BLINK_MOTION_SENSOR,
            "cinematic_screen_effect_start" => CINEMATIC_SCREEN_EFFECT_START,
            "cinematic_screen_effect_set_convolution" => CINEMATIC_SCREEN_EFFECT_SET_CONVOLUTION,
            "cinematic_screen_effect_stop" => CINEMATIC_SCREEN_EFFECT_STOP,
            "player_effect_set_max_translation" => PLAYER_EFFECT_SET_MAX_TRANSLATION,
            "player_effect_set_max_rotation" => PLAYER_EFFECT_SET_MAX_ROTATION,
            "player_effect_set_max_rumble" => PLAYER_EFFECT_SET_MAX_RUMBLE,
            "player_effect_start" => PLAYER_EFFECT_START,
            "player_effect_stop" => PLAYER_EFFECT_STOP,
            _ => UNKNOWN,
        }
    }
}

/// One packed HaloScript AST node (16 bytes, 4-byte aligned).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackHsNode {
    /// Canonical `hs_op::*` for built-ins, or `script_index` when `(flags & HS_FLAG_SCRIPT) != 0`.
    pub opcode: u16,
    pub val_type: u8,
    pub flags: u8,
    /// Sibling node index (`HS_NODE_NONE = 0xFFFF` if end of list).
    pub next_node: u16,
    pub _pad: u16,
    /// Offset into `script_string_data`.
    pub str_off: u32,
    /// Compound expr: first child node index (`u16` in low bits, `0xFFFF` if none).
    /// Primitive: immediate value (bool/short/long/f32 bits/index).
    /// Global: scenario global index (`i16` in low bits).
    pub data: u32,
}

/// One scenario script entry point (12 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackHsScript {
    pub name_hash: u32,
    pub script_type: u8,
    pub return_type: u8,
    pub root_node: u16,
    pub _pad: u32,
}

/// One scenario global variable declaration (12 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackHsGlobal {
    pub name_hash: u32,
    pub val_type: u8,
    pub _pad: u8,
    pub init_node: u16,
    pub _pad2: u32,
}

/// Oriented 3D scenario trigger volume (`scnr.trigger_volumes`, 52 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackTriggerVolume {
    pub name_hash: u32,
    pub forward: [f32; 3],
    pub up: [f32; 3],
    pub pos: [f32; 3],
    pub extents: [f32; 3],
}

/// Cutscene camera point (`scnr.cutscene_camera_points`, 32 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackCamPoint {
    pub name_hash: u32,
    pub pos: [f32; 3],
    /// `(yaw, pitch, roll)` in radians.
    pub orient: [f32; 3],
    pub fov_deg: f32,
}

/// Cutscene flag (`scnr.cutscene_flags`, 24 bytes) for teleports, facing & nav points.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackCutsceneFlag {
    pub name_hash: u32,
    pub pos: [f32; 3],
    pub facing_yaw: f32,
    pub facing_pitch: f32,
}

/// Cutscene chapter title (`scnr.cutscene_titles`, 44 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PackCutsceneTitle {
    pub name_hash: u32,
    pub fade_in_ticks: u16,
    pub up_ticks: u16,
    pub fade_out_ticks: u16,
    pub _pad: u16,
    pub text: [u8; 32],
}

impl Default for PackCutsceneTitle {
    fn default() -> Self {
        Self {
            name_hash: 0,
            fade_in_ticks: 30,
            up_ticks: 120,
            fade_out_ticks: 30,
            _pad: 0,
            text: [0; 32],
        }
    }
}

/// Retail HUD message (`hmt ` tag entry converted to ASCII, 68 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PackHudMessage {
    pub name_hash: u32,
    pub text: [u8; 128],
}

impl Default for PackHudMessage {
    fn default() -> Self {
        Self {
            name_hash: 0,
            text: [0; 128],
        }
    }
}

/// Decoded Halo CE v4 recorded animation header (`scnr.recorded_animations`, 16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackRecordedAnim {
    pub name_hash: u32,
    pub key_start: u32,
    pub key_count: u16,
    pub total_ticks: u16,
    /// Bit 0 = has significant vertical pitch (flying aircraft/dropship), Bit 1 = vehicle control stream.
    pub flags: u32,
}

/// Decoded recorded animation keyframe (12 bytes, 4-byte aligned).
/// Angles use Halo CE's exact unit (`radians = q * PI / 1000.0`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackRecKey {
    pub tick: u16,
    pub yaw_q: i16,
    pub pitch_q: i16,
    /// Forward throttle quantized `[-127, 127]` -> `[-1.0, 1.0]`.
    pub tx_q: i8,
    /// Strafe throttle quantized `[-127, 127]` -> `[-1.0, 1.0]`.
    pub ty_q: i8,
    /// Unit control flags from Halo CE recorded animation stream (`0x10` events).
    pub ctrl_flags: u16,
    pub _pad: u16,
}

/// Scenario device group (`scnr.device_groups`, 8 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackDeviceGroup {
    pub name_hash: u32,
    pub initial_value: f32,
}

/// Scenario AI command list (`scnr.command_lists`, 12 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackCmdList {
    pub cmd_start: u16,
    pub cmd_count: u16,
    pub pt_start: u16,
    pub pt_count: u16,
    pub flags: u32,
}

/// One atom in an AI command list (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackCmdAtom {
    pub atom_type: i16,
    pub modifier: i16,
    pub param1: f32,
    pub p1: i16,
    pub p2: i16,
    /// Target step index for `_ai_atom_loop` (`ai_command_definition.command_index` at +0x16).
    pub cmd_index: i16,
    /// Target scenario object name index (`ai_command_definition.object_name_index` at +0x18).
    pub obj_name_index: i16,
}

/// One 3D waypoint in an AI command list (12 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackCmdPoint {
    pub pos: [f32; 3],
}

/// Scenario AI conversation (`scnr.ai_conversations`, 8 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackAiConv {
    pub line_start: u16,
    pub line_count: u16,
    pub flags: u32,
}

/// One voice line inside an AI conversation (8 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackAiConvLine {
    pub sound_hash: u32,
    pub delay_ticks: u16,
    pub flags: u16,
}

/// Real Bungie `antr` cutscene skeletal animation clip header (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackCutAnimClip {
    /// Combined hash of `(antr_tag_path, anim_name)` for O(1) lookup by `custom_animation`.
    pub key_hash: u32,
    pub frame_start: u32,
    /// Number of 10 Hz sampled keyframes (`PackCutAnimFrame`).
    pub frame_count: u16,
    /// Original 30 Hz duration in ticks (for `unit_get_custom_animation_time`).
    pub orig_ticks: u16,
    pub flags: u32,
}

/// One 10 Hz sampled Bungie skeletal pose for all 11 articulated biped limb groups (120 bytes).
/// Limb order: `[0=pelvis(10), 1=torso(11), 2=head(12), 3=L-upperarm(13), 4=L-forearm(14),
///               5=R-upperarm(15), 6=R-forearm(16), 7=L-thigh(17), 8=L-calf(18), 9=R-thigh(19), 10=R-calf(20)]`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackCutAnimFrame {
    /// Exact model-space delta quaternion `[x, y, z, w]` (`[-127..127] -> [-1..1]`) per limb:
    /// `delta_rot[l] = anim_global_rot[l] * conj(bind_global_rot[l])`.
    pub limb_quat: [[i8; 4]; 11],
    /// Exact model-space joint displacement `[dx, dy, dz]` in millimeters (`wu = v * 0.001`) per limb:
    /// `delta_pos[l] = anim_global_pos[l] - bind_global_pos[l]`.
    pub limb_dpos: [[i16; 3]; 11],
    /// Cumulative `animation->frame_info` root displacement `[dx, dy, dz]` in mm (`wu = v * 0.001`).
    pub root_pos: [i16; 3],
    /// Cumulative `animation->frame_info` root yaw in milliradians (`rad = v * 0.001`).
    pub root_yaw: i16,
    pub _pad: u16,
}

/// Combine `(antr_path, anim_name)` hashes deterministically for `PackCutAnimClip::key_hash`.
#[inline]
pub fn cut_anim_key_hash(antr_hash: u32, anim_hash: u32) -> u32 {
    antr_hash ^ anim_hash.rotate_left(7) ^ 0x9E37_79B9
}

/// Header at offset 0 of `packs/<map>/scripts.hpak` (168 bytes, 4-byte aligned).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct ScriptPackHeader {
    pub magic: [u8; 4],
    pub version: u32,
    pub node_count: u32,
    pub nodes_off: u32,
    pub script_count: u32,
    pub scripts_off: u32,
    pub global_count: u32,
    pub globals_off: u32,
    pub volume_count: u32,
    pub volumes_off: u32,
    pub cam_point_count: u32,
    pub cam_points_off: u32,
    pub flag_count: u32,
    pub flags_off: u32,
    pub title_count: u32,
    pub titles_off: u32,
    pub hmt_count: u32,
    pub hmt_off: u32,
    pub string_bytes: u32,
    pub strings_off: u32,
    pub rec_anim_count: u32,
    pub rec_anims_off: u32,
    pub rec_key_count: u32,
    pub rec_keys_off: u32,
    pub dev_group_count: u32,
    pub dev_groups_off: u32,
    pub obj_type_count: u32,
    pub obj_types_off: u32,
    pub cmd_list_count: u32,
    pub cmd_lists_off: u32,
    pub cmd_atom_count: u32,
    pub cmd_atoms_off: u32,
    pub cmd_point_count: u32,
    pub cmd_points_off: u32,
    pub ai_conv_count: u32,
    pub ai_convs_off: u32,
    pub ai_conv_line_count: u32,
    pub ai_conv_lines_off: u32,
    pub cut_anim_count: u32,
    pub cut_anims_off: u32,
    pub cut_frame_count: u32,
    pub cut_frames_off: u32,
    pub mouth_clip_count: u32,
    pub mouth_clips_off: u32,
    pub mouth_bytes_len: u32,
    pub mouth_bytes_off: u32,
}

/// Retail Xbox `snd!` per-tick `mouth_data` index entry for 1:1 Halo CE lip-sync (12 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PackMouthClip {
    pub sound_hash: u32,
    pub byte_off: u32,
    pub byte_len: u16,
    pub _pad: u16,
}

pub fn parse_script_header(bytes: &[u8]) -> Option<&ScriptPackHeader> {
    if bytes.len() < size_of::<ScriptPackHeader>() {
        return None;
    }
    let ptr = bytes.as_ptr();
    if (ptr as usize) % core::mem::align_of::<ScriptPackHeader>() != 0 {
        return None;
    }
    let hdr = unsafe { &*(ptr as *const ScriptPackHeader) };
    if hdr.magic != SCRIPT_PACK_MAGIC || hdr.version != SCRIPT_PACK_VERSION {
        return None;
    }
    Some(hdr)
}

unsafe fn slice_at<T>(bytes: &[u8], off: u32, count: usize) -> &'_ [T] {
    let start = off as usize;
    let Some(blen) = count.checked_mul(size_of::<T>()) else {
        return &[];
    };
    let Some(end) = start.checked_add(blen) else {
        return &[];
    };
    if end > bytes.len() {
        return &[];
    }
    let ptr = bytes.as_ptr().add(start);
    if (ptr as usize) % core::mem::align_of::<T>() != 0 {
        return &[];
    }
    core::slice::from_raw_parts(ptr as *const T, count)
}

pub fn script_nodes<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [PackHsNode] {
    unsafe { slice_at(bytes, hdr.nodes_off, hdr.node_count as usize) }
}

pub fn script_entries<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [PackHsScript] {
    unsafe { slice_at(bytes, hdr.scripts_off, hdr.script_count as usize) }
}

pub fn script_globals<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [PackHsGlobal] {
    unsafe { slice_at(bytes, hdr.globals_off, hdr.global_count as usize) }
}

pub fn script_volumes<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [PackTriggerVolume] {
    unsafe { slice_at(bytes, hdr.volumes_off, hdr.volume_count as usize) }
}

pub fn script_cam_points<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [PackCamPoint] {
    unsafe { slice_at(bytes, hdr.cam_points_off, hdr.cam_point_count as usize) }
}

pub fn script_flags<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [PackCutsceneFlag] {
    unsafe { slice_at(bytes, hdr.flags_off, hdr.flag_count as usize) }
}

pub fn script_titles<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [PackCutsceneTitle] {
    unsafe { slice_at(bytes, hdr.titles_off, hdr.title_count as usize) }
}

pub fn script_hud_messages<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [PackHudMessage] {
    unsafe { slice_at(bytes, hdr.hmt_off, hdr.hmt_count as usize) }
}

pub fn script_strings<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [u8] {
    let s = hdr.strings_off as usize;
    let e = s.saturating_add(hdr.string_bytes as usize);
    bytes.get(s..e).unwrap_or(&[])
}

pub fn script_rec_anims<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [PackRecordedAnim] {
    unsafe { slice_at(bytes, hdr.rec_anims_off, hdr.rec_anim_count as usize) }
}

pub fn script_rec_keys<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [PackRecKey] {
    unsafe { slice_at(bytes, hdr.rec_keys_off, hdr.rec_key_count as usize) }
}

pub fn script_device_groups<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [PackDeviceGroup] {
    unsafe { slice_at(bytes, hdr.dev_groups_off, hdr.dev_group_count as usize) }
}

pub fn script_obj_types<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [u8] {
    let s = hdr.obj_types_off as usize;
    let e = s.saturating_add(hdr.obj_type_count as usize);
    bytes.get(s..e).unwrap_or(&[])
}

pub fn script_cmd_lists<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [PackCmdList] {
    unsafe { slice_at(bytes, hdr.cmd_lists_off, hdr.cmd_list_count as usize) }
}

pub fn script_cmd_atoms<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [PackCmdAtom] {
    unsafe { slice_at(bytes, hdr.cmd_atoms_off, hdr.cmd_atom_count as usize) }
}

pub fn script_cmd_points<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [PackCmdPoint] {
    unsafe { slice_at(bytes, hdr.cmd_points_off, hdr.cmd_point_count as usize) }
}

pub fn script_ai_convs<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [PackAiConv] {
    unsafe { slice_at(bytes, hdr.ai_convs_off, hdr.ai_conv_count as usize) }
}

pub fn script_ai_conv_lines<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [PackAiConvLine] {
    unsafe { slice_at(bytes, hdr.ai_conv_lines_off, hdr.ai_conv_line_count as usize) }
}

pub fn script_cut_anims<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [PackCutAnimClip] {
    unsafe { slice_at(bytes, hdr.cut_anims_off, hdr.cut_anim_count as usize) }
}

pub fn script_cut_frames<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [PackCutAnimFrame] {
    unsafe { slice_at(bytes, hdr.cut_frames_off, hdr.cut_frame_count as usize) }
}

pub fn script_cstr<'a>(strings: &'a [u8], off: u32) -> &'a str {
    let s = off as usize;
    if s >= strings.len() {
        return "";
    }
    let rem = &strings[s..];
    let end = rem.iter().position(|&b| b == 0).unwrap_or(rem.len());
    core::str::from_utf8(&rem[..end]).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_pack_struct_sizes_and_op_lookup() {
        assert_eq!(size_of::<PackHsNode>(), 16);
        assert_eq!(size_of::<PackHsScript>(), 12);
        assert_eq!(size_of::<PackHsGlobal>(), 12);
        assert_eq!(size_of::<PackTriggerVolume>(), 52);
        assert_eq!(size_of::<PackCamPoint>(), 32);
        assert_eq!(size_of::<PackCutsceneFlag>(), 24);
        assert_eq!(size_of::<PackCutsceneTitle>(), 44);
        assert_eq!(size_of::<PackHudMessage>(), 132);
        assert_eq!(size_of::<ScriptPackHeader>(), 184);
        assert_eq!(hs_op::from_name("sleep_until"), hs_op::SLEEP_UNTIL);
        assert_eq!(hs_op::from_name("camera_set"), hs_op::CAMERA_SET);
        assert_eq!(hs_op::from_name("volume_test_objects"), hs_op::VOLUME_TEST_OBJECTS);
        assert_eq!(hs_op::from_name("device_set_position"), hs_op::DEVICE_SET_POSITION);
    }
}

pub fn script_mouth_clips<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [PackMouthClip] {
    let off = hdr.mouth_clips_off as usize;
    let cnt = hdr.mouth_clip_count as usize;
    let sz = core::mem::size_of::<PackMouthClip>();
    if cnt == 0 || off.checked_add(cnt * sz).map_or(true, |e| e > bytes.len()) {
        return &[];
    }
    unsafe { core::slice::from_raw_parts(bytes.as_ptr().add(off) as *const PackMouthClip, cnt) }
}

pub fn script_mouth_bytes<'a>(bytes: &'a [u8], hdr: &ScriptPackHeader) -> &'a [u8] {
    let off = hdr.mouth_bytes_off as usize;
    let len = hdr.mouth_bytes_len as usize;
    if len == 0 || off.checked_add(len).map_or(true, |e| e > bytes.len()) {
        return &[];
    }
    &bytes[off..off + len]
}
