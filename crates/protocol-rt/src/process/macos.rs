//! Processes as macOS's `proc_pidinfo` and `sysctl` show them.
use anyhow::{Result, ensure};
use std::{
    collections::HashMap,
    ffi::{CStr, c_int, c_void},
    io, mem,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::ffi::{OsStrExt, OsStringExt},
        unix::net::UnixStream,
    },
    path::{Path, PathBuf},
    ptr,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

/// macOS has no pidfd. A kqueue watching the process's exit attaches to the
/// process itself, not its pid; it shows the pinned process still runs
/// immediately before the pid is signaled.
pub struct Pinned {
    pid: libc::pid_t,
    queue: OwnedFd,
    /// The queue tells the exit once, however often it is asked.
    ended: AtomicBool,
}

impl Pinned {
    pub fn pin(pid: u32) -> io::Result<Self> {
        let pid = libc::pid_t::try_from(pid).map_err(io::Error::other)?;
        let queue = unsafe { libc::kqueue() };
        if queue < 0 {
            return Err(io::Error::last_os_error());
        }
        // This newly opened descriptor has one owner on every return path.
        let queue = unsafe { OwnedFd::from_raw_fd(queue) };
        if unsafe { libc::fcntl(queue.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let change = libc::kevent {
            ident: pid as usize,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_CLEAR,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: ptr::null_mut(),
        };
        // SAFETY: one change from our own struct, and no events read.
        let result = unsafe {
            libc::kevent(
                queue.as_raw_fd(),
                &change,
                1,
                ptr::null_mut(),
                0,
                ptr::null(),
            )
        };
        if result < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            pid,
            queue,
            ended: AtomicBool::new(false),
        })
    }

    fn exited(&self, timeout: Duration) -> io::Result<bool> {
        if self.ended.load(Ordering::Acquire) {
            return Ok(true);
        }
        let wait = libc::timespec {
            tv_sec: timeout.as_secs().min(i64::MAX as u64) as libc::time_t,
            tv_nsec: timeout.subsec_nanos() as libc::c_long,
        };
        // SAFETY: an all-zero kevent is valid, and the kernel writes at most
        // one event into it.
        let mut event: libc::kevent = unsafe { mem::zeroed() };
        let result =
            unsafe { libc::kevent(self.queue.as_raw_fd(), ptr::null(), 0, &mut event, 1, &wait) };
        if result < 0 {
            return Err(io::Error::last_os_error());
        }
        if result > 0 && event.fflags & libc::NOTE_EXIT != 0 {
            self.ended.store(true, Ordering::Release);
        }
        Ok(self.ended.load(Ordering::Acquire))
    }

    pub fn terminate(&self) -> io::Result<()> {
        self.signal(libc::SIGTERM)
    }

    /// SIGKILL to this process alone: a force stop.
    pub fn kill(&self) -> io::Result<()> {
        self.signal(libc::SIGKILL)
    }

    pub fn signal(&self, signal: libc::c_int) -> io::Result<()> {
        if self.exited(Duration::ZERO)? {
            return Err(io::Error::from_raw_os_error(libc::ESRCH));
        }
        // Never retried, even when the call reports an interruption.
        if unsafe { libc::kill(self.pid, signal) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn wait(&self, timeout: Duration) -> io::Result<bool> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.exited(deadline.saturating_duration_since(Instant::now())) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => return result,
            }
        }
    }
}

/// `struct proc_fileinfo` and `struct vnode_fdinfowithpath` from
/// `<sys/proc_info.h>`, which `libc` does not carry.
#[repr(C)]
struct FileInfo {
    open_flags: u32,
    status: u32,
    offset: libc::off_t,
    kind: i32,
    guard_flags: u32,
}

#[repr(C)]
struct VnodeWithPath {
    file: FileInfo,
    path: libc::vnode_info_path,
}

const PROC_PIDFDVNODEPATHINFO: c_int = 2;

/// `proc_pidinfo`'s argument that has it find a process that ended and is not
/// reaped yet; without it such a one reads as gone.
const ENDED_TOO: u64 = 1;

fn bsd(pid: u32) -> Option<libc::proc_bsdinfo> {
    super::opened();
    // SAFETY: an all-zero proc_bsdinfo is valid, and the kernel writes at
    // most `size` bytes into it.
    let mut info: libc::proc_bsdinfo = unsafe { mem::zeroed() };
    let size = mem::size_of::<libc::proc_bsdinfo>() as c_int;
    let written = unsafe {
        libc::proc_pidinfo(
            pid as c_int,
            libc::PROC_PIDTBSDINFO,
            ENDED_TOO,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    (written == size).then_some(info)
}

/// Microseconds after the epoch, as the kernel stamped the start: one
/// integer, as Linux's clock ticks are.
pub fn start(pid: u32) -> Option<String> {
    let micros = start_micros(&bsd(pid)?)?;
    (micros > 0).then(|| micros.to_string())
}

fn start_micros(info: &libc::proc_bsdinfo) -> Option<u64> {
    info.pbi_start_tvsec
        .checked_mul(1_000_000)?
        .checked_add(info.pbi_start_tvusec)
}

/// The start is already microseconds since the epoch.
pub fn started_ms(start: &str) -> Option<i64> {
    start.parse::<i64>().ok().map(|micros| micros / 1000)
}

/// `SSTOP` from `<sys/proc.h>`.
const STOPPED: u32 = 4;
/// `SZOMB` from `<sys/proc.h>`.
const ZOMBIE: u32 = 5;
/// `PROC_FLAG_INEXIT` from `<sys/proc_info.h>`: exiting, its memory and files
/// going, its status not yet [`ZOMBIE`].
const EXITING: u32 = 4;

/// Whether a process has ended, or is past running any more; none when there
/// is none. Its short info answers for another user's, a setuid `ps` included.
fn ended(pid: u32) -> Option<bool> {
    bsd(pid)
        .map(|info| past_running(&info))
        .or_else(|| short_ended(pid))
}

/// [`ended`] by the short info alone.
fn short_ended(pid: u32) -> Option<bool> {
    short(pid).map(|info| info.pbsi_status == ZOMBIE || info.pbsi_flags & EXITING != 0)
}

fn past_running(info: &libc::proc_bsdinfo) -> bool {
    info.pbi_status == ZOMBIE || info.pbi_flags & EXITING != 0
}

pub fn running_start(pid: u32) -> Option<String> {
    // One read: a pid reused between two would mix two processes.
    let Some(info) = bsd(pid) else {
        return short_ended(pid)?.then(String::new);
    };
    if past_running(&info) {
        return Some(String::new());
    }
    let micros = start_micros(&info)?;
    Some(if micros > 0 {
        micros.to_string()
    } else {
        String::new()
    })
}

pub fn zombie(pid: u32) -> bool {
    ended(pid) == Some(true)
}

/// Stopped by a signal, as Ctrl+Z does, until it is continued.
pub fn suspended(pid: u32) -> bool {
    bsd(pid).is_some_and(|info| info.pbi_status == STOPPED)
}

/// Whether it is ended, or stopped with no thread that still runs: it counts as
/// stopped while one is yet in a call, such as a fork.
pub fn halted(pid: u32) -> bool {
    bsd(pid).is_none_or(|info| {
        past_running(&info) || info.pbi_status == STOPPED && threads_running(pid) == 0
    })
}

fn threads_running(pid: u32) -> i32 {
    // SAFETY: an all-zero proc_taskinfo is valid, and the kernel writes at
    // most `size` bytes into it.
    let mut info: libc::proc_taskinfo = unsafe { mem::zeroed() };
    let size = mem::size_of::<libc::proc_taskinfo>() as c_int;
    unsafe {
        libc::proc_pidinfo(
            pid as c_int,
            libc::PROC_PIDTASKINFO,
            0,
            (&mut info as *mut libc::proc_taskinfo).cast(),
            size,
        )
    };
    info.pti_numrunning
}

/// A process without a controlling terminal has `NODEV` as its terminal.
fn has_terminal(info: &libc::proc_bsdinfo) -> bool {
    info.e_tdev != u32::MAX && info.e_tdev != 0
}

pub fn start_and_terminal(pid: u32) -> (String, bool) {
    (running_start(pid).unwrap_or_default(), terminal(pid))
}

pub fn terminal(pid: u32) -> bool {
    bsd(pid).is_some_and(|info| has_terminal(&info))
}

fn terminal_of(device: u64) -> super::Terminal {
    super::Terminal {
        device,
        files: None,
    }
}

pub fn controlling_terminal(pid: u32) -> Option<super::Terminal> {
    bsd(pid)
        .filter(has_terminal)
        .map(|info| terminal_of(u64::from(info.e_tdev)))
}

pub fn input_terminal(pid: u32) -> Option<super::Terminal> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    std::fs::metadata(descriptor(pid, 0)?)
        .ok()
        .filter(|input| input.file_type().is_char_device())
        .map(|input| terminal_of(input.rdev()))
}

/// `terminal_holders` names the session's maker itself here.
pub fn session_maker(_pid: u32) -> Option<super::SessionMaker> {
    None
}

/// macOS names no pseudo-terminal's master holder; the process that made
/// the terminal's session, the session leader's parent, is the one that
/// opened it.
pub fn terminal_holders(pid: u32, terminal: super::Terminal) -> Vec<u32> {
    controlling_terminal(pid)
        .filter(|own| *own == terminal)
        .and_then(|_| {
            let pid = libc::pid_t::try_from(pid).ok()?;
            // SAFETY: getsid only reads the kernel's process table.
            let leader = unsafe { libc::getsid(pid) };
            let leader = u32::try_from(leader).ok().filter(|leader| *leader > 0)?;
            info(leader).map(|(parent, _)| parent)
        })
        .filter(|parent| *parent > 1)
        .into_iter()
        .collect()
}

/// macOS names no socket's path without its full socket records.
pub fn listening_paths(_pid: u32) -> Option<Vec<PathBuf>> {
    None
}

/// `terminal_holders` names sshd itself here.
pub fn ssh_client(_pid: u32) -> Option<super::SshClient> {
    None
}

/// In its terminal's foreground process group.
pub fn foreground(pid: u32) -> Option<bool> {
    let info = bsd(pid)?;
    Some(has_terminal(&info) && info.pbi_pgid == info.e_tpgid)
}

pub fn foreground_group(pid: u32) -> Option<u32> {
    let info = bsd(pid)?;
    (has_terminal(&info) && info.e_tpgid > 0).then_some(info.e_tpgid)
}

pub fn boot_id() -> Option<String> {
    let mut buffer = [0_u8; 64];
    let mut length = buffer.len();
    // SAFETY: the kernel writes at most `length` bytes into our buffer.
    let result = unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            buffer.as_mut_ptr().cast(),
            &mut length,
            ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return None;
    }
    let text = CStr::from_bytes_until_nul(&buffer[..length.min(buffer.len())])
        .ok()?
        .to_str()
        .ok()?;
    // Lowercase, as Linux writes it and as process keys require.
    (!text.is_empty()).then(|| text.to_ascii_lowercase())
}

fn text(chars: &[libc::c_char]) -> Vec<u8> {
    chars
        .iter()
        .take_while(|char| **char != 0)
        .map(|char| *char as u8)
        .collect()
}

/// See [`super::Table`]: read whole each time here.
pub fn read_table(_table: &mut super::Table, _fresh: &[u32]) -> HashMap<u32, (u32, String)> {
    table()
}

pub fn table() -> HashMap<u32, (u32, String)> {
    pids()
        .into_iter()
        .filter_map(|pid| Some((pid, info(pid)?)))
        .collect()
}

/// Every process of every user.
pub fn pids() -> Vec<u32> {
    // SAFETY: a null buffer asks only for the count.
    let count = unsafe { libc::proc_listallpids(ptr::null_mut(), 0) };
    if count <= 0 {
        return Vec::new();
    }
    // Room for processes that start meanwhile.
    let mut pids = vec![0 as c_int; count as usize + 64];
    let bytes = (pids.len() * mem::size_of::<c_int>()) as c_int;
    // SAFETY: the kernel writes at most `bytes` into the vector.
    let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    pids.truncate(count.max(0) as usize);
    pids.into_iter()
        .filter(|pid| *pid > 0)
        .map(|pid| pid as u32)
        .collect()
}

/// The program's name, as the kernel keeps it from its executable. Another
/// user's process (launchd, `login`) has no full info for this one: its short
/// info gives its parent and name, so an ancestry walk passes through it.
pub fn info(pid: u32) -> Option<(u32, String)> {
    let (parent, name) = match bsd(pid) {
        Some(info) => {
            let mut name = text(&info.pbi_name);
            if name.is_empty() {
                name = text(&info.pbi_comm);
            }
            (info.pbi_ppid, name)
        }
        None => {
            let info = short(pid)?;
            (info.pbsi_ppid, text(&info.pbsi_comm))
        }
    };
    let name = String::from_utf8_lossy(&name);
    Some((parent, name.split_whitespace().next()?.to_owned()))
}

/// `PROC_PIDT_SHORTBSDINFO`, which the kernel gives for any user's process.
fn short(pid: u32) -> Option<libc::proc_bsdshortinfo> {
    // SAFETY: an all-zero proc_bsdshortinfo is valid, and the kernel writes
    // at most `size` bytes into it.
    let mut info: libc::proc_bsdshortinfo = unsafe { mem::zeroed() };
    let size = mem::size_of::<libc::proc_bsdshortinfo>() as c_int;
    let written = unsafe {
        libc::proc_pidinfo(
            pid as c_int,
            libc::PROC_PIDT_SHORTBSDINFO,
            ENDED_TOO,
            (&mut info as *mut libc::proc_bsdshortinfo).cast(),
            size,
        )
    };
    (written == size).then_some(info)
}

pub fn owner(pid: u32) -> Option<u32> {
    // Another user's process, such as one `sudo` runs, tells only the short form.
    bsd(pid)
        .map(|info| info.pbi_uid)
        .or_else(|| short(pid).map(|info| info.pbsi_uid))
}

pub fn same_pid_namespace(_pid: u32) -> bool {
    true
}

pub fn alive(pid: u32) -> bool {
    // A pid past pid_t would name a process group, or every process.
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    if pid <= 0 {
        return false;
    }
    // SAFETY: signal 0 only checks that the process exists.
    let signaled = unsafe { libc::kill(pid, 0) } == 0;
    signaled || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// `KERN_PROCARGS2`: the argument count, the executable's path and NUL
/// padding, then each argument and environment entry, each ending in NUL.
fn raw_arguments(pid: u32) -> Option<Vec<u8>> {
    let mut most: c_int = 0;
    let mut length = mem::size_of::<c_int>();
    let mut name = [libc::CTL_KERN, libc::KERN_ARGMAX];
    // SAFETY: the kernel writes one int into `most`.
    let result = unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            2,
            (&mut most as *mut c_int).cast::<c_void>(),
            &mut length,
            ptr::null_mut(),
            0,
        )
    };
    if result != 0 || most <= 0 {
        return None;
    }
    let mut buffer = vec![0_u8; most as usize];
    let mut length = buffer.len();
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as c_int];
    // SAFETY: the kernel writes at most `length` bytes into the buffer.
    let result = unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            3,
            buffer.as_mut_ptr().cast(),
            &mut length,
            ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return None;
    }
    buffer.truncate(length);
    Some(buffer)
}

fn arguments(pid: u32) -> Option<(Vec<u8>, Vec<u8>)> {
    parse_arguments(&raw_arguments(pid)?)
}

fn parse_arguments(buffer: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let count = i32::from_ne_bytes(buffer.get(..4)?.try_into().ok()?);
    let rest = &buffer[4..];
    let mut position = rest.iter().position(|byte| *byte == 0)?;
    while rest.get(position) == Some(&0) {
        position += 1;
    }
    let mut fields = rest[position..].split(|byte| *byte == 0);
    let mut command_line = Vec::new();
    for _ in 0..count {
        command_line.extend_from_slice(fields.next()?);
        command_line.push(0);
    }
    let mut environment = Vec::new();
    for entry in fields.take_while(|entry| !entry.is_empty()) {
        if environment.len() + entry.len() + 1 > super::MAX_ENVIRONMENT {
            break;
        }
        environment.extend_from_slice(entry);
        environment.push(0);
    }
    Some((command_line, environment))
}

pub fn command_line(pid: u32) -> Option<Vec<u8>> {
    arguments(pid).map(|(command_line, _)| command_line)
}

pub fn environment(pid: u32) -> Option<Vec<u8>> {
    arguments(pid).map(|(_, environment)| environment)
}

fn path(info: &libc::vnode_info_path) -> Option<PathBuf> {
    let bytes = text(info.vip_path.as_flattened());
    (!bytes.is_empty()).then(|| PathBuf::from(std::ffi::OsStr::from_bytes(&bytes)))
}

pub fn cwd(pid: u32) -> Option<PathBuf> {
    // SAFETY: an all-zero proc_vnodepathinfo is valid, and the kernel writes
    // at most `size` bytes into it.
    let mut info: libc::proc_vnodepathinfo = unsafe { mem::zeroed() };
    let size = mem::size_of::<libc::proc_vnodepathinfo>() as c_int;
    let written = unsafe {
        libc::proc_pidinfo(
            pid as c_int,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&mut info as *mut libc::proc_vnodepathinfo).cast(),
            size,
        )
    };
    (written == size).then(|| path(&info.pvi_cdir)).flatten()
}

/// The program's path; with " (deleted)" after it, as Linux names it, when
/// the file there is no longer the one the process runs (a reinstall
/// replaced or removed it). One with several hard links goes by the name it
/// was started under: the kernel gives whichever was looked at last.
pub fn executable(pid: u32) -> Option<PathBuf> {
    let path = program_path(pid)?;
    Some(match replaced(pid, &path) {
        true => {
            let mut named = path.into_os_string();
            named.push(" (deleted)");
            PathBuf::from(named)
        }
        false => started_as(pid, &path).unwrap_or(path),
    })
}

/// The hard link to the program at `path` that process `pid` was started by.
fn started_as(pid: u32, path: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let file = std::fs::metadata(path).ok()?;
    if file.nlink() < 2 {
        return None;
    }
    let started = raw_arguments(pid)?;
    let started = started.get(4..)?.split(|byte| *byte == 0).next()?;
    // Started by a relative path, it is most often still in that folder.
    let started = cwd(pid)?.join(std::ffi::OsStr::from_bytes(started));
    let started = std::fs::canonicalize(started).ok()?;
    let named = std::fs::metadata(&started).ok()?;
    ((named.dev(), named.ino()) == (file.dev(), file.ino())).then_some(started)
}

fn program_path(pid: u32) -> Option<PathBuf> {
    let mut buffer = vec![0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the kernel writes at most the buffer's size into it.
    let length = unsafe {
        libc::proc_pidpath(
            pid as c_int,
            buffer.as_mut_ptr().cast(),
            buffer.len() as u32,
        )
    };
    (length > 0).then(|| {
        buffer.truncate(length as usize);
        PathBuf::from(std::ffi::OsStr::from_bytes(&buffer))
    })
}

/// `struct proc_regioninfo` and `struct proc_regionwithpathinfo` from
/// `<sys/proc_info.h>`, which `libc` does not carry.
#[allow(dead_code)]
#[repr(C)]
struct RegionInfo {
    protection: u32,
    max_protection: u32,
    inheritance: u32,
    flags: u32,
    offset: u64,
    behavior: u32,
    user_wired_count: u32,
    user_tag: u32,
    pages_resident: u32,
    pages_shared_now_private: u32,
    pages_swapped_out: u32,
    pages_dirtied: u32,
    ref_count: u32,
    shadow_depth: u32,
    share_mode: u32,
    private_pages_resident: u32,
    shared_pages_resident: u32,
    obj_id: u32,
    depth: u32,
    address: u64,
    size: u64,
}

#[repr(C)]
struct RegionWithPath {
    region: RegionInfo,
    vnode: libc::vnode_info_path,
}

const _: () = assert!(mem::offset_of!(RegionInfo, address) == 80);
const _: () = assert!(mem::size_of::<RegionInfo>() == 96);

const PROC_PIDREGIONPATHINFO: c_int = 8;
/// The most memory regions read looking for the program's own mapping.
const MAX_REGIONS: usize = 64;

/// The device and inode of the program file process `pid` maps from `path`:
/// its memory regions in address order, the first mapped from that path.
fn mapped(pid: u32, path: &Path) -> Option<(u32, u64)> {
    let mut address = 0_u64;
    for _ in 0..MAX_REGIONS {
        // SAFETY: an all-zero RegionWithPath is valid, and the kernel writes
        // at most `size` bytes into it.
        let mut info: RegionWithPath = unsafe { mem::zeroed() };
        let size = mem::size_of::<RegionWithPath>() as c_int;
        let written = unsafe {
            libc::proc_pidinfo(
                pid as c_int,
                PROC_PIDREGIONPATHINFO,
                address,
                (&mut info as *mut RegionWithPath).cast(),
                size,
            )
        };
        if written != size {
            return None;
        }
        if self::path(&info.vnode).as_deref() == Some(path) {
            let stat = &info.vnode.vip_vi.vi_stat;
            return Some((stat.vst_dev, stat.vst_ino));
        }
        let next = info.region.address.checked_add(info.region.size)?;
        if next <= address {
            return None;
        }
        address = next;
    }
    None
}

/// Whether the file at `path` is not the program process `pid` runs: gone,
/// or another file than the one it maps. Unknown reads as not replaced.
fn replaced(pid: u32, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Some(running) = mapped(pid, path) else {
        return false;
    };
    match std::fs::metadata(path) {
        Ok(file) => !same_file(running, (file.dev(), file.ino())),
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    }
}

/// Whether a mapped file's device and inode are those `stat` gives.
fn same_file(mapped: (u32, u64), file: (u64, u64)) -> bool {
    u64::from(mapped.0) == file.0 && mapped.1 == file.1
}

/// The file at the program's path: macOS keeps no handle on a replaced one.
pub fn program(pid: u32) -> Option<std::fs::Metadata> {
    std::fs::metadata(executable(pid)?).ok()
}

fn vnode(pid: u32, fd: c_int) -> Option<PathBuf> {
    // SAFETY: an all-zero VnodeWithPath is valid, and the kernel writes at
    // most `size` bytes into it.
    let mut info: VnodeWithPath = unsafe { mem::zeroed() };
    let size = mem::size_of::<VnodeWithPath>() as c_int;
    let written = unsafe {
        libc::proc_pidfdinfo(
            pid as c_int,
            fd,
            PROC_PIDFDVNODEPATHINFO,
            (&mut info as *mut VnodeWithPath).cast(),
            size,
        )
    };
    (written == size).then(|| path(&info.path)).flatten()
}

pub fn open_files(pid: u32) -> Vec<PathBuf> {
    // SAFETY: a null buffer asks only for the size.
    let bytes =
        unsafe { libc::proc_pidinfo(pid as c_int, libc::PROC_PIDLISTFDS, 0, ptr::null_mut(), 0) };
    if bytes <= 0 {
        return Vec::new();
    }
    let size = mem::size_of::<libc::proc_fdinfo>();
    // Room for files opened meanwhile.
    let mut fds: Vec<libc::proc_fdinfo> = (0..bytes as usize / size + 16)
        .map(|_| libc::proc_fdinfo {
            proc_fd: 0,
            proc_fdtype: 0,
        })
        .collect();
    // SAFETY: the kernel writes at most the vector's size in bytes into it.
    let written = unsafe {
        libc::proc_pidinfo(
            pid as c_int,
            libc::PROC_PIDLISTFDS,
            0,
            fds.as_mut_ptr().cast(),
            (fds.len() * size) as c_int,
        )
    };
    fds.truncate(written.max(0) as usize / size);
    fds.iter()
        .filter(|fd| fd.proc_fdtype == libc::PROX_FDTYPE_VNODE as u32)
        .filter_map(|fd| vnode(pid, fd.proc_fd))
        .collect()
}

pub fn anchored(fd: c_int) -> io::Result<PathBuf> {
    let mut buffer = vec![0_u8; libc::PATH_MAX as usize];
    // SAFETY: F_GETPATH writes at most PATH_MAX bytes into the buffer.
    if unsafe { libc::fcntl(fd, libc::F_GETPATH, buffer.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let length = buffer
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(buffer.len());
    buffer.truncate(length);
    Ok(PathBuf::from(std::ffi::OsString::from_vec(buffer)))
}

pub fn descriptor(pid: u32, fd: u32) -> Option<PathBuf> {
    vnode(pid, fd as c_int)
}

pub fn peer(stream: &UnixStream) -> Result<(u32, u32)> {
    let mut pid: libc::pid_t = 0;
    let mut length = mem::size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: LOCAL_PEERPID writes one pid_t into our own buffer.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&mut pid as *mut libc::pid_t).cast(),
            &mut length,
        )
    };
    ensure!(result == 0 && pid > 0, "The socket's peer is unknown");
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: getpeereid writes the peer's ids into our own variables.
    let result = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
    ensure!(result == 0, "The socket's peer is unknown");
    Ok((pid as u32, uid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_users_process_names_its_owner() {
        // launchd.
        assert_eq!(owner(1), Some(0));
        assert_eq!(owner(std::process::id()), Some(crate::process::uid()));
    }

    #[test]
    fn process_arguments_split_into_arguments_and_environment() {
        let mut buffer = 2_i32.to_ne_bytes().to_vec();
        buffer.extend_from_slice(b"/bin/sleep\0\0\0\0sleep\x0030\0HOME=/Users/a\0PATH=/bin\0\0\0");
        let (command_line, environment) = parse_arguments(&buffer).unwrap();
        assert_eq!(command_line, b"sleep\x0030\0");
        assert_eq!(environment, b"HOME=/Users/a\0PATH=/bin\0");
    }

    #[test]
    fn this_process_ancestry_reaches_launchd() {
        // launchd and other root processes give no full info to a user.
        let mut pid = std::process::id();
        for _ in 0..128 {
            if pid == 0 {
                return;
            }
            pid = info(pid).unwrap_or_else(|| panic!("no info for {pid}")).0;
        }
        panic!("no root above this process");
    }
}
