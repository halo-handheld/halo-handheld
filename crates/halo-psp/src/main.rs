//! halo-psp entry point. Step 0.1: print one line and wait for the Home button.
#![no_std]
#![no_main]

psp::module!("halo_psp", 1, 0);

fn psp_main() {
    psp::enable_home_button();
    psp::dprint!("halo-psp: toolchain ok\n");

    // Sleep with callbacks so the Home button's exit callback can run.
    unsafe {
        psp::sys::sceKernelSleepThreadCB();
    }
}
