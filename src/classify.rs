//! Pure decisions about a process: which section it belongs in, what to call
//! it, who started it and what is worth flagging.
//!
//! Nothing here touches the operating system, so every rule is unit tested.

use std::path::Path;
use std::time::Duration;

use crate::model::{Category, Flag, Listener};

/// Runtimes, servers and databases that serve project code. A listening
/// process running one of these is a dev server.
const DEV_RUNTIMES: &[&str] = &[
    "air",
    "beam.smp",
    "bun",
    "caddy",
    "cargo",
    "deno",
    "dotnet",
    "esbuild",
    "go",
    "gunicorn",
    "httpd",
    "hugo",
    "java",
    "jekyll",
    "mongod",
    "mysqld",
    "next-server",
    "nginx",
    "node",
    "nodemon",
    "php",
    "postgres",
    "puma",
    "python",
    "rails",
    "redis-server",
    "ruby",
    "ts-node",
    "tsx",
    "uvicorn",
    "vite",
    "webpack",
    "workerd",
    "wrangler",
];

/// Agents and package runners that are worth flagging when orphaned, on top
/// of everything in [`DEV_RUNTIMES`].
const AGENT_TOOLS: &[&str] = &[
    "claude",
    "codex",
    "cursor-agent",
    "gemini",
    "grok",
    "npm",
    "npx",
    "opencode",
    "pnpm",
    "uv",
    "uvx",
    "yarn",
];

/// Interpreters whose first script argument is a better name than their own.
const INTERPRETERS: &[&str] = &[
    "bun", "deno", "java", "node", "perl", "php", "python", "ruby", "ts-node", "tsx",
];

/// Interpreter flags that consume the following argument.
const FLAGS_WITH_VALUE: &[&str] = &[
    "--conditions",
    "--experimental-loader",
    "--import",
    "--loader",
    "--require",
    "-C",
    "-I",
    "-W",
    "-X",
    "-classpath",
    "-cp",
    "-r",
];

/// Subcommands of `bun` and `deno` that precede the script.
const RUNNER_SUBCOMMANDS: &[&str] = &["run", "serve", "task", "test", "x"];

/// Script names that say nothing about what is running.
const GENERIC_STEMS: &[&str] = &[
    "__main__", "app", "bin", "cli", "dev", "index", "main", "manage", "run", "server", "start",
];

const SCRIPT_EXTENSIONS: &[&str] = &[
    ".cjs", ".cts", ".jar", ".js", ".jsx", ".mjs", ".mts", ".php", ".pl", ".py", ".rb", ".ts",
    ".tsx",
];

/// Directories whose contents belong to macOS or an installed application.
const SYSTEM_PREFIXES: &[&str] = &[
    "/Applications/",
    "/Library/Apple/",
    "/System/",
    "/sbin/",
    "/usr/libexec/",
    "/usr/sbin/",
];

/// Coding agents, matched by the environment variables they set for the
/// commands they run. Earlier entries win, because agents get nested: Grok,
/// for one, also sets Cursor's variables.
const AGENT_MARKERS: &[(&str, &[&str])] = &[
    ("Grok", &["GROK_AGENT", "GROK_SESSION_ID"]),
    ("Claude Code", &["CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT"]),
    (
        "Codex",
        &["CODEX_THREAD_ID", "CODEX_SESSION_ID", "CODEX_SANDBOX"],
    ),
    (
        "Cursor",
        &["CURSOR_AGENT", "CURSOR_AGENT_WORKER_ID", "CURSOR_TRACE_ID"],
    ),
];

/// Friendlier names for well-known `TERM_PROGRAM` values.
const TERMINALS: &[(&str, &str)] = &[
    ("Apple_Terminal", "Terminal"),
    ("WarpTerminal", "Warp"),
    ("ghostty", "Ghostty"),
    ("iTerm.app", "iTerm"),
    ("vscode", "VS Code"),
    ("zed", "Zed"),
];

/// The few facts taken from a process's environment.
///
/// Only variable *names* are inspected, plus the values of `TERM_PROGRAM` and
/// `XPC_SERVICE_NAME`, neither of which is sensitive. No other value is kept.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct EnvFacts {
    /// The agent, editor or terminal that started the process.
    pub launcher: Option<String>,
    /// The launchd service name the process was started under, if any.
    pub xpc_service_name: Option<String>,
}

impl EnvFacts {
    pub fn from_env<'a>(entries: impl IntoIterator<Item = &'a [u8]>) -> Self {
        let mut agent: Option<usize> = None;
        let mut terminal = None;
        let mut xpc_service_name = None;

        for entry in entries {
            let Some(separator) = entry.iter().position(|&byte| byte == b'=') else {
                continue;
            };
            let Ok(name) = std::str::from_utf8(&entry[..separator]) else {
                continue;
            };
            let value = || String::from_utf8_lossy(&entry[separator + 1..]).into_owned();
            match name {
                "TERM_PROGRAM" => terminal = Some(value()),
                "XPC_SERVICE_NAME" => xpc_service_name = Some(value()),
                _ => {
                    let rank = AGENT_MARKERS
                        .iter()
                        .position(|(_, markers)| markers.contains(&name));
                    if let Some(rank) = rank {
                        agent = Some(agent.map_or(rank, |best| best.min(rank)));
                    }
                }
            }
        }

        let launcher = agent
            .map(|rank| AGENT_MARKERS[rank].0.to_owned())
            .or_else(|| terminal.filter(|name| !name.is_empty()).map(terminal_name));
        Self {
            launcher,
            xpc_service_name,
        }
    }
}

fn terminal_name(term_program: String) -> String {
    TERMINALS
        .iter()
        .find(|(raw, _)| *raw == term_program)
        .map_or(term_program, |(_, friendly)| (*friendly).to_owned())
}

/// The launchd job that owns a process, or `None` if it has no owner.
///
/// launchd sets `XPC_SERVICE_NAME` to the job label for everything it starts,
/// and to `0` for a login session. Children inherit the variable, so a
/// process reparented to launchd after its real parent died can still carry
/// an *application's* label; that case is told apart by checking that the
/// executable actually lives inside an app bundle.
pub fn launchd_job(
    ppid: i32,
    xpc_service_name: Option<&str>,
    exe: Option<&Path>,
) -> Option<String> {
    if ppid != 1 {
        return None;
    }
    let label = xpc_service_name.filter(|label| !label.is_empty() && *label != "0")?;
    let in_app_bundle = || {
        exe.and_then(Path::to_str)
            .is_some_and(|path| path.contains(".app/Contents/"))
    };
    (!label.starts_with("application.") || in_app_bundle()).then(|| label.to_owned())
}

/// Whether an executable belongs to macOS or an installed application.
pub fn is_system_path(exe: &Path, home: Option<&Path>) -> bool {
    let in_user_applications =
        || home.is_some_and(|home| exe.starts_with(home.join("Applications")));
    exe.to_str().is_some_and(|path| {
        SYSTEM_PREFIXES
            .iter()
            .any(|prefix| path.starts_with(prefix))
    }) || in_user_applications()
}

/// Normalises an executable name for table lookups: lower case, with
/// versioned Pythons (`python3.12`, `Python`) collapsed to `python`.
pub fn runtime_key(exe_name: &str) -> String {
    let key = exe_name.to_lowercase();
    if key.starts_with("python") {
        "python".to_owned()
    } else {
        key
    }
}

/// The name a process was started under: the last component of `argv[0]`.
///
/// This is what its launcher meant it to be called, and it is often more
/// telling than the file on disk: a CLI installed as `versions/2.1.3` with a
/// `claude` symlink, or an app helper that runs a bundled `node` under its
/// own name. `None` when `argv[0]` is missing or has been rewritten into a
/// status line such as `nginx: worker process`.
pub fn invoked_name(argv: &[String]) -> Option<&str> {
    let first = argv.first()?;
    if first.contains(": ") {
        return None;
    }
    let name = first.rsplit('/').next()?.trim_start_matches('-');
    (!name.is_empty()).then_some(name)
}

/// Everything [`categorize`] needs to know about a process.
#[derive(Debug, Clone, Copy)]
pub struct Traits<'a> {
    pub listening: bool,
    pub ppid: i32,
    /// The executable belongs to macOS or an installed application.
    pub is_system: bool,
    /// The parent process does.
    pub parent_is_app: bool,
    pub launchd_managed: bool,
    /// File name of the executable on disk.
    pub exe_name: &'a str,
    /// See [`invoked_name`].
    pub invoked_name: &'a str,
    pub argv: &'a [String],
}

/// Decides which section a process belongs in, or `None` to leave it out.
pub fn categorize(traits: Traits<'_>) -> Option<Category> {
    let is_dev_runtime = |name: &str| DEV_RUNTIMES.contains(&runtime_key(name).as_str());
    let is_agent_tool = |name: &str| AGENT_TOOLS.contains(&runtime_key(name).as_str());

    if traits.listening {
        return Some(if traits.is_system {
            Category::System
        } else if is_dev_runtime(traits.invoked_name) {
            // Checked before the parent, so a server started straight from
            // an IDE's run button still counts as a dev server.
            Category::DevServer
        } else if traits.parent_is_app {
            // A helper an app runs under its own name, whatever it is built on.
            Category::System
        } else if is_dev_runtime(traits.exe_name) {
            Category::DevServer
        } else {
            Category::Tool
        });
    }

    let orphaned = traits.ppid == 1 && !traits.launchd_managed && !traits.is_system;
    let looks_like_dev_tooling = [traits.invoked_name, traits.exe_name]
        .into_iter()
        .any(|name| is_dev_runtime(name) || is_agent_tool(name))
        || traits.argv.iter().any(|arg| mentions_mcp(arg));
    (orphaned && looks_like_dev_tooling).then_some(Category::Leftover)
}

/// True when `mcp` appears as its own word, as in `--mcp`, `foo-mcp` or
/// `mcp_server.py`, but not inside another word.
fn mentions_mcp(arg: &str) -> bool {
    let lower = arg.to_lowercase();
    let bytes = lower.as_bytes();
    lower.match_indices("mcp").any(|(start, matched)| {
        let end = start + matched.len();
        let boundary = |byte: Option<&u8>| byte.is_none_or(|byte| !byte.is_ascii_alphanumeric());
        boundary(start.checked_sub(1).and_then(|index| bytes.get(index)))
            && boundary(bytes.get(end))
    })
}

/// Decides what to flag about a process.
pub fn flags(
    category: Category,
    listeners: &[Listener],
    binary_deleted: bool,
    launchd_managed: bool,
    age: Duration,
    old_after: Duration,
) -> Vec<Flag> {
    let mut flags = Vec::new();
    if category == Category::System {
        return flags;
    }
    if binary_deleted {
        flags.push(Flag::BinaryDeleted);
    }
    if listeners.iter().any(Listener::is_exposed) {
        flags.push(Flag::OpenToNetwork);
    }
    // Services under launchd are meant to stay up, and tools such as local
    // model servers run for days by design; age only says something about
    // dev servers and orphans.
    let age_matters = matches!(category, Category::DevServer | Category::Leftover);
    if age_matters && !launchd_managed && age > old_after {
        flags.push(Flag::Old);
    }
    flags
}

/// A name that says what is running: `vite` instead of `node`,
/// `http.server` instead of `python3`. `name` is the process's
/// [`invoked_name`], or its executable's file name without one.
pub fn display_name(name: &str, argv: &[String]) -> String {
    let key = runtime_key(name);
    if !INTERPRETERS.contains(&key.as_str()) {
        return name.to_owned();
    }

    let mut args = argv.iter().skip(1).map(String::as_str);
    let mut seen_subcommand = false;
    let script = loop {
        let Some(arg) = args.next() else {
            break None;
        };
        match arg {
            "-m" | "-jar" => break args.next(),
            "-e" | "-c" | "-p" | "--eval" | "--print" => {
                return format!("{name} (inline script)");
            }
            _ if FLAGS_WITH_VALUE.contains(&arg) => {
                args.next();
            }
            _ if arg.starts_with('-') => {}
            _ if !seen_subcommand
                && matches!(key.as_str(), "bun" | "deno")
                && RUNNER_SUBCOMMANDS.contains(&arg) =>
            {
                seen_subcommand = true;
            }
            _ => break Some(arg),
        }
    };
    script
        .and_then(script_name)
        .unwrap_or_else(|| name.to_owned())
}

/// Names a script by its file stem, falling back to its npm package or
/// parent directory when the stem is generic (`index.js`, `main.py`).
/// `None` when nothing about the path is informative.
fn script_name(script: &str) -> Option<String> {
    let file = script.rsplit('/').next().unwrap_or(script);
    let stem = strip_version(strip_extension(file));
    if !stem.is_empty() && !GENERIC_STEMS.contains(&stem) {
        return Some(stem.to_owned());
    }

    if let Some((_, inside)) = script.rsplit_once("node_modules/") {
        let mut segments = inside.split('/');
        match (segments.next(), segments.next()) {
            (Some(scope), Some(package)) if scope.starts_with('@') => {
                return Some(format!("{scope}/{package}"));
            }
            (Some(package), _) if !package.starts_with('.') => return Some(package.to_owned()),
            _ => {}
        }
    }

    script
        .rsplit('/')
        .nth(1)
        .filter(|parent| !parent.is_empty() && *parent != "." && *parent != "..")
        .map(str::to_owned)
}

fn strip_extension(file: &str) -> &str {
    SCRIPT_EXTENSIONS
        .iter()
        .find_map(|extension| file.strip_suffix(extension))
        .unwrap_or(file)
}

/// Drops a trailing version such as `-4.17.1`, as in `yarn-4.17.1.cjs`.
fn strip_version(stem: &str) -> &str {
    match stem.rsplit_once('-') {
        Some((name, version))
            if !name.is_empty()
                && version.contains('.')
                && version.split('.').all(|part| {
                    !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())
                }) =>
        {
            name
        }
        _ => stem,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    fn args(command: &str) -> Vec<String> {
        command.split(' ').map(str::to_owned).collect()
    }

    fn name(exe: &str, command: &str) -> String {
        display_name(exe, &args(command))
    }

    #[test]
    fn names_node_processes_after_what_they_run() {
        assert_eq!(
            name(
                "node",
                "node /repo/app/node_modules/vite/bin/vite.js --port 3005"
            ),
            "vite"
        );
        assert_eq!(
            name("node", "node /repo/node_modules/.bin/next dev"),
            "next"
        );
        assert_eq!(
            name(
                "node",
                "node /repo/.yarn/releases/yarn-4.17.1.cjs workspace app dev"
            ),
            "yarn"
        );
        assert_eq!(
            name("node", "node /repo/node_modules/@scope/tool/dist/index.js"),
            "@scope/tool"
        );
        assert_eq!(
            name("node", "node /repo/node_modules/some-pkg/dist/cli.js serve"),
            "some-pkg"
        );
        assert_eq!(
            name(
                "node",
                "node --liftoff-only --require ./hook.js /opt/x/codegraph.js serve"
            ),
            "codegraph"
        );
        assert_eq!(name("node", "node /repo/services/api/server.js"), "api");
        assert_eq!(
            name("node", "node -e setInterval(()=>{},1000)"),
            "node (inline script)"
        );
        assert_eq!(name("node", "node"), "node");
    }

    #[test]
    fn names_python_and_other_interpreters() {
        assert_eq!(
            name("python3.12", "python3 -m http.server 8000"),
            "http.server"
        );
        assert_eq!(
            name("Python", "Python /Users/me/.tools/notes_mcp.py"),
            "notes_mcp"
        );
        assert_eq!(
            name(
                "python3",
                "python3 -X dev -W ignore /srv/blog/manage.py runserver"
            ),
            "blog"
        );
        assert_eq!(name("ruby", "ruby -I lib bin/rails server"), "rails");
        assert_eq!(
            name("java", "java -Xmx2g -jar /opt/tools/metabase.jar"),
            "metabase"
        );
        assert_eq!(name("bun", "bun run src/worker.ts"), "worker");
        assert_eq!(name("bun", "bun run dev"), "bun");
        assert_eq!(name("deno", "deno run --allow-net api/main.ts"), "api");
    }

    #[test]
    fn leaves_ordinary_binaries_alone() {
        assert_eq!(
            name("postgres", "postgres -D /opt/homebrew/var/postgresql@18"),
            "postgres"
        );
        assert_eq!(
            name("llama-server", "llama-server -m model.gguf"),
            "llama-server"
        );
    }

    #[test]
    fn normalises_runtime_names() {
        assert_eq!(runtime_key("Python"), "python");
        assert_eq!(runtime_key("python3.12"), "python");
        assert_eq!(runtime_key("node"), "node");
        assert_eq!(runtime_key("Google Chrome"), "google chrome");
    }

    fn traits<'a>(exe_name: &'a str, argv: &'a [String]) -> Traits<'a> {
        Traits {
            listening: true,
            ppid: 500,
            is_system: false,
            parent_is_app: false,
            launchd_managed: false,
            exe_name,
            invoked_name: exe_name,
            argv,
        }
    }

    #[test]
    fn takes_the_invoked_name_from_argv0() {
        let invoked = |argv0: &str| invoked_name(&[argv0.to_owned()]).map(str::to_owned);
        assert_eq!(invoked("claude").as_deref(), Some("claude"));
        assert_eq!(
            invoked("/Users/me/.local/bin/cursor-agent").as_deref(),
            Some("cursor-agent")
        );
        assert_eq!(
            invoked("Raycast Backend").as_deref(),
            Some("Raycast Backend")
        );
        assert_eq!(
            invoked("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome").as_deref(),
            Some("Google Chrome")
        );
        // A login shell.
        assert_eq!(invoked("-zsh").as_deref(), Some("zsh"));
        // Rewritten into a status line, or missing altogether.
        assert_eq!(invoked("nginx: worker process"), None);
        assert_eq!(invoked(""), None);
        assert_eq!(invoked_name(&[]), None);
    }

    #[test]
    fn an_app_helper_is_system_but_a_server_started_from_an_ide_is_not() {
        // Raycast runs its backend on a bundled node, under its own name.
        let helper = Traits {
            parent_is_app: true,
            invoked_name: "Raycast Backend",
            ..traits("node", NO_ARGS)
        };
        assert_eq!(categorize(helper), Some(Category::System));

        // An IDE's run button starts `node` directly.
        let from_ide = Traits {
            parent_is_app: true,
            ..traits("node", NO_ARGS)
        };
        assert_eq!(categorize(from_ide), Some(Category::DevServer));

        // A worker that renamed itself is still judged by its executable.
        let worker = Traits {
            invoked_name: "nginx",
            ..traits("nginx", NO_ARGS)
        };
        assert_eq!(categorize(worker), Some(Category::DevServer));
    }

    #[test]
    fn an_agent_that_runs_on_a_private_node_is_still_a_leftover() {
        let worker = Traits {
            invoked_name: "cursor-agent",
            ..idle("node", NO_ARGS)
        };
        assert_eq!(categorize(worker), Some(Category::Leftover));
    }

    const NO_ARGS: &[String] = &[];

    fn idle<'a>(exe_name: &'a str, argv: &'a [String]) -> Traits<'a> {
        Traits {
            listening: false,
            ppid: 1,
            ..traits(exe_name, argv)
        }
    }

    #[test]
    fn sorts_listeners_into_dev_servers_tools_and_system() {
        let none = NO_ARGS;
        assert_eq!(categorize(traits("node", none)), Some(Category::DevServer));
        assert_eq!(
            categorize(traits("Python", none)),
            Some(Category::DevServer)
        );
        assert_eq!(
            categorize(traits("postgres", none)),
            Some(Category::DevServer)
        );
        assert_eq!(
            categorize(traits("llama-server", none)),
            Some(Category::Tool)
        );
        assert_eq!(
            categorize(Traits {
                is_system: true,
                ..traits("node", none)
            }),
            Some(Category::System)
        );
    }

    #[test]
    fn only_orphaned_dev_tooling_counts_as_a_leftover() {
        let none = NO_ARGS;

        assert_eq!(categorize(idle("node", none)), Some(Category::Leftover));
        assert_eq!(
            categorize(idle("cursor-agent", none)),
            Some(Category::Leftover)
        );
        assert_eq!(
            categorize(idle("helper", &args("helper serve --mcp"))),
            Some(Category::Leftover)
        );

        // An ordinary background process is none of our business.
        assert_eq!(categorize(idle("Dropbox", none)), None);
        // Still has a parent, so it is not orphaned.
        assert_eq!(
            categorize(Traits {
                ppid: 500,
                ..idle("node", none)
            }),
            None
        );
        // launchd runs it on purpose.
        assert_eq!(
            categorize(Traits {
                launchd_managed: true,
                ..idle("node", none)
            }),
            None
        );
        assert_eq!(
            categorize(Traits {
                is_system: true,
                ..idle("node", none)
            }),
            None
        );
    }

    #[test]
    fn recognises_mcp_only_as_a_whole_word() {
        for arg in [
            "--mcp",
            "mcp",
            "notes-mcp",
            "/tools/notes_mcp.py",
            "MCP-server",
            "serve.mcp",
        ] {
            assert!(mentions_mcp(arg), "missed `{arg}`");
        }
        for arg in ["", "tmcp", "mcpd", "--compress", "armcpu"] {
            assert!(!mentions_mcp(arg), "false positive on `{arg}`");
        }
    }

    fn env(entries: &[&str]) -> EnvFacts {
        EnvFacts::from_env(entries.iter().map(|entry| entry.as_bytes()))
    }

    #[test]
    fn detects_the_agent_that_started_a_process() {
        assert_eq!(
            env(&["CLAUDECODE=1"]).launcher.as_deref(),
            Some("Claude Code")
        );
        assert_eq!(
            env(&["CODEX_THREAD_ID=abc"]).launcher.as_deref(),
            Some("Codex")
        );
        assert_eq!(
            env(&["CURSOR_AGENT_WORKER_ID=abc"]).launcher.as_deref(),
            Some("Cursor")
        );
        assert_eq!(env(&["HOME=/Users/me", "PATH=/bin"]).launcher, None);
    }

    #[test]
    fn prefers_the_innermost_agent_and_agents_over_terminals() {
        // Grok exports Cursor's variables too.
        let nested = env(&["CURSOR_AGENT=1", "TERM_PROGRAM=ghostty", "GROK_AGENT=1"]);
        assert_eq!(nested.launcher.as_deref(), Some("Grok"));
        assert_eq!(
            env(&["TERM_PROGRAM=ghostty"]).launcher.as_deref(),
            Some("Ghostty")
        );
        assert_eq!(
            env(&["TERM_PROGRAM=vscode"]).launcher.as_deref(),
            Some("VS Code")
        );
        assert_eq!(
            env(&["TERM_PROGRAM=WezTerm"]).launcher.as_deref(),
            Some("WezTerm")
        );
        assert_eq!(env(&["TERM_PROGRAM="]).launcher, None);
    }

    #[test]
    fn matches_marker_names_exactly_and_never_keeps_values() {
        // A variable that merely shares a prefix is not a marker.
        assert_eq!(env(&["CODEX_HOME=/Users/me/.codex"]).launcher, None);
        assert_eq!(env(&["NOT_CLAUDECODE=1", "malformed", "=x"]).launcher, None);

        let facts = env(&["API_KEY=secret", "XPC_SERVICE_NAME=com.example.job"]);
        assert_eq!(facts.xpc_service_name.as_deref(), Some("com.example.job"));
        assert!(!format!("{facts:?}").contains("secret"));
    }

    #[test]
    fn tells_launchd_jobs_from_orphans() {
        let cellar = Path::new("/opt/homebrew/opt/postgresql@18/bin/postgres");
        let app = Path::new("/Applications/Spotify.app/Contents/MacOS/Spotify");
        let app_label = Some("application.com.spotify.client.1.2");

        assert_eq!(
            launchd_job(1, Some("homebrew.mxcl.postgresql@18"), Some(cellar)).as_deref(),
            Some("homebrew.mxcl.postgresql@18")
        );
        assert_eq!(launchd_job(1, app_label, Some(app)).as_deref(), app_label);
        // Inherited an app's label, but is not the app: an orphan.
        assert_eq!(
            launchd_job(1, app_label, Some(Path::new("/opt/homebrew/bin/node"))),
            None
        );
        // Started from a login session.
        assert_eq!(launchd_job(1, Some("0"), Some(cellar)), None);
        assert_eq!(launchd_job(1, None, Some(cellar)), None);
        // Has a real parent.
        assert_eq!(
            launchd_job(500, Some("homebrew.mxcl.postgresql@18"), Some(cellar)),
            None
        );
    }

    #[test]
    fn recognises_system_and_application_paths() {
        let home = Some(Path::new("/Users/me"));
        for path in [
            "/System/Library/CoreServices/ControlCenter.app/Contents/MacOS/ControlCenter",
            "/Applications/Spotify.app/Contents/MacOS/Spotify",
            "/usr/libexec/rapportd",
            "/Users/me/Applications/Tool.app/Contents/MacOS/Tool",
        ] {
            assert!(is_system_path(Path::new(path), home), "missed {path}");
        }
        for path in [
            "/opt/homebrew/bin/node",
            "/usr/bin/ssh",
            "/usr/local/bin/some-server",
            "/Users/me/.cargo/bin/tool",
            "/Users/someone-else/Applications/Tool.app/Contents/MacOS/Tool",
        ] {
            assert!(
                !is_system_path(Path::new(path), home),
                "false positive on {path}"
            );
        }
    }

    const DAY: Duration = Duration::from_secs(86_400);

    fn listener(addr: Ipv4Addr) -> Listener {
        Listener {
            port: 3000,
            addr: IpAddr::V4(addr),
        }
    }

    #[test]
    fn flags_deleted_binaries_exposure_and_age() {
        let exposed = [listener(Ipv4Addr::UNSPECIFIED)];
        assert_eq!(
            flags(Category::DevServer, &exposed, true, false, DAY * 2, DAY),
            [Flag::BinaryDeleted, Flag::OpenToNetwork, Flag::Old]
        );

        let private = [listener(Ipv4Addr::LOCALHOST)];
        assert!(flags(Category::DevServer, &private, false, false, DAY / 2, DAY).is_empty());
        assert_eq!(
            flags(Category::Leftover, &[], false, false, DAY * 2, DAY),
            [Flag::Old]
        );
    }

    #[test]
    fn age_is_ignored_where_long_uptime_is_normal() {
        let private = [listener(Ipv4Addr::LOCALHOST)];
        // A database kept alive by launchd.
        assert!(flags(Category::DevServer, &private, false, true, DAY * 30, DAY).is_empty());
        // A tool that is meant to run in the background.
        assert!(flags(Category::Tool, &private, false, false, DAY * 30, DAY).is_empty());
        // Tools are still flagged for the things that matter.
        assert_eq!(
            flags(
                Category::Tool,
                &[listener(Ipv4Addr::UNSPECIFIED)],
                true,
                false,
                DAY,
                DAY
            ),
            [Flag::BinaryDeleted, Flag::OpenToNetwork]
        );
        // The system section is never flagged.
        assert!(
            flags(
                Category::System,
                &[listener(Ipv4Addr::UNSPECIFIED)],
                true,
                false,
                DAY * 9,
                DAY
            )
            .is_empty()
        );
    }
}
