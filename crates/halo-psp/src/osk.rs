//! Sony utility keyboard. Only the main thread runs a single dialog at a time.
use core::{
    mem::{size_of, MaybeUninit},
    ptr::addr_of_mut,
};
use halo_menu::{MenuState, TextField};
use psp::sys::*;

const CAP: usize = 48;

// The utility holds these pointers across frames, including during shutdown.
// Keep the storage at fixed addresses without retaining Rust references to it.
static mut PARAMS: MaybeUninit<SceUtilityOskParams> = MaybeUninit::uninit();
static mut DATA: MaybeUninit<SceUtilityOskData> = MaybeUninit::uninit();
static mut TITLE: [u16; CAP] = [0; CAP];
static mut INITIAL: [u16; CAP] = [0; CAP];
static mut OUTPUT: [u16; CAP] = [0; CAP];

fn wide(text: &str) -> [u16; CAP] {
    let mut buf = [0; CAP];
    for (slot, unit) in buf[..CAP - 1].iter_mut().zip(text.encode_utf16()) {
        *slot = unit;
    }
    buf
}

unsafe fn open(field: TextField, menu: &MenuState) -> i32 {
    let (label, inputtype) = match field {
        TextField::PlayerName => ("Player name (A-Z, 0-9, - _)", SceUtilityOskInputType::All),
        // The digit-only keyboard has no period key.
        TextField::ServerIp => ("Server IP (IPv4)", SceUtilityOskInputType::All),
        TextField::ServerPort => ("Server port (1-65535)", SceUtilityOskInputType::LatinDigit),
        TextField::LobbyChat => ("Lobby message", SceUtilityOskInputType::All),
    };
    TITLE = wide(label);
    INITIAL = wide(field.value(menu, &mut [0; 15]));
    OUTPUT = [0; CAP];
    let mut language = 1;
    let mut accept = 1;
    sceUtilityGetSystemParamInt(SystemParamId::Language, &mut language);
    let circle =
        sceUtilityGetSystemParamInt(SystemParamId::Unknown, &mut accept) == 0 && accept == 0;
    let data = addr_of_mut!(DATA).cast::<SceUtilityOskData>();
    data.write(SceUtilityOskData {
        unk_00: 0,
        unk_04: 0,
        language: SceUtilityOskInputLanguage::English,
        unk_12: 0,
        inputtype,
        lines: 1,
        unk_24: 0,
        desc: addr_of_mut!(TITLE).cast(),
        intext: addr_of_mut!(INITIAL).cast(),
        outtextlength: CAP as i32,
        outtext: addr_of_mut!(OUTPUT).cast(),
        result: SceUtilityOskResult::Unchanged,
        outtextlimit: field.limit() as i32,
    });
    let params = addr_of_mut!(PARAMS).cast::<SceUtilityOskParams>();
    params.write(SceUtilityOskParams {
        base: UtilityDialogCommon {
            size: size_of::<SceUtilityOskParams>() as u32,
            language: (language as u32)
                .try_into()
                .unwrap_or(SystemParamLanguage::English),
            button_accept: if circle {
                UtilityDialogButtonAccept::Circle
            } else {
                UtilityDialogButtonAccept::Cross
            },
            graphics_thread: 17,
            access_thread: 19,
            font_thread: 18,
            sound_thread: 16,
            result: 0,
            reserved: [0; 4],
        },
        datacount: 1,
        data,
        state: PspUtilityDialogState::None,
        unk_60: 0,
    });
    sceUtilityOskInitStart(params)
}

unsafe fn finish(menu: &mut MenuState) {
    let params = addr_of_mut!(PARAMS).cast::<SceUtilityOskParams>();
    let data = addr_of_mut!(DATA).cast::<SceUtilityOskData>();
    if (*params).base.result < 0 {
        menu.keyboard_failed();
    } else if matches!((*data).result, SceUtilityOskResult::Changed) {
        // All three fields accept ASCII. Never truncate UTF-16 into a valid
        // but different character (especially in a network address).
        let output = OUTPUT;
        let n = output.iter().position(|&c| c == 0).unwrap_or(CAP);
        let mut bytes = [0; CAP];
        for (dest, &unit) in bytes.iter_mut().zip(&output[..n]) {
            *dest = if unit <= 127 { unit as u8 } else { b'?' };
        }
        menu.finish_text(core::str::from_utf8(&bytes[..n]).ok());
    } else {
        menu.finish_text(None);
    }
}

pub enum Keyboard {
    Idle,
    Active,
    Closing,
}

impl Keyboard {
    /// Called after drawing the menu and synchronizing the GE, before swap.
    pub unsafe fn frame(&mut self, menu: &mut MenuState, released: bool) {
        let Some(field) = menu.text_request() else {
            return;
        };
        if matches!(self, Self::Idle) {
            if released {
                if open(field, menu) < 0 {
                    menu.keyboard_failed();
                } else {
                    *self = Self::Active;
                }
            }
            return;
        }
        use PspUtilityDialogState as State;
        match State::try_from(sceUtilityOskGetStatus() as u32) {
            Ok(State::Init | State::Finished) => (),
            Ok(State::Visible) => {
                sceUtilityOskUpdate(1);
            }
            Ok(State::Quit) => {
                if matches!(self, Self::Active) && sceUtilityOskShutdownStart() >= 0 {
                    *self = Self::Closing;
                }
            }
            Ok(State::None) => {
                finish(menu);
                *self = Self::Idle;
            }
            Err(_) => {
                menu.keyboard_failed();
                *self = Self::Idle;
            }
        }
    }
}
