//! What the standard library leaves out of sockets and limits. It brings along the system's functions.

use std::ffi::{c_int, c_void};
use std::net::TcpStream;
use std::os::fd::AsRawFd;

extern "C" {
    fn setsockopt(fd: c_int, level: c_int, name: c_int, value: *const c_void, len: u32) -> c_int;
    fn getrlimit(what: c_int, limit: *mut [u64; 2]) -> c_int;
    fn setrlimit(what: c_int, limit: *const [u64; 2]) -> c_int;
}

/// Lets the system find out by itself when the other computer is gone, even if nobody says anything.
/// Otherwise such connections would add up for ever.
pub fn keep_alive(stream: &TcpStream) {
    // SO_KEEPALIVE, and then in seconds: the first question, those after it, and how many.
    for (level, name, value) in [(1, 9, 1), (6, 4, 60), (6, 5, 20), (6, 6, 6)] {
        let value: c_int = value;
        // SAFETY: `value` has the length that is given. If it fails, the connection works without it.
        unsafe { setsockopt(stream.as_raw_fd(), level, name, (&raw const value).cast(), 4) };
    }
}

/// Many systems allow only 1024 open files at first, but more if one asks.
pub fn allow_many_files() {
    const NOFILE: c_int = 7;
    let mut limit = [0; 2];
    // SAFETY: on 64-bit Linux this structure is two numbers of 64 bits.
    unsafe {
        if getrlimit(NOFILE, &mut limit) == 0 && limit[0] < 4096 {
            limit[0] = limit[1].min(4096);
            setrlimit(NOFILE, &limit);
        }
    }
}
