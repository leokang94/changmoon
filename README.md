# changmoon (창문)

macOS window·workspace manager in Rust: focused-window borders and app-group workspaces, configured from a native GUI.

- `changmoond` — lightweight background daemon (AppKit via `objc2`, no UI framework)
- `changmoon-settings` — on-demand settings app built with GPUI Kit
- `~/.config/changmoon/config.toml` — the only contract between them; hand-editable

Status: M2 — focused-window border (SkyLight), workspaces with global hotkeys, directional focus, floating apps. Needs Accessibility permission to focus a specific window of a multi-window app. See [docs/design.md](docs/design.md).

## Build

```sh
scripts/create-dev-cert.sh      # once: self-signed `changmoon-dev` identity in a dedicated keychain
scripts/bundle.sh --install     # release build → dist/Changmoon.app → ~/Applications, then launch
scripts/measure-idle.sh         # idle RSS / footprint of the running daemon
```

CLI:

- `changmoon config path | check | init [--from-flashspace]`
- `changmoon workspace activate <name>`, `changmoon focus left|down|up|right|next|prev`, `changmoon floating toggle`, `changmoon status`, `changmoon ping` (talk to the daemon over `$TMPDIR/changmoon.sock`)

Daemon log: `~/Library/Logs/changmoon/changmoond.log` (`CHANGMOON_LOG=debug` for more).

## License

MIT
