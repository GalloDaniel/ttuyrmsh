# ttuyrmsh-gui

The desktop app: a Teams-like window in the system webview (Tauri 2;
WebKitGTK on Linux), ~220 MB where Teams takes a gigabyte. The page is
plain HTML/CSS/JS in `ui/`; Rust commands in `src/` read the shared cache
and talk to Teams through `ttuyrmsh-core`.

Needs WebKitGTK's headers (see [CONTRIBUTING.md](../../CONTRIBUTING.md)),
so it is built only on request:

```sh
cargo build --release -p ttuyrmsh-gui
```
