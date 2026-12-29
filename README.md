# changmoon (창문)

macOS window·workspace manager in Rust: focused-window borders and app-group workspaces, configured from a native GUI.

- `changmoond` — lightweight background daemon (AppKit via `objc2`, no UI framework)
- `changmoon-settings` — on-demand settings app built with GPUI Kit
- `~/.config/changmoon/config.toml` — the only contract between them; hand-editable

Status: M0 — menu bar daemon, config schema/validation, app bundling. See [docs/design.md](docs/design.md).

## Build

```sh
scripts/create-dev-cert.sh      # once: self-signed `changmoon-dev` identity in a dedicated keychain
scripts/bundle.sh --install     # release build → dist/Changmoon.app → ~/Applications, then launch
scripts/measure-idle.sh         # idle RSS / footprint of the running daemon
```

CLI: `changmoon config path | check | init [--from-flashspace]`. Daemon log: `~/Library/Logs/changmoon/changmoond.log` (`CHANGMOON_LOG=debug` for more).

## License

MIT
