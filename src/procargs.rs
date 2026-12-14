//! Parser for the `KERN_PROCARGS2` buffer.
//!
//! The kernel hands back the memory it set up for a process at `exec` time:
//!
//! ```text
//! argc: i32 | exec path \0 | padding \0... | argv[0] \0 ... argv[argc-1] \0 | env \0 ... | \0
//! ```
//!
//! This is the same source `ps` reads. Parsing is kept separate from the
//! `sysctl` call so it can be tested on fixed bytes.

/// Borrowed view of a parsed `KERN_PROCARGS2` buffer.
#[derive(Debug, PartialEq, Eq)]
pub struct ProcArgs<'a> {
    /// The path passed to `exec`, which may be relative.
    pub exec_path: &'a [u8],
    pub argv: Vec<&'a [u8]>,
    /// `NAME=value` entries.
    pub env: Vec<&'a [u8]>,
}

/// Parses a `KERN_PROCARGS2` buffer, or returns `None` if it is truncated
/// before the executable path.
pub fn parse(buf: &[u8]) -> Option<ProcArgs<'_>> {
    let (argc, rest) = buf.split_first_chunk::<4>()?;
    let argc = usize::try_from(i32::from_ne_bytes(*argc)).ok()?;

    let path_end = rest.iter().position(|&byte| byte == 0)?;
    let (exec_path, rest) = rest.split_at(path_end);

    let padding = rest
        .iter()
        .position(|&byte| byte != 0)
        .unwrap_or(rest.len());
    let mut strings = rest[padding..].split(|&byte| byte == 0);

    // Arguments are taken by count, because an argument may be empty.
    let argv: Vec<&[u8]> = strings.by_ref().take(argc).collect();
    // The environment ends at the first empty string.
    let env = strings.take_while(|entry| !entry.is_empty()).collect();

    Some(ProcArgs {
        exec_path,
        argv,
        env,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer(argc: i32, body: &[u8]) -> Vec<u8> {
        let mut buf = argc.to_ne_bytes().to_vec();
        buf.extend_from_slice(body);
        buf
    }

    #[test]
    fn parses_path_arguments_and_environment() {
        let buf = buffer(
            3,
            b"/usr/bin/node\0\0\0\0node\0server.js\0--port=3000\0HOME=/Users/me\0TERM_PROGRAM=ghostty\0\0\0",
        );
        let args = parse(&buf).unwrap();
        assert_eq!(args.exec_path, b"/usr/bin/node");
        assert_eq!(args.argv, [&b"node"[..], b"server.js", b"--port=3000"]);
        assert_eq!(args.env, [&b"HOME=/Users/me"[..], b"TERM_PROGRAM=ghostty"]);
    }

    #[test]
    fn keeps_empty_arguments() {
        let buf = buffer(3, b"/bin/echo\0echo\0\0two\0A=1\0\0");
        let args = parse(&buf).unwrap();
        assert_eq!(args.argv, [&b"echo"[..], b"", b"two"]);
        assert_eq!(args.env, [&b"A=1"[..]]);
    }

    #[test]
    fn handles_a_process_without_environment() {
        let buf = buffer(1, b"/bin/sleep\0\0sleep\0\0");
        let args = parse(&buf).unwrap();
        assert_eq!(args.argv, [&b"sleep"[..]]);
        assert!(args.env.is_empty());
    }

    #[test]
    fn tolerates_fewer_arguments_than_argc_claims() {
        let buf = buffer(5, b"/bin/sh\0sh\0-c");
        let args = parse(&buf).unwrap();
        assert_eq!(args.argv, [&b"sh"[..], b"-c"]);
        assert!(args.env.is_empty());
    }

    #[test]
    fn rejects_truncated_or_nonsensical_buffers() {
        assert_eq!(parse(b""), None);
        assert_eq!(parse(b"\x01\0"), None);
        assert_eq!(parse(&buffer(1, b"/no/terminator")), None);
        assert_eq!(parse(&buffer(-1, b"/bin/sh\0sh\0")), None);
    }
}
