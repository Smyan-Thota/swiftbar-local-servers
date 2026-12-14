//! Safe wrappers over the macOS process APIs.
//!
//! Everything here reads kernel state directly through `libproc` and
//! `sysctl`, the same interfaces `lsof` and `ps` are built on, so a full scan
//! needs no subprocesses. This is the only module that may use `unsafe`.
#![allow(unsafe_code)]

use std::ffi::{CStr, OsString, c_char, c_int};
use std::io;
use std::mem::MaybeUninit;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr;

use libproc::libproc::bsd_info::BSDInfo;
use libproc::libproc::file_info::{ListFDs, ProcFDType, pidfdinfo};
use libproc::libproc::net_info::{SocketFDInfo, SocketInfoKind, TcpSIState};
use libproc::libproc::proc_pid::{PIDInfo, PidInfoFlavor, listpidinfo, pidinfo, pidpath};
use libproc::processes::{ProcFilter, pids_by_type};

use crate::model::{Listener, StartTime};

/// What the kernel's process table says about one process.
#[derive(Debug, Clone)]
pub struct KernelProcess {
    pub pid: i32,
    pub ppid: i32,
    pub uid: u32,
    pub started: StartTime,
    /// Short process name; truncated by the kernel to 32 bytes.
    pub name: String,
    /// Size of the file descriptor table, an upper bound on open files.
    pub open_files: usize,
}

/// Every pid currently in the process table.
pub fn all_pids() -> io::Result<Vec<i32>> {
    let pids = pids_by_type(ProcFilter::All)?;
    Ok(pids
        .into_iter()
        .filter_map(|pid| i32::try_from(pid).ok())
        .filter(|&pid| pid > 0)
        .collect())
}

/// Looks up a live process. Returns `None` for a pid that does not exist,
/// has already exited (a zombie), or cannot be inspected.
pub fn process(pid: i32) -> Option<KernelProcess> {
    /// `SZOMB` from `<sys/proc.h>`: exited, waiting for its parent to reap it.
    const ZOMBIE: u32 = 5;

    let info = pidinfo::<BSDInfo>(pid, 0).ok()?;
    if info.pbi_status == ZOMBIE {
        return None;
    }
    let name = match c_chars_to_string(&info.pbi_name) {
        name if name.is_empty() => c_chars_to_string(&info.pbi_comm),
        name => name,
    };
    Some(KernelProcess {
        pid,
        ppid: i32::try_from(info.pbi_ppid).unwrap_or(0),
        uid: info.pbi_uid,
        started: StartTime {
            secs: info.pbi_start_tvsec,
            micros: u32::try_from(info.pbi_start_tvusec).unwrap_or(0),
        },
        name,
        open_files: usize::try_from(info.pbi_nfiles).unwrap_or(0),
    })
}

/// TCP sockets the process is listening on. Empty when it has none or when
/// its descriptors cannot be read (another user's process, without root).
pub fn listeners(pid: i32, open_files: usize) -> Vec<Listener> {
    let Ok(descriptors) = listpidinfo::<ListFDs>(pid, open_files) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for descriptor in descriptors {
        if !matches!(ProcFDType::from(descriptor.proc_fdtype), ProcFDType::Socket) {
            continue;
        }
        let Ok(socket) = pidfdinfo::<SocketFDInfo>(pid, descriptor.proc_fd) else {
            continue;
        };
        if let Some(listener) = tcp_listener(&socket)
            && !found.contains(&listener)
        {
            found.push(listener);
        }
    }
    found.sort_unstable();
    found
}

fn tcp_listener(socket: &SocketFDInfo) -> Option<Listener> {
    /// `INI_IPV6` from `<sys/proc_info.h>`.
    const IPV6: u8 = 0x2;

    if !matches!(
        SocketInfoKind::from(socket.psi.soi_kind),
        SocketInfoKind::Tcp
    ) {
        return None;
    }
    // SAFETY: `soi_kind` says this is a TCP socket, so the kernel filled in
    // the `pri_tcp` arm of the union.
    let tcp = unsafe { socket.psi.soi_proto.pri_tcp };
    if !matches!(TcpSIState::from(tcp.tcpsi_state), TcpSIState::Listen) {
        return None;
    }
    let inet = tcp.tcpsi_ini;
    // The kernel stores the port as a 16-bit network-order value widened to
    // an int, so the truncation is intended.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let port = u16::from_be(inet.insi_lport as u16);
    let addr = if inet.insi_vflag & IPV6 == 0 {
        // SAFETY: both arms of the address union are plain bytes, and every
        // bit pattern is a valid address.
        let v4 = unsafe { inet.insi_laddr.ina_46.i46a_addr4 };
        IpAddr::V4(Ipv4Addr::from(u32::from_be(v4.s_addr)))
    } else {
        // SAFETY: as above.
        let v6 = unsafe { inet.insi_laddr.ina_6 };
        IpAddr::V6(Ipv6Addr::from(v6.s6_addr))
    };
    Some(Listener { port, addr })
}

/// Absolute path of the executable the process is running.
pub fn exe_path(pid: i32) -> Option<PathBuf> {
    pidpath(pid).ok().map(PathBuf::from)
}

/// `proc_vnodepathinfo`, wired into libproc's typed `pidinfo` call.
#[repr(transparent)]
struct VnodePathInfo(libc::proc_vnodepathinfo);

impl PIDInfo for VnodePathInfo {
    fn flavor() -> PidInfoFlavor {
        PidInfoFlavor::VNodePathInfo
    }
}

/// Current working directory of the process.
pub fn cwd(pid: i32) -> Option<PathBuf> {
    let info = pidinfo::<VnodePathInfo>(pid, 0).ok()?;
    // libc models the kernel's `char[MAXPATHLEN]` as a nested array.
    #[allow(clippy::cast_sign_loss)]
    let path: Vec<u8> = info
        .0
        .pvi_cdir
        .vip_path
        .iter()
        .flatten()
        .map(|&byte| byte as u8)
        .take_while(|&byte| byte != 0)
        .collect();
    (!path.is_empty()).then(|| PathBuf::from(OsString::from_vec(path)))
}

/// Reads `KERN_PROCARGS2` (executable path, arguments and environment) for
/// many processes, reusing one buffer.
pub struct ArgsReader {
    buf: Vec<u8>,
}

impl ArgsReader {
    pub fn new() -> Self {
        Self {
            buf: vec![0; arg_max()],
        }
    }

    /// The raw buffer for `pid`, to be handed to [`crate::procargs::parse`].
    /// `None` when the process is gone or belongs to someone else.
    pub fn read(&mut self, pid: i32) -> Option<&[u8]> {
        let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        let mut len = self.buf.len();
        // SAFETY: `name` holds exactly the three integers passed as its
        // length, `buf` is writable for `len` bytes, and the kernel updates
        // `len` to the number of bytes it wrote.
        let status = unsafe {
            libc::sysctl(
                name.as_mut_ptr(),
                3,
                self.buf.as_mut_ptr().cast(),
                &raw mut len,
                ptr::null_mut(),
                0,
            )
        };
        (status == 0).then(|| &self.buf[..len.min(self.buf.len())])
    }
}

/// The kernel's limit on the size of arguments plus environment.
fn arg_max() -> usize {
    const FALLBACK: usize = 1 << 20;

    let mut name = [libc::CTL_KERN, libc::KERN_ARGMAX];
    let mut value: c_int = 0;
    let mut len = size_of::<c_int>();
    // SAFETY: `name` holds two integers, and `value` is writable for `len`
    // bytes, which is the size of the integer the kernel returns.
    let status = unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            2,
            (&raw mut value).cast(),
            &raw mut len,
            ptr::null_mut(),
            0,
        )
    };
    match usize::try_from(value) {
        Ok(max) if status == 0 && max > 0 => max,
        _ => FALLBACK,
    }
}

/// The real user id of this process.
pub fn current_uid() -> u32 {
    // SAFETY: `getuid` has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// Ask the process to exit.
    Terminate,
    /// Have the kernel end it immediately.
    Kill,
}

/// Sends a signal to one process.
pub fn send_signal(pid: i32, signal: Signal) -> io::Result<()> {
    let signal = match signal {
        Signal::Terminate => libc::SIGTERM,
        Signal::Kill => libc::SIGKILL,
    };
    // SAFETY: `kill` only takes integers. Callers never pass a pid below 2,
    // so this cannot address a process group or every process.
    if unsafe { libc::kill(pid, signal) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Formats a Unix timestamp in the local time zone, e.g. `Thu Dec 10 12:42`.
pub fn local_time(secs: u64) -> Option<String> {
    const FORMAT: &CStr = c"%a %b %d %H:%M";

    let time = libc::time_t::try_from(secs).ok()?;
    let mut broken_down = MaybeUninit::<libc::tm>::uninit();
    // SAFETY: both pointers are valid for the call, and `localtime_r`
    // initialises the output whenever it returns non-null.
    let broken_down = unsafe {
        if libc::localtime_r(&raw const time, broken_down.as_mut_ptr()).is_null() {
            return None;
        }
        broken_down.assume_init()
    };
    let mut buf = [0u8; 64];
    // SAFETY: `buf` is writable for the length passed, and `FORMAT` is a
    // NUL-terminated string. `strftime` returns how many bytes it wrote.
    let written = unsafe {
        libc::strftime(
            buf.as_mut_ptr().cast(),
            buf.len(),
            FORMAT.as_ptr(),
            &raw const broken_down,
        )
    };
    (written > 0).then(|| String::from_utf8_lossy(&buf[..written]).into_owned())
}

/// Converts a fixed-size, NUL-padded C string field.
fn c_chars_to_string(chars: &[c_char]) -> String {
    #[allow(clippy::cast_sign_loss)]
    let bytes: Vec<u8> = chars
        .iter()
        .map(|&byte| byte as u8)
        .take_while(|&byte| byte != 0)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn own_pid() -> i32 {
        i32::try_from(std::process::id()).unwrap()
    }

    #[test]
    fn finds_this_process_in_the_process_table() {
        let pid = own_pid();
        assert!(all_pids().unwrap().contains(&pid));

        let me = process(pid).expect("the running process exists");
        assert_eq!(me.pid, pid);
        assert_eq!(me.uid, current_uid());
        assert!(me.ppid > 0);
        assert!(me.started.secs > 0);
        assert!(!me.name.is_empty());
    }

    #[test]
    fn reports_nothing_for_a_pid_that_does_not_exist() {
        assert!(process(i32::MAX).is_none());
        assert!(listeners(i32::MAX, 16).is_empty());
        assert!(exe_path(i32::MAX).is_none());
        assert!(cwd(i32::MAX).is_none());
        assert!(ArgsReader::new().read(i32::MAX).is_none());
    }

    #[test]
    fn sees_a_listening_socket_with_its_address_and_port() {
        let v4 = TcpListener::bind("127.0.0.1:0").unwrap();
        let v6 = TcpListener::bind("[::1]:0").unwrap();
        let me = process(own_pid()).unwrap();

        let found = listeners(me.pid, me.open_files);
        for socket in [&v4, &v6] {
            let expected = socket.local_addr().unwrap();
            assert!(
                found.contains(&Listener {
                    port: expected.port(),
                    addr: expected.ip(),
                }),
                "missing {expected} in {found:?}"
            );
        }
    }

    #[test]
    fn ignores_sockets_that_are_connected_rather_than_listening() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = std::net::TcpStream::connect(server.local_addr().unwrap()).unwrap();
        let me = process(own_pid()).unwrap();

        let client_port = client.local_addr().unwrap().port();
        assert!(
            listeners(me.pid, me.open_files)
                .iter()
                .all(|listener| listener.port != client_port)
        );
    }

    #[test]
    fn reads_executable_working_directory_and_arguments() {
        let pid = own_pid();
        assert_eq!(
            exe_path(pid).unwrap().canonicalize().unwrap(),
            std::env::current_exe().unwrap().canonicalize().unwrap()
        );
        assert_eq!(
            cwd(pid).unwrap().canonicalize().unwrap(),
            std::env::current_dir().unwrap().canonicalize().unwrap()
        );

        let mut reader = ArgsReader::new();
        let parsed = crate::procargs::parse(reader.read(pid).unwrap()).unwrap();
        let expected: Vec<String> = std::env::args().collect();
        let actual: Vec<String> = parsed
            .argv
            .iter()
            .map(|arg| String::from_utf8_lossy(arg).into_owned())
            .collect();
        assert_eq!(actual, expected);
        assert!(parsed.env.iter().any(|entry| entry.starts_with(b"PATH=")));
    }

    #[test]
    fn formats_local_time() {
        let formatted = local_time(1_765_400_556).unwrap();
        assert_eq!(
            formatted.split(' ').count(),
            4,
            "unexpected format: {formatted}"
        );
        assert!(formatted.contains(':'));
    }
}
