//! Plain data types shared by the inspection, classification and rendering code.

use std::fmt;
use std::net::IpAddr;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use serde::Serialize;

/// When a process started, to the microsecond.
///
/// A pid alone does not identify a process because the kernel reuses pids.
/// A pid together with its start time does, so this doubles as the token that
/// `stop --started` checks before signalling anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StartTime {
    pub secs: u64,
    pub micros: u32,
}

impl fmt::Display for StartTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{:06}", self.secs, self.micros)
    }
}

impl FromStr for StartTime {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let invalid = || format!("invalid start token `{s}` (expected SECONDS.MICROSECONDS)");
        let (secs, micros) = s.split_once('.').ok_or_else(invalid)?;
        if micros.len() != 6 {
            return Err(invalid());
        }
        Ok(Self {
            secs: secs.parse().map_err(|_| invalid())?,
            micros: micros.parse().map_err(|_| invalid())?,
        })
    }
}

/// A TCP socket in the listening state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Listener {
    pub port: u16,
    pub addr: IpAddr,
}

impl Listener {
    /// True when something other than this machine can connect.
    pub fn is_exposed(&self) -> bool {
        !self.addr.is_loopback()
    }

    /// The bind address the way `lsof` prints it: `*` for any interface,
    /// brackets around IPv6.
    pub fn host(&self) -> String {
        match self.addr {
            addr if addr.is_unspecified() => "*".to_owned(),
            IpAddr::V4(addr) => addr.to_string(),
            IpAddr::V6(addr) => format!("[{addr}]"),
        }
    }
}

impl fmt::Display for Listener {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.host(), self.port)
    }
}

/// Which section of the output a process belongs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Category {
    /// Listening, and running a language runtime, web server or database.
    DevServer,
    /// Not listening, but orphaned and looks like a dev tool or agent.
    Leftover,
    /// Listening, but neither a dev runtime nor part of macOS or an app.
    Tool,
    /// Listening, and part of macOS or an installed application.
    System,
}

impl Category {
    pub fn heading(self) -> &'static str {
        match self {
            Self::DevServer => "DEV SERVERS",
            Self::Leftover => "LEFTOVERS WITH NO PORT",
            Self::Tool => "AGENTS AND TOOLS",
            Self::System => "APPS AND SYSTEM",
        }
    }
}

/// Something about a process that deserves a second look.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Flag {
    /// The executable on disk was removed or replaced while the process kept
    /// running, typically by a package upgrade.
    BinaryDeleted,
    /// Bound to a non-loopback address, so reachable from the network.
    OpenToNetwork,
    /// Running for longer than the configured threshold.
    Old,
}

impl Flag {
    pub fn label(self) -> &'static str {
        match self {
            Self::BinaryDeleted => "binary deleted",
            Self::OpenToNetwork => "open to network",
            Self::Old => "old",
        }
    }

    /// Flags that mean "broken" rather than "worth a look".
    pub fn is_severe(self) -> bool {
        matches!(self, Self::BinaryDeleted)
    }
}

/// One process worth showing, with everything the renderers need.
#[derive(Debug, Clone)]
pub struct Entry {
    pub pid: i32,
    pub ppid: i32,
    pub uid: u32,
    /// Kernel name of the parent process, when it still exists.
    pub parent_name: Option<String>,
    /// Human-friendly name, e.g. `vite` rather than `node`.
    pub name: String,
    pub category: Category,
    pub listeners: Vec<Listener>,
    pub cwd: Option<PathBuf>,
    pub exe: Option<PathBuf>,
    pub argv: Vec<String>,
    pub started: StartTime,
    pub age: Duration,
    /// The agent, editor or terminal that started the process, if it left a
    /// recognisable marker in the environment.
    pub launcher: Option<String>,
    /// The launchd job that owns the process, if any.
    pub launchd_label: Option<String>,
    pub flags: Vec<Flag>,
}

impl Entry {
    /// Distinct listening ports, ascending.
    pub fn ports(&self) -> Vec<u16> {
        let mut ports: Vec<u16> = self.listeners.iter().map(|l| l.port).collect();
        ports.sort_unstable();
        ports.dedup();
        ports
    }

    /// Distinct `host:port` strings, in listener order.
    pub fn bindings(&self) -> Vec<String> {
        let mut seen = Vec::new();
        for listener in &self.listeners {
            let binding = listener.to_string();
            if !seen.contains(&binding) {
                seen.push(binding);
            }
        }
        seen
    }

    /// The command line, falling back to the executable path or name.
    pub fn command(&self) -> String {
        if !self.argv.is_empty() {
            return self.argv.join(" ");
        }
        self.exe
            .as_ref()
            .map_or_else(|| self.name.clone(), |exe| exe.display().to_string())
    }

    /// Whether this entry should turn the menu bar icon into a warning.
    pub fn needs_attention(&self) -> bool {
        match self.category {
            Category::DevServer | Category::Leftover => !self.flags.is_empty(),
            Category::Tool => self.flags.iter().any(|flag| flag.is_severe()),
            Category::System => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn start_time_round_trips_through_its_token() {
        let started = StartTime {
            secs: 1_765_400_556,
            micros: 42,
        };
        assert_eq!(started.to_string(), "1765400556.000042");
        assert_eq!(started.to_string().parse::<StartTime>(), Ok(started));
    }

    #[test]
    fn start_time_rejects_malformed_tokens() {
        for token in ["", "123", "123.45", "abc.000001", "1.0000001", "-1.000000"] {
            assert!(token.parse::<StartTime>().is_err(), "accepted `{token}`");
        }
    }

    #[test]
    fn listeners_format_like_lsof() {
        let listener = |addr: IpAddr| Listener { port: 3000, addr };
        assert_eq!(
            listener(Ipv4Addr::LOCALHOST.into()).to_string(),
            "127.0.0.1:3000"
        );
        assert_eq!(listener(Ipv4Addr::UNSPECIFIED.into()).to_string(), "*:3000");
        assert_eq!(listener(Ipv6Addr::UNSPECIFIED.into()).to_string(), "*:3000");
        assert_eq!(
            listener(Ipv6Addr::LOCALHOST.into()).to_string(),
            "[::1]:3000"
        );
    }

    #[test]
    fn only_loopback_listeners_are_private() {
        let exposed = |addr: IpAddr| Listener { port: 1, addr }.is_exposed();
        assert!(!exposed(Ipv4Addr::LOCALHOST.into()));
        assert!(!exposed(Ipv6Addr::LOCALHOST.into()));
        assert!(exposed(Ipv4Addr::UNSPECIFIED.into()));
        assert!(exposed(Ipv6Addr::UNSPECIFIED.into()));
        assert!(exposed(Ipv4Addr::new(192, 168, 1, 20).into()));
    }
}

/// A realistic entry for renderer tests.
#[cfg(test)]
pub mod fixtures {
    use super::*;
    use std::net::Ipv4Addr;

    pub fn sample() -> Entry {
        Entry {
            pid: 4242,
            ppid: 500,
            uid: 501,
            parent_name: Some("zsh".to_owned()),
            name: "vite".to_owned(),
            category: Category::DevServer,
            listeners: vec![Listener {
                port: 3005,
                addr: Ipv4Addr::UNSPECIFIED.into(),
            }],
            cwd: Some(PathBuf::from("/Users/me/code/shop")),
            exe: Some(PathBuf::from("/opt/homebrew/bin/node")),
            argv: [
                "node",
                "/Users/me/code/shop/node_modules/vite/bin/vite.js",
                "--host",
                "0.0.0.0",
            ]
            .map(str::to_owned)
            .to_vec(),
            started: StartTime {
                secs: 1_765_400_556,
                micros: 123,
            },
            age: Duration::from_secs(90_000),
            launcher: Some("Grok".to_owned()),
            launchd_label: None,
            flags: vec![Flag::OpenToNetwork, Flag::Old],
        }
    }
}
