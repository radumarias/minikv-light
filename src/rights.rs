//! What a file has beside owner, group and permissions to say who may use it, such as
//! rights for single people (`setfacl`). The standard library has no functions for
//! that, but it brings along the ones of the system.

use std::ffi::{c_char, c_int, c_void, CStr};
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;

const NAMES: [&CStr; 3] = [ACL, c"system.nfs4_acl", c"security.selinux"];
const ACL: &CStr = c"system.posix_acl_access";

const ENODATA: i32 = 61;
const EOPNOTSUPP: i32 = 95;

extern "C" {
    fn fgetxattr(fd: c_int, name: *const c_char, value: *mut c_void, size: usize) -> isize;
    fn fsetxattr(fd: c_int, name: *const c_char, value: *const c_void, size: usize, flags: c_int) -> c_int;
    fn fremovexattr(fd: c_int, name: *const c_char) -> c_int;
}

/// Gives `to` the same of these as `from` has.
pub fn copy(from: &File, to: &File) -> io::Result<()> {
    for name in NAMES {
        let value = get(from, name)?;
        if value != get(to, name)? {
            set(to, name, value.as_deref())?;
        }
    }
    Ok(())
}

fn get(file: &File, name: &CStr) -> io::Result<Option<Vec<u8>>> {
    let mut value = vec![0; 1 << 16]; // they can't be longer
                                      // SAFETY: the name ends with a zero, and no more than the length of `value` is written.
    let len = unsafe { fgetxattr(file.as_raw_fd(), name.as_ptr(), value.as_mut_ptr().cast(), value.len()) };
    if len < 0 {
        let e = io::Error::last_os_error();
        return if matches!(e.raw_os_error(), Some(ENODATA | EOPNOTSUPP)) { Ok(None) } else { Err(e) };
    }
    value.truncate(len as usize);
    Ok(Some(value))
}

fn set(file: &File, name: &CStr, value: Option<&[u8]>) -> io::Result<()> {
    let fd = file.as_raw_fd();
    // SAFETY: the name ends with a zero, and `value` is only read, up to its length.
    let result = unsafe {
        match value {
            Some(value) => fsetxattr(fd, name.as_ptr(), value.as_ptr().cast(), value.len(), 0),
            None => fremovexattr(fd, name.as_ptr()),
        }
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// For the tests: owner rw, user 2 rw, the group nothing, others nothing.
#[cfg(test)]
pub fn let_user_2_in(file: &File) {
    let mut acl = 2u32.to_le_bytes().to_vec();
    for (tag, rights, id) in [(1u16, 6u16, !0u32), (2, 6, 2), (4, 0, !0), (16, 6, !0), (32, 0, !0)] {
        acl.extend(tag.to_le_bytes().into_iter().chain(rights.to_le_bytes()).chain(id.to_le_bytes()));
    }
    set(file, ACL, Some(&acl)).unwrap();
}

#[cfg(test)]
pub fn acl(file: &File) -> Option<Vec<u8>> {
    get(file, ACL).unwrap()
}
