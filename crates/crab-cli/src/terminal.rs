//! Writing messages, and whether they can use the codes that move the cursor.

use std::io::{self, Write};

/// Writes to standard error. Unlike `eprint!`, this does not stop the program if nobody can read
/// the messages, such as after `2>&1 | head`.
pub fn show(text: &str) {
    let mut out = io::stderr().lock();
    let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
}

#[cfg(not(windows))]
pub fn understands_codes() -> bool {
    std::env::var_os("TERM").is_some_and(|name| name != "dumb")
}

/// Windows prints the codes as text until a program asks for their meaning.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn understands_codes() -> bool {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;

    /// `ENABLE_VIRTUAL_TERMINAL_PROCESSING`
    const CODES: u32 = 4;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleMode(console: *mut c_void, mode: *mut u32) -> i32;
        fn SetConsoleMode(console: *mut c_void, mode: u32) -> i32;
    }

    let console = io::stderr().as_raw_handle();
    let mut mode = 0;
    // SAFETY: the handle belongs to this process, and `mode` outlives the calls.
    unsafe {
        GetConsoleMode(console, &mut mode) != 0
            && (mode & CODES != 0 || SetConsoleMode(console, mode | CODES) != 0)
    }
}
