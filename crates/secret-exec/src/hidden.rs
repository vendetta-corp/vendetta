//! A value typed at the terminal without echo: what the owner answers an ask
//! with from `vendetta secret decide`.

use crate::{Error, MAX_VALUE, Secret};
use std::{
    fs::OpenOptions,
    io::{Read, Write},
    os::fd::AsRawFd,
};
use zeroize::Zeroizing;

/// Restores the terminal's echo when dropped, on an error too.
struct Echo {
    fd: i32,
    saved: libc::termios,
}

impl Drop for Echo {
    fn drop(&mut self) {
        // SAFETY: `saved` came from tcgetattr on this descriptor, still open.
        unsafe {
            libc::tcsetattr(self.fd, libc::TCSANOW, &self.saved);
        }
    }
}

/// Prints `prompt` on the controlling terminal and reads one line from it with
/// echo off: at most [`MAX_VALUE`] bytes, the line break dropped. [`Error::Empty`]
/// for nothing; an `Io` error when there is no terminal.
pub fn read_hidden(prompt: &str) -> Result<Secret, Error> {
    let mut tty = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .map_err(Error::Io)?;
    let fd = tty.as_raw_fd();
    // SAFETY: a zeroed termios is a valid out-parameter for tcgetattr.
    let mut saved: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` is the open terminal; `saved` is written by the call.
    if unsafe { libc::tcgetattr(fd, &mut saved) } != 0 {
        return Err(Error::Io(std::io::Error::last_os_error()));
    }
    let mut quiet = saved;
    quiet.c_lflag &= !(libc::ECHO | libc::ECHONL);
    quiet.c_lflag |= libc::ICANON;
    let echo = Echo { fd, saved };
    // SAFETY: as above, with a termios derived from the terminal's own.
    if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &quiet) } != 0 {
        return Err(Error::Io(std::io::Error::last_os_error()));
    }
    tty.write_all(prompt.as_bytes()).map_err(Error::Io)?;
    tty.flush().map_err(Error::Io)?;
    let mut value = Zeroizing::new(Vec::with_capacity(MAX_VALUE + 1));
    let mut byte = [0u8; 1];
    loop {
        match tty.read(&mut byte) {
            Ok(0) => break,
            Ok(_) if byte[0] == b'\n' || byte[0] == b'\r' => break,
            Ok(_) if value.len() >= MAX_VALUE => {
                drop(echo);
                let _ = tty.write_all(b"\n");
                return Err(Error::TooLarge("the value".to_owned()));
            }
            Ok(_) => value.push(byte[0]),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(Error::Io(error)),
        }
    }
    drop(echo);
    let _ = tty.write_all(b"\n");
    if value.is_empty() {
        return Err(Error::Empty);
    }
    Ok(Secret(value))
}
