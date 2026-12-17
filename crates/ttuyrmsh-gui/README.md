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

## Launcher and icon

GNOME on Wayland shows a window's icon only from a desktop entry named after
the app (`ttuyrmsh-gui`); without one the dock shows a gear. To install the
entry and the icon (`icons/icon.svg`) for your user, from this folder
(`crates/ttuyrmsh-gui`):

```sh
mkdir -p ~/.local/share/applications
install -Dm644 icons/icon.svg ~/.local/share/icons/hicolor/scalable/apps/ttuyrmsh-gui.svg
sed "s|^Exec=.*|Exec=$(realpath ../../target/release/ttuyrmsh-gui)|" ttuyrmsh-gui.desktop \
  > ~/.local/share/applications/ttuyrmsh-gui.desktop
```

The entry opens the build at that path, so a new build needs no new install.
While developing, use `target/fast` in place of `target/release`. If GNOME
still shows the gear, log out and in.

`icons/icon.png` is rendered from the SVG:
`magick -background none -density 384 icons/icon.svg -resize 256x256 -depth 8 -strip PNG32:icons/icon.png`.
Windows' is made from it:
`magick icons/icon.png -define icon:auto-resize=256,128,64,48,32,16 icons/icon.ico`
