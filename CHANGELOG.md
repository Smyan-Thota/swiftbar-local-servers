# Changelog

## 0.1.0

First release.

- `list` shows dev servers, orphaned leftovers and other TCP listeners, with the project folder,
  age and what started each one. `--json` for scripts, `--all` to include apps and macOS.
- `menu` renders the same data as a SwiftBar menu with Stop, Force stop, Show folder and Open in
  browser actions.
- `stop` ends a process and its descendants, optionally verifying the start time so a reused pid
  is never signalled.
- `install` and `uninstall` manage the SwiftBar plugin.
- Flags for listeners open to the network, processes running from a deleted binary, and dev
  servers or leftovers older than a threshold.
