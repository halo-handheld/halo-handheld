//! Profiler CSV recorder & overlay (Step 0.7). Compiled ONLY with `--features profiler`.
use core::ffi::c_void;
use halo_prof::{FrameSample, StackBuf, CSV_HEADER};
use psp::sys::{self, IoOpenFlags};

pub const MAX_CAPTURE_FRAMES: usize = 1000;

pub struct Profiler {
    samples: *mut FrameSample,
    count: usize,
    written: bool,
}

impl Profiler {
    pub unsafe fn new(buf: *mut FrameSample) -> Self {
        crate::font::init_font();
        Self {
            samples: buf,
            count: 0,
            written: false,
        }
    }

    pub fn record(&mut self, s: FrameSample) {
        if self.count < MAX_CAPTURE_FRAMES && !self.samples.is_null() {
            unsafe {
                self.samples.add(self.count).write(s);
            }
            self.count += 1;
        }
    }

    pub fn recorded_count(&self) -> usize {
        self.count
    }

    pub fn is_written(&self) -> bool {
        self.written
    }

    /// Write recorded samples to `<APP_DIR>perf/<run>.csv` (Step 0.7).
    pub fn write_csv(&mut self, rel_or_path_z: &[u8]) -> bool {
        if self.written || self.count == 0 || self.samples.is_null() {
            return false;
        }
        unsafe {
            crate::paths::mkdir_app("perf", 0o777);
            let end = rel_or_path_z.iter().position(|&b| b == 0).unwrap_or(rel_or_path_z.len());
            let rel = core::str::from_utf8(&rel_or_path_z[..end]).unwrap_or("perf/run.csv");
            let fd = crate::paths::open_app_file(
                rel,
                IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::TRUNC,
                0o777,
            );
            if fd.0 < 0 {
                return false;
            }
            sys::sceIoWrite(fd, CSV_HEADER.as_ptr() as *const c_void, CSV_HEADER.len());
            let mut line = StackBuf::<160>::new();
            for i in 0..self.count {
                line.clear();
                let s = self.samples.add(i).read();
                if s.write_csv_row(&mut line).is_ok() {
                    let b = line.as_bytes();
                    sys::sceIoWrite(fd, b.as_ptr() as *const c_void, b.len());
                }
            }
            sys::sceIoClose(fd);
            self.written = true;
            true
        }
    }

}
