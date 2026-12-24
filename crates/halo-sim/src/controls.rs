//! Step 2.4: Data-driven PSP control binding table (PLAN.md "Controls").
//! No simulation code names a PSP button directly; all inputs come through `BindingTable`.
use pack_format::InputTick;

/// Standard PSP `CtrlButtons` bit flags (matches `psp::sys::CtrlButtons`).
pub mod btn {
    pub const SELECT: u32   = 0x0000_0001;
    pub const START: u32    = 0x0000_0008;
    pub const UP: u32       = 0x0000_0010;
    pub const RIGHT: u32    = 0x0000_0020;
    pub const DOWN: u32     = 0x0000_0040;
    pub const LEFT: u32     = 0x0000_0080;
    pub const L: u32        = 0x0000_0100;
    pub const R: u32        = 0x0000_0200;
    pub const TRIANGLE: u32 = 0x0000_1000;
    pub const CIRCLE: u32   = 0x0000_2000;
    pub const CROSS: u32    = 0x0000_4000;
    pub const SQUARE: u32   = 0x0000_8000;

    // System buttons that the PSP reserves (cannot be bound — PLAN.md).
    pub const HOME: u32     = 0x0001_0000;
    pub const HOLD: u32     = 0x0002_0000;
    pub const NOTE: u32     = 0x0080_0000;
    pub const SCREEN: u32   = 0x0040_0000;
    pub const VOLUP: u32    = 0x0010_0000;
    pub const VOLDOWN: u32  = 0x0020_0000;
    pub const SYSTEM_MASK: u32 = HOME | HOLD | NOTE | SCREEN | VOLUP | VOLDOWN;
}

/// 9 ticks at 30 Hz = 300 ms (PLAN.md: tap < 300 ms, hold >= 300 ms).
pub const HOLD_TICKS: u8 = 9;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Action {
    MoveForward = 0,
    MoveBack = 1,
    MoveLeft = 2,
    MoveRight = 3,
    LookAim = 4,
    Fire = 5,
    ThrowGrenade = 6,
    Melee = 7,
    Jump = 8,
    Crouch = 9,
    Reload = 10,
    Use = 11,
    ChangeWeapon = 12,
    ChangeGrenade = 13,
    ScopeZoom = 14,
    Flashlight = 15,
    Pause = 16,
    SkipCutscene = 17,
}

pub const ACTION_COUNT: usize = 18;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerKind {
    Continuous,
    Press,
    TapOnRelease,
    HoldThreshold,
    Chord,
    AnalogStick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub primary: u32,
    pub secondary: u32,
    pub trigger: TriggerKind,
}

impl Binding {
    pub const UNBOUND: Self = Self { primary: 0, secondary: 0, trigger: TriggerKind::Press };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemapError {
    SystemButtonForbidden,
    StartProtected,
    RequiredActionCannotUnbind,
}

/// Normalized per-tick control values consumed by `halo-sim`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ControlValues {
    pub move_forward: f32, // [-1, +1]
    pub move_right: f32,   // [-1, +1]
    pub look_yaw: f32,     // [-1, +1]
    pub look_pitch: f32,   // [-1, +1]
    pub fire: bool,
    pub throw_grenade: bool,
    pub melee: bool,
    pub jump: bool,
    pub crouch: bool,
    pub reload: bool,
    pub use_action: bool,
    pub change_weapon: bool,
    pub change_grenade: bool,
    pub scope_zoom: bool,
    pub flashlight: bool,
    pub pause: bool,
    pub skip_cutscene: bool,
}

/// The 12 non-system PSP face/shoulder/dpad/start/select button masks for uniform tap/hold/chord tracking.
const PSP_BUTTONS: [u32; 12] = [
    btn::SELECT,
    btn::START,
    btn::UP,
    btn::RIGHT,
    btn::DOWN,
    btn::LEFT,
    btn::L,
    btn::R,
    btn::TRIANGLE,
    btn::CIRCLE,
    btn::CROSS,
    btn::SQUARE,
];

#[derive(Clone, Copy, Debug)]
pub struct BindingTable {
    pub bindings: [Binding; ACTION_COUNT],
    pub crouch_toggle: bool,
    pub stick_moves: bool,
    pub deadzone: f32,
    // Internal per-button hold/chord state across all 12 physical PSP buttons (zero alloc, remap-safe!)
    btn_hold: [u8; 12],
    btn_hold_fired: [bool; 12],
    btn_chord_used: [bool; 12],
    prev_buttons: u32,
    crouch_state: bool,
}

impl BindingTable {
    /// PLAN.md default "Stick aims" preset (18 actions in 14 rows).
    pub const fn stick_aims_preset() -> Self {
        Self {
            bindings: [
                Binding { primary: btn::TRIANGLE, secondary: 0, trigger: TriggerKind::Continuous },   // MoveForward
                Binding { primary: btn::CROSS, secondary: 0, trigger: TriggerKind::Continuous },      // MoveBack
                Binding { primary: btn::SQUARE, secondary: 0, trigger: TriggerKind::Continuous },     // MoveLeft
                Binding { primary: btn::CIRCLE, secondary: 0, trigger: TriggerKind::Continuous },     // MoveRight
                Binding { primary: 0, secondary: 0, trigger: TriggerKind::AnalogStick },              // LookAim
                Binding { primary: btn::R, secondary: 0, trigger: TriggerKind::Continuous },          // Fire
                Binding { primary: btn::L, secondary: 0, trigger: TriggerKind::TapOnRelease },        // ThrowGrenade (L tap)
                Binding { primary: btn::LEFT, secondary: 0, trigger: TriggerKind::Press },            // Melee (Left D-Pad default!)
                Binding { primary: btn::DOWN, secondary: 0, trigger: TriggerKind::Press },            // Jump
                Binding { primary: btn::UP, secondary: 0, trigger: TriggerKind::Continuous },         // Crouch
                Binding { primary: btn::L, secondary: 0, trigger: TriggerKind::HoldThreshold },       // Reload (L hold)
                Binding { primary: btn::RIGHT, secondary: 0, trigger: TriggerKind::HoldThreshold },   // Use / Pick Up (D-Right hold)
                Binding { primary: btn::RIGHT, secondary: 0, trigger: TriggerKind::TapOnRelease },    // ChangeWeapon (D-Right tap)
                Binding { primary: btn::L, secondary: btn::RIGHT, trigger: TriggerKind::Chord },      // ChangeGrenade (L + D-Right)
                Binding { primary: btn::SELECT, secondary: 0, trigger: TriggerKind::TapOnRelease },   // ScopeZoom
                Binding { primary: btn::SELECT, secondary: 0, trigger: TriggerKind::HoldThreshold },  // Flashlight
                Binding { primary: btn::START, secondary: 0, trigger: TriggerKind::Press },           // Pause
                Binding { primary: btn::START, secondary: 0, trigger: TriggerKind::Press },           // SkipCutscene
            ],
            crouch_toggle: false,
            stick_moves: false,
            deadzone: 0.18,
            btn_hold: [0; 12],
            btn_hold_fired: [false; 12],
            btn_chord_used: [false; 12],
            prev_buttons: 0,
            crouch_state: false,
        }
    }

    /// True if `action` uses `HoldThreshold` AND shares its primary button with another active binding
    /// (requiring a >= 300 ms hold instead of an instant press).
    pub fn action_requires_hold(&self, action: Action) -> bool {
        let idx = action as usize;
        let b = self.bindings[idx];
        if b.primary == 0 || b.secondary != 0 || b.trigger != TriggerKind::HoldThreshold {
            return false;
        }
        for i in 0..ACTION_COUNT {
            if i == idx {
                continue;
            }
            let ob = self.bindings[i];
            if ob.secondary == 0 && ob.primary == b.primary {
                return true;
            }
        }
        false
    }

    /// True if `action` uses `TapOnRelease` AND shares its primary button with a `HoldThreshold` or `Chord`.
    pub fn action_shares_hold_or_chord(&self, action: Action) -> bool {
        let idx = action as usize;
        let b = self.bindings[idx];
        if b.primary == 0 || b.secondary != 0 {
            return false;
        }
        for i in 0..ACTION_COUNT {
            if i == idx {
                continue;
            }
            let ob = self.bindings[i];
            if ob.trigger == TriggerKind::HoldThreshold && ob.primary == b.primary {
                return true;
            }
            if ob.secondary != 0 && (ob.primary == b.primary || ob.secondary == b.primary) {
                return true;
            }
        }
        false
    }

    /// Dynamic HUD verb for prompts ("Hold" when shared hold-threshold, "Press" otherwise).
    pub fn action_verb(&self, action: Action) -> &'static str {
        if self.action_requires_hold(action) { "Hold" } else { "Press" }
    }

    /// Dynamic Controls-screen trigger prefix ("HOLD ", "TAP ", or "") for shared vs dedicated buttons.
    pub fn action_trigger_prefix(&self, action: Action) -> &'static str {
        let b = self.bindings[action as usize];
        if b.primary == 0 || b.secondary != 0 {
            return "";
        }
        if self.action_requires_hold(action) {
            "HOLD "
        } else if b.trigger == TriggerKind::TapOnRelease && self.action_shares_hold_or_chord(action) {
            "TAP "
        } else {
            ""
        }
    }

    /// Remap an action to `new_binding`. Enforces PLAN.md rules:
    /// - Rejects system buttons (Home, Vol, Screen, Note, Hold).
    /// - Protects Start (Pause/SkipCutscene cannot leave Start; nothing else can take Start).
    /// - Swaps bindings if another action already uses `new_binding`.
    pub fn remap(&mut self, action: Action, new_binding: Binding) -> Result<Option<Action>, RemapError> {
        if ((new_binding.primary | new_binding.secondary) & btn::SYSTEM_MASK) != 0 {
            return Err(RemapError::SystemButtonForbidden);
        }
        let is_start_action = matches!(action, Action::Pause | Action::SkipCutscene);
        if is_start_action && new_binding.primary != btn::START {
            return Err(RemapError::StartProtected);
        }
        if !is_start_action && (new_binding.primary == btn::START || new_binding.secondary == btn::START) {
            return Err(RemapError::StartProtected);
        }
        if new_binding.primary == 0 && new_binding.trigger != TriggerKind::AnalogStick {
            if matches!(
                action,
                Action::Fire | Action::MoveForward | Action::MoveBack | Action::MoveLeft | Action::MoveRight | Action::LookAim | Action::Pause
            ) {
                return Err(RemapError::RequiredActionCannotUnbind);
            }
        }

        let idx = action as usize;
        let old = self.bindings[idx];
        let mut swapped = None;
        for i in 0..ACTION_COUNT {
            if i != idx && self.bindings[i] == new_binding && new_binding != Binding::UNBOUND {
                self.bindings[i] = old;
                swapped = Some(match i {
                    0 => Action::MoveForward,
                    1 => Action::MoveBack,
                    2 => Action::MoveLeft,
                    3 => Action::MoveRight,
                    4 => Action::LookAim,
                    5 => Action::Fire,
                    6 => Action::ThrowGrenade,
                    7 => Action::Melee,
                    8 => Action::Jump,
                    9 => Action::Crouch,
                    10 => Action::Reload,
                    11 => Action::Use,
                    12 => Action::ChangeWeapon,
                    13 => Action::ChangeGrenade,
                    14 => Action::ScopeZoom,
                    15 => Action::Flashlight,
                    16 => Action::Pause,
                    _ => Action::SkipCutscene,
                });
                break;
            }
        }
        self.bindings[idx] = new_binding;
        Ok(swapped)
    }

    /// Translate one tick's raw PSP pad state into normalized `ControlValues`.
    /// Every action is driven purely from `self.bindings` via uniform per-button tap/hold/chord tracking,
    /// so remapping `Use`, `Flashlight`, `Reload`, `ScopeZoom`, `ChangeWeapon`, etc. works on ANY button!
    pub fn update(&mut self, tick: InputTick) -> ControlValues {
        let cur = tick.buttons & !btn::SYSTEM_MASK;
        let pressed = cur & !self.prev_buttons;
        let released = self.prev_buttons & !cur;

        let mut cv = ControlValues::default();

        // 1. Analog stick & movement/look face buttons (StickAims vs StickMoves)
        let sx = (tick.lx as f32 - 128.0) / 128.0;
        let sy = (tick.ly as f32 - 128.0) / 128.0;
        let b_fwd = self.bindings[Action::MoveForward as usize].primary;
        let b_back = self.bindings[Action::MoveBack as usize].primary;
        let b_left = self.bindings[Action::MoveLeft as usize].primary;
        let b_right = self.bindings[Action::MoveRight as usize].primary;
        if self.stick_moves {
            if sy.abs() > self.deadzone {
                cv.move_forward = -sy;
            }
            if sx.abs() > self.deadzone {
                cv.move_right = sx;
            }
            if (cur & b_fwd) != 0 { cv.look_pitch += 0.85; }
            if (cur & b_back) != 0 { cv.look_pitch -= 0.85; }
            if (cur & b_left) != 0 { cv.look_yaw += 0.85; }
            if (cur & b_right) != 0 { cv.look_yaw -= 0.85; }
        } else {
            if sx.abs() > self.deadzone {
                cv.look_yaw = -sx;
            }
            if sy.abs() > self.deadzone {
                cv.look_pitch = -sy;
            }
            if (cur & b_fwd) != 0 { cv.move_forward += 1.0; }
            if (cur & b_back) != 0 { cv.move_forward -= 1.0; }
            if (cur & b_right) != 0 { cv.move_right += 1.0; }
            if (cur & b_left) != 0 { cv.move_right -= 1.0; }
        }

        // 2. Evaluate chord bindings first so their component buttons suppress tap/hold on release
        let b_melee = self.bindings[Action::Melee as usize];
        let b_fire = self.bindings[Action::Fire as usize].primary;
        let b_gren = self.bindings[Action::ThrowGrenade as usize].primary;
        let b_chgren = self.bindings[Action::ChangeGrenade as usize];

        let mut chord_mask_used: u32 = 0;
        let melee_is_lr_chord = b_melee.secondary != 0
            && b_melee.primary == b_gren
            && b_melee.secondary == b_fire;
        if b_melee.secondary != 0 {
            if (cur & b_melee.primary) != 0 && (pressed & b_melee.secondary) != 0 {
                cv.melee = true;
                chord_mask_used |= b_melee.primary | b_melee.secondary;
            } else if (cur & b_melee.primary) != 0 && (cur & b_melee.secondary) != 0 {
                chord_mask_used |= b_melee.primary | b_melee.secondary;
            }
        } else if b_melee.primary != 0 && (pressed & b_melee.primary) != 0 {
            cv.melee = true;
        }

        if b_chgren.secondary != 0 {
            if (cur & b_chgren.primary) != 0 && (pressed & b_chgren.secondary) != 0 {
                cv.change_grenade = true;
                chord_mask_used |= b_chgren.primary | b_chgren.secondary;
            } else if (cur & b_chgren.primary) != 0 && (cur & b_chgren.secondary) != 0 {
                chord_mask_used |= b_chgren.primary | b_chgren.secondary;
            }
        }

        let l_down = (cur & b_gren) != 0;
        let r_down = (cur & b_fire) != 0;
        let r_pressed = (pressed & b_fire) != 0;
        if melee_is_lr_chord {
            if !cv.melee && (r_down || r_pressed) && !l_down {
                cv.fire = true;
            }
        } else if r_down || r_pressed {
            cv.fire = true;
        }

        // 3. Advance uniform per-button tap/hold state across all 12 physical PSP buttons
        let mut held_trigger_mask: u32 = 0;
        let mut tapped_trigger_mask: u32 = 0;
        for (bi, &mask) in PSP_BUTTONS.iter().enumerate() {
            if (chord_mask_used & mask) != 0 {
                self.btn_chord_used[bi] = true;
                self.btn_hold[bi] = 0;
                self.btn_hold_fired[bi] = true;
            }
            if (cur & mask) != 0 {
                if !self.btn_chord_used[bi] {
                    self.btn_hold[bi] = self.btn_hold[bi].saturating_add(1);
                    if self.btn_hold[bi] >= HOLD_TICKS && !self.btn_hold_fired[bi] {
                        held_trigger_mask |= mask;
                        self.btn_hold_fired[bi] = true;
                    }
                }
            } else {
                if (released & mask) != 0
                    && self.btn_hold[bi] > 0
                    && self.btn_hold[bi] < HOLD_TICKS
                    && !self.btn_hold_fired[bi]
                    && !self.btn_chord_used[bi]
                {
                    tapped_trigger_mask |= mask;
                }
                self.btn_hold[bi] = 0;
                self.btn_hold_fired[bi] = false;
                self.btn_chord_used[bi] = false;
            }
        }

        // Helper: evaluate any single-button action from its own Binding (tap/hold/press/continuous)
        let eval_action = |table: &BindingTable, act: Action| -> bool {
            let b = table.bindings[act as usize];
            if b.primary == 0 || b.secondary != 0 {
                return false;
            }
            match b.trigger {
                TriggerKind::Continuous => (cur & b.primary) != 0,
                TriggerKind::Press => (pressed & b.primary) != 0,
                TriggerKind::HoldThreshold => {
                    if table.action_requires_hold(act) {
                        (held_trigger_mask & b.primary) != 0
                    } else {
                        (pressed & b.primary) != 0
                    }
                }
                TriggerKind::TapOnRelease => {
                    if table.action_shares_hold_or_chord(act) {
                        (tapped_trigger_mask & b.primary) != 0
                    } else {
                        (pressed & b.primary) != 0
                    }
                }
                TriggerKind::Chord | TriggerKind::AnalogStick => false,
            }
        };

        // 4. Jump & Crouch
        let b_jump = self.bindings[Action::Jump as usize].primary;
        let b_crouch = self.bindings[Action::Crouch as usize].primary;
        cv.jump = (pressed & b_jump) != 0;
        if self.crouch_toggle {
            if (pressed & b_crouch) != 0 {
                self.crouch_state = !self.crouch_state;
            }
            cv.crouch = self.crouch_state;
        } else {
            cv.crouch = (cur & b_crouch) != 0;
        }

        // 5. All single-button / paired tap-hold actions driven 100% by active bindings!
        cv.throw_grenade = eval_action(self, Action::ThrowGrenade);
        cv.reload = eval_action(self, Action::Reload);
        cv.use_action = eval_action(self, Action::Use);
        cv.change_weapon = eval_action(self, Action::ChangeWeapon);
        if b_chgren.secondary == 0 {
            cv.change_grenade = eval_action(self, Action::ChangeGrenade);
        }
        cv.scope_zoom = eval_action(self, Action::ScopeZoom);
        cv.flashlight = eval_action(self, Action::Flashlight);

        // 6. Start: Pause & Cutscene Skip
        let b_pause = self.bindings[Action::Pause as usize].primary;
        if (pressed & b_pause) != 0 {
            cv.pause = true;
            cv.skip_cutscene = true;
        }

        self.prev_buttons = cur;
        cv
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn neutral() -> InputTick {
        InputTick { buttons: 0, lx: 128, ly: 128, _pad: [0, 0] }
    }

    #[test]
    fn all_18_actions_map_from_default_preset() {
        let mut t = BindingTable::stick_aims_preset();

        // 1-4: Move forward/back/left/right
        assert!(t.update(InputTick { buttons: btn::TRIANGLE, ..neutral() }).move_forward > 0.5);
        assert!(t.update(InputTick { buttons: btn::CROSS, ..neutral() }).move_forward < -0.5);
        assert!(t.update(InputTick { buttons: btn::SQUARE, ..neutral() }).move_right < -0.5);
        assert!(t.update(InputTick { buttons: btn::CIRCLE, ..neutral() }).move_right > 0.5);

        // 5: Analog stick look
        let lk = t.update(InputTick { buttons: 0, lx: 255, ly: 0, _pad: [0, 0] });
        assert!(lk.look_yaw < -0.5 && lk.look_pitch > 0.5);

        // 6: R alone fires on the exact same tick
        assert!(t.update(InputTick { buttons: btn::R, ..neutral() }).fire);

        // 7: L tapped alone (< 9 ticks) throws grenade on release
        t.update(InputTick { buttons: btn::L, ..neutral() });
        t.update(InputTick { buttons: btn::L, ..neutral() });
        let rel = t.update(neutral());
        assert!(rel.throw_grenade && !rel.melee);

        // 8: Left D-pad press -> instant Melee!
        assert!(t.update(InputTick { buttons: btn::LEFT, ..neutral() }).melee);
        t.update(neutral());

        // 9-10: Jump & Crouch
        assert!(t.update(InputTick { buttons: btn::DOWN, ..neutral() }).jump);
        assert!(t.update(InputTick { buttons: btn::UP, ..neutral() }).crouch);
        t.update(neutral());

        // 11: L hold (>= 9 ticks) = Reload (and NO grenade on release!)
        let mut saw_reload = false;
        for _ in 0..HOLD_TICKS {
            if t.update(InputTick { buttons: btn::L, ..neutral() }).reload {
                saw_reload = true;
            }
        }
        assert!(saw_reload);
        assert!(!t.update(neutral()).throw_grenade);

        // 12-13: D-pad Right tap = ChangeWeapon, hold (>= 9 ticks) = Use
        t.update(InputTick { buttons: btn::RIGHT, ..neutral() });
        assert!(t.update(neutral()).change_weapon);
        let mut saw_use = false;
        for _ in 0..HOLD_TICKS {
            if t.update(InputTick { buttons: btn::RIGHT, ..neutral() }).use_action {
                saw_use = true;
            }
        }
        assert!(saw_use);
        assert!(!t.update(neutral()).change_weapon);

        // 14: L + D-pad Right = ChangeGrenade (and NO grenade on release!)
        t.update(InputTick { buttons: btn::L, ..neutral() });
        assert!(t.update(InputTick { buttons: btn::L | btn::RIGHT, ..neutral() }).change_grenade);
        assert!(!t.update(neutral()).throw_grenade);

        // 15-16: Select tap = ScopeZoom, hold = Flashlight
        t.update(InputTick { buttons: btn::SELECT, ..neutral() });
        assert!(t.update(neutral()).scope_zoom);
        let mut saw_flash = false;
        for _ in 0..HOLD_TICKS {
            if t.update(InputTick { buttons: btn::SELECT, ..neutral() }).flashlight {
                saw_flash = true;
            }
        }
        assert!(saw_flash);
        assert!(!t.update(neutral()).scope_zoom);

        // 17-18: Start = Pause + SkipCutscene
        let st = t.update(InputTick { buttons: btn::START, ..neutral() });
        assert!(st.pause && st.skip_cutscene);
    }

    #[test]
    fn remap_swaps_protects_start_and_rejects_system_buttons() {
        let mut t = BindingTable::stick_aims_preset();

        // System button rejected
        assert_eq!(
            t.remap(Action::Jump, Binding { primary: btn::HOME, secondary: 0, trigger: TriggerKind::Press }),
            Err(RemapError::SystemButtonForbidden)
        );
        // Moving Pause off Start rejected
        assert_eq!(
            t.remap(Action::Pause, Binding { primary: btn::SELECT, secondary: 0, trigger: TriggerKind::Press }),
            Err(RemapError::StartProtected)
        );
        // Binding Jump onto Start rejected
        assert_eq!(
            t.remap(Action::Jump, Binding { primary: btn::START, secondary: 0, trigger: TriggerKind::Press }),
            Err(RemapError::StartProtected)
        );
        // Remapping Jump onto Crouch's button swaps them cleanly
        let crouch_b = t.bindings[Action::Crouch as usize];
        let old_jump = t.bindings[Action::Jump as usize];
        let swapped = t.remap(Action::Jump, crouch_b).expect("swap succeeds");
        assert_eq!(swapped, Some(Action::Crouch));
        assert_eq!(t.bindings[Action::Jump as usize], crouch_b);
        assert_eq!(t.bindings[Action::Crouch as usize], old_jump);
    }

    #[test]
    fn remapping_use_to_select_updates_hold_verb_and_swaps_flashlight_cleanly() {
        let mut t = BindingTable::stick_aims_preset();
        assert_eq!(button_name(t.bindings[Action::Use as usize].primary), "D-RIGHT");
        assert_eq!(t.action_verb(Action::Use), "Hold");

        // User remaps ACTION / USE onto SELECT (which shares with ScopeZoom Tap and swaps Flashlight to D-RIGHT!)
        let swapped = t.remap(
            Action::Use,
            Binding { primary: btn::SELECT, secondary: 0, trigger: TriggerKind::HoldThreshold },
        ).expect("remap Use -> SELECT");
        assert_eq!(swapped, Some(Action::Flashlight));
        assert_eq!(button_name(t.bindings[Action::Use as usize].primary), "SELECT");
        assert_eq!(t.action_verb(Action::Use), "Hold");
        assert_eq!(button_name(t.bindings[Action::Flashlight as usize].primary), "D-RIGHT");
        assert_eq!(t.action_verb(Action::Flashlight), "Hold");

        // Tap SELECT -> ScopeZoom ONLY (not Use, not Flashlight!)
        let c1 = t.update(InputTick { buttons: btn::SELECT, ..neutral() });
        assert!(!c1.use_action && !c1.scope_zoom && !c1.flashlight);
        let c2 = t.update(neutral());
        assert!(c2.scope_zoom && !c2.use_action && !c2.flashlight, "Tap SELECT must zoom only");

        // Hold SELECT (>= 9 ticks) -> Use ONLY (not ScopeZoom, not Flashlight!)
        let mut got_use = false;
        let mut got_flash = false;
        for _ in 0..HOLD_TICKS {
            let c = t.update(InputTick { buttons: btn::SELECT, ..neutral() });
            got_use |= c.use_action;
            got_flash |= c.flashlight;
        }
        assert!(got_use && !got_flash, "Hold SELECT must trigger Use and NOT Flashlight");
        assert!(!t.update(neutral()).scope_zoom);

        // Hold D-RIGHT (>= 9 ticks) -> Flashlight ONLY (not Use, not ChangeWeapon!)
        let mut right_flash = false;
        let mut right_use = false;
        for _ in 0..HOLD_TICKS {
            let c = t.update(InputTick { buttons: btn::RIGHT, ..neutral() });
            right_flash |= c.flashlight;
            right_use |= c.use_action;
        }
        assert!(right_flash && !right_use, "Swapped Hold D-RIGHT must trigger Flashlight and NOT Use");
        assert!(!t.update(neutral()).change_weapon);

        // Moving ScopeZoom off SELECT makes Use standalone -> Press verb & fires immediately on tick 1!
        let _ = t.remap(Action::ScopeZoom, Binding { primary: btn::UP, secondary: 0, trigger: TriggerKind::TapOnRelease });
        assert_eq!(t.action_verb(Action::Use), "Press");
        assert!(t.update(InputTick { buttons: btn::SELECT, ..neutral() }).use_action, "Unshared Use must trigger immediately on press");
    }
}


// ============================================================================
// Phase 9 (Steps 9.4-9.9): Control Presets, Aim Assist, Sensitivity, Invert Y & `controls.bin`
// ============================================================================

pub const CONTROLS_BIN_MAGIC: [u8; 4] = *b"HCTL";
pub const CONTROLS_BIN_VERSION: u16 = 1;
pub const CONTROLS_BIN_SIZE: usize = 16 + ACTION_COUNT * 12 + 4; // 236 bytes

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlPreset {
    StickAims = 0,  // Default + Dual-stick PPSSPP/Vita (Step 9.6)
    StickMoves = 1, // Analog stick moves, face buttons look
    Southpaw = 2,   // Swapped L/R triggers & inverted stick layout
}

impl ControlPreset {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::StickMoves,
            2 => Self::Southpaw,
            _ => Self::StickAims,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::StickAims => "STICK AIMS (DUAL-STICK)",
            Self::StickMoves => "STICK MOVES",
            Self::Southpaw => "SOUTHPAW",
        }
    }
}

/// Step 9.5: Aim assist setting (`Off`, `Original`, `PSP`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AimAssistMode {
    Off = 0,
    Original = 1,
    Psp = 2,
}

impl AimAssistMode {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Off,
            1 => Self::Original,
            _ => Self::Psp,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Original => "ORIGINAL",
            Self::Psp => "PSP (DEFAULT)",
        }
    }
}

pub const fn action_name(a: Action) -> &'static str {
    match a {
        Action::MoveForward => "MOVE FWD",
        Action::MoveBack => "MOVE BACK",
        Action::MoveLeft => "MOVE LEFT",
        Action::MoveRight => "MOVE RIGHT",
        Action::LookAim => "LOOK / AIM",
        Action::Fire => "FIRE",
        Action::ThrowGrenade => "GRENADE",
        Action::Melee => "MELEE",
        Action::Jump => "JUMP",
        Action::Crouch => "CROUCH",
        Action::Reload => "RELOAD",
        Action::Use => "ACTION / USE",
        Action::ChangeWeapon => "SWITCH WPN",
        Action::ChangeGrenade => "SWITCH GREN",
        Action::ScopeZoom => "SCOPE ZOOM",
        Action::Flashlight => "FLASHLIGHT",
        Action::Pause => "PAUSE",
        Action::SkipCutscene => "SKIP SCENE",
    }
}

pub const fn button_name(mask: u32) -> &'static str {
    if mask == (btn::L | btn::R) { return "L + R"; }
    match mask {
        btn::TRIANGLE => "TRIANGLE",
        btn::CROSS => "CROSS",
        btn::SQUARE => "SQUARE",
        btn::CIRCLE => "CIRCLE",
        btn::L => "L TRIG",
        btn::R => "R TRIG",
        btn::UP => "D-UP",
        btn::DOWN => "D-DOWN",
        btn::LEFT => "D-LEFT",
        btn::RIGHT => "D-RIGHT",
        btn::SELECT => "SELECT",
        btn::START => "START",
        0 => "UNBOUND",
        _ => "CHORD",
    }
}

pub fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

impl BindingTable {
    pub const fn stick_moves_preset() -> Self {
        let mut t = Self::stick_aims_preset();
        // Default PSP stick-move preset: Analog stick moves/strafes, face buttons look, D-Pad DOWN jumps & UP crouches!
        t.stick_moves = true;
        t.bindings[Action::Jump as usize] = Binding { primary: btn::DOWN, secondary: 0, trigger: TriggerKind::Press };
        t.bindings[Action::Crouch as usize] = Binding { primary: btn::UP, secondary: 0, trigger: TriggerKind::Continuous };
        t
    }

    pub const fn from_preset(preset: ControlPreset) -> Self {
        let mut t = Self::stick_aims_preset();
        match preset {
            ControlPreset::StickAims => {}
            ControlPreset::StickMoves => {
                t = Self::stick_moves_preset();
            }
            ControlPreset::Southpaw => {
                // Swap Fire (L) and Grenade/Reload (R)
                t.bindings[Action::Fire as usize] = Binding { primary: btn::L, secondary: 0, trigger: TriggerKind::Continuous };
                t.bindings[Action::ThrowGrenade as usize] = Binding { primary: btn::R, secondary: 0, trigger: TriggerKind::TapOnRelease };
                t.bindings[Action::Reload as usize] = Binding { primary: btn::R, secondary: 0, trigger: TriggerKind::HoldThreshold };
            }
        }
        t
    }
}

/// Complete persisted player control settings (`ms0:/PSP/GAME/HALO/controls.bin`).
#[derive(Clone, Copy, Debug)]
pub struct ControlsConfig {
    pub preset: ControlPreset,
    pub aim_assist: AimAssistMode,
    pub sensitivity: u8, // 1..=10, default 5
    pub invert_y: bool,
    pub debug_overlay: bool,
    pub table: BindingTable,
}

/// Map look sensitivity setting `1..=10` (`5` = default `1.0x`) into a responsive Halo CE
/// turn-rate multiplier (`0.40x` at 1, `1.00x` at 5, `1.60x` at 8, `2.00x` at 10).
/// `0` is treated as unset (`1.0x`).
#[inline]
pub fn sensitivity_scale(sensitivity: u8) -> f32 {
    match sensitivity {
        0 => 1.00,
        1 => 0.40,
        2 => 0.55,
        3 => 0.70,
        4 => 0.85,
        5 => 1.00,
        6 => 1.20,
        7 => 1.40,
        8 => 1.60,
        9 => 1.80,
        _ => 2.00,
    }
}

impl ControlsConfig {
    pub const fn default_config() -> Self {
        Self {
            preset: ControlPreset::StickMoves,
            aim_assist: AimAssistMode::Psp,
            sensitivity: 5,
            invert_y: false,
            debug_overlay: false,
            table: BindingTable::stick_moves_preset(),
        }
    }

    pub fn apply_preset(&mut self, preset: ControlPreset) {
        let ct = self.table.crouch_toggle;
        self.preset = preset;
        self.table = BindingTable::from_preset(preset);
        self.table.crouch_toggle = ct;
    }

    /// Sensitivity scalar applied to look rate (`0.40x` at 1 -> `1.00x` at 5 -> `1.60x` at 8 -> `2.00x` at 10).
    #[inline]
    pub fn look_scale(&self) -> f32 {
        sensitivity_scale(self.sensitivity.clamp(1, 10))
    }

    /// Serialize to fixed 236-byte `controls.bin` buffer with CRC32 integrity check.
    pub fn to_bytes(&self, out: &mut [u8; CONTROLS_BIN_SIZE]) {
        out.fill(0);
        out[0..4].copy_from_slice(&CONTROLS_BIN_MAGIC);
        out[4..6].copy_from_slice(&CONTROLS_BIN_VERSION.to_le_bytes());
        out[6] = self.preset as u8;
        out[7] = self.aim_assist as u8;
        out[8] = self.sensitivity.clamp(1, 10);
        out[9] = if self.invert_y { 1 } else { 0 };
        out[10] = if self.table.crouch_toggle { 1 } else { 0 };
        out[11] = if self.debug_overlay { 1 } else { 0 };
        out[12..16].copy_from_slice(&self.table.deadzone.to_le_bytes());
        let mut off = 16usize;
        for i in 0..ACTION_COUNT {
            let b = self.table.bindings[i];
            out[off..off + 4].copy_from_slice(&b.primary.to_le_bytes());
            out[off + 4..off + 8].copy_from_slice(&b.secondary.to_le_bytes());
            out[off + 8] = b.trigger as u8;
            off += 12;
        }
        let crc = crc32_ieee(&out[..CONTROLS_BIN_SIZE - 4]);
        out[CONTROLS_BIN_SIZE - 4..].copy_from_slice(&crc.to_le_bytes());
    }

    /// Deserialize from `controls.bin`. Returns `default_config()` if missing, truncated, or CRC-damaged!
    pub fn from_bytes_or_default(bytes: &[u8]) -> (Self, bool) {
        if bytes.len() < CONTROLS_BIN_SIZE {
            return (Self::default_config(), false);
        }
        let slice = &bytes[..CONTROLS_BIN_SIZE];
        if slice[0..4] != CONTROLS_BIN_MAGIC {
            return (Self::default_config(), false);
        }
        let ver = u16::from_le_bytes([slice[4], slice[5]]);
        if ver != CONTROLS_BIN_VERSION {
            return (Self::default_config(), false);
        }
        let stored_crc = u32::from_le_bytes([
            slice[CONTROLS_BIN_SIZE - 4],
            slice[CONTROLS_BIN_SIZE - 3],
            slice[CONTROLS_BIN_SIZE - 2],
            slice[CONTROLS_BIN_SIZE - 1],
        ]);
        if stored_crc != crc32_ieee(&slice[..CONTROLS_BIN_SIZE - 4]) {
            return (Self::default_config(), false);
        }

        let mut cfg = Self::default_config();
        cfg.preset = ControlPreset::from_u8(slice[6]);
        cfg.aim_assist = AimAssistMode::from_u8(slice[7]);
        cfg.sensitivity = slice[8].clamp(1, 10);
        cfg.invert_y = slice[9] != 0;
        cfg.table.crouch_toggle = slice[10] != 0;
        cfg.debug_overlay = slice[11] != 0;
        cfg.table.stick_moves = cfg.preset == ControlPreset::StickMoves;
        let dz = f32::from_le_bytes([slice[12], slice[13], slice[14], slice[15]]);
        if dz >= 0.05 && dz <= 0.5 {
            cfg.table.deadzone = dz;
        }
        let mut off = 16usize;
        for i in 0..ACTION_COUNT {
            let primary = u32::from_le_bytes([slice[off], slice[off + 1], slice[off + 2], slice[off + 3]]);
            let secondary = u32::from_le_bytes([slice[off + 4], slice[off + 5], slice[off + 6], slice[off + 7]]);
            let trig = match slice[off + 8] {
                0 => TriggerKind::Continuous,
                1 => TriggerKind::Press,
                2 => TriggerKind::TapOnRelease,
                3 => TriggerKind::HoldThreshold,
                4 => TriggerKind::Chord,
                _ => TriggerKind::AnalogStick,
            };
            cfg.table.bindings[i] = Binding { primary, secondary, trigger: trig };
            off += 12;
        }
        // Auto-repair legacy broken StickMoves controls.bin where Jump collided with Cross (Look Down)
        if cfg.preset == ControlPreset::StickMoves
            && cfg.table.bindings[Action::Jump as usize].primary == btn::CROSS
        {
            cfg.table.bindings[Action::Jump as usize].primary = btn::DOWN;
        }
        // Auto-migrate legacy L+R Chord Melee + D-Left Reload to new Left D-Pad Melee default!
        if cfg.table.bindings[Action::Melee as usize].trigger == TriggerKind::Chord
            && cfg.table.bindings[Action::Reload as usize].primary == btn::LEFT
        {
            let def = BindingTable::from_preset(cfg.preset);
            cfg.table.bindings[Action::Melee as usize] = def.bindings[Action::Melee as usize];
            cfg.table.bindings[Action::Reload as usize] = def.bindings[Action::Reload as usize];
            cfg.table.bindings[Action::Use as usize] = def.bindings[Action::Use as usize];
            cfg.table.bindings[Action::ChangeGrenade as usize] = def.bindings[Action::ChangeGrenade as usize];
        }
        (cfg, true)
    }
}

#[cfg(test)]
mod phase9_controls_tests {
    use super::*;

    #[test]
    fn step_9_4_controls_bin_roundtrip_and_corrupt_fallback() {
        let mut cfg = ControlsConfig::default_config();
        cfg.aim_assist = AimAssistMode::Original;
        cfg.sensitivity = 8;
        cfg.invert_y = true;
        cfg.table.crouch_toggle = true;
        assert!(cfg.table.remap(Action::Jump, Binding { primary: btn::CIRCLE, secondary: 0, trigger: TriggerKind::Press }).is_ok());

        let mut raw = [0u8; CONTROLS_BIN_SIZE];
        cfg.to_bytes(&mut raw);
        let (loaded, ok) = ControlsConfig::from_bytes_or_default(&raw);
        assert!(ok);
        assert_eq!(loaded.aim_assist, AimAssistMode::Original);
        assert_eq!(loaded.sensitivity, 8);
        assert!(loaded.invert_y);
        assert!(loaded.table.crouch_toggle);
        assert_eq!(loaded.table.bindings[Action::Jump as usize].primary, btn::CIRCLE);

        // Corrupt 1 byte -> must reject CRC and load safe default!
        raw[42] ^= 0xFF;
        let (fallback, ok2) = ControlsConfig::from_bytes_or_default(&raw);
        assert!(!ok2);
        assert_eq!(fallback.aim_assist, AimAssistMode::Psp);
        assert_eq!(fallback.sensitivity, 5);
        assert!(!fallback.invert_y);
        assert!(!fallback.table.crouch_toggle);
    }

    #[test]
    fn step_9_4_crouch_hold_and_toggle_modes() {
        let mut hold_tbl = BindingTable::stick_aims_preset();
        hold_tbl.crouch_toggle = false;
        let c1 = hold_tbl.update(InputTick { buttons: btn::UP, lx: 128, ly: 128, _pad: [0; 2] });
        let c2 = hold_tbl.update(InputTick { buttons: 0, lx: 128, ly: 128, _pad: [0; 2] });
        assert!(c1.crouch && !c2.crouch, "hold crouch must release when button released");

        let mut tog_tbl = BindingTable::stick_aims_preset();
        tog_tbl.crouch_toggle = true;
        let t1 = tog_tbl.update(InputTick { buttons: btn::UP, lx: 128, ly: 128, _pad: [0; 2] });
        let t2 = tog_tbl.update(InputTick { buttons: 0, lx: 128, ly: 128, _pad: [0; 2] });
        let t3 = tog_tbl.update(InputTick { buttons: btn::UP, lx: 128, ly: 128, _pad: [0; 2] });
        assert!(t1.crouch && t2.crouch && !t3.crouch, "toggle crouch must latch then untoggle");
    }

    #[test]
    fn stick_moves_outrigger_maps_stick_to_walk_and_face_buttons_to_look() {
        let mut tbl = BindingTable::from_preset(ControlPreset::StickMoves);
        // Analog stick forward-right with no face buttons: walk only, zero camera turn.
        let move_only = tbl.update(InputTick { buttons: 0, lx: 255, ly: 0, _pad: [0; 2] });
        assert!(move_only.move_forward > 0.9 && move_only.move_right > 0.9);
        assert_eq!(move_only.look_yaw, 0.0);
        assert_eq!(move_only.look_pitch, 0.0);

        // Face buttons with centered stick: camera look only, zero movement.
        let look_up_right = tbl.update(InputTick {
            buttons: btn::TRIANGLE | btn::CIRCLE,
            lx: 128,
            ly: 128,
            _pad: [0; 2],
        });
        assert_eq!(look_up_right.move_forward, 0.0);
        assert_eq!(look_up_right.move_right, 0.0);
        assert!(look_up_right.look_pitch > 0.0 && look_up_right.look_yaw < 0.0);

        let look_down_left = tbl.update(InputTick {
            buttons: btn::CROSS | btn::SQUARE,
            lx: 128,
            ly: 128,
            _pad: [0; 2],
        });
        assert!(look_down_left.look_pitch < 0.0 && look_down_left.look_yaw > 0.0);
    }
}
