# Contributing

Thanks for wanting to make Teams hurt less. A few things to know first.

## Build

```sh
# Rust stable; Chrome or Chromium for the login
cargo build --profile fast                 # the TUI, CLI and MCP: target/fast/ttuyrmsh
cargo build --profile fast -p ttuyrmsh-gui # the desktop app (needs WebKitGTK, below)
cargo test  --profile fast --workspace
```

`fast` is release without LTO, in parallel and incremental: optimized
enough that the TUI and the long tests stay quick, built in seconds.
`--release` is for what you ship and measure.

The GUI needs WebKitGTK and its friends. On Debian or Ubuntu:

```sh
sudo apt install libwebkit2gtk-4.1-dev libxdo-dev libayatana-appindicator3-dev librsvg2-dev
```

## Where things go

Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). In short:

- a request to Teams → `crates/ttuyrmsh-teams` (and a line in
  [`docs/api/openapi.yaml`](docs/api/openapi.yaml) if it is new);
- something both apps need → `crates/ttuyrmsh-core`;
- drawing → `crates/ttuyrmsh-tui` (terminal) or `crates/ttuyrmsh-gui`;
- a tool for agents → `crates/ttuyrmsh-mcp`; a command for scripts →
  `crates/ttuyrmsh-cli` (the `ttuyrmsh` binary itself).

**The two apps move together.** A feature in one is planned for the other;
when only one can have it (a terminal can't show a dropdown, a window
can't run over SSH), say so in the PR.

## The rules that matter

1. **Memory is the feature.** Measure before and after
   (`ttuyrmsh --stats`, [`bench/`](bench/)). A change that costs RAM says
   why it is worth it. Data lives on disk; memory holds what is on screen.
2. **Behave like Teams.** Same requests, same bodies, same pace. Don't
   batch what Teams doesn't, don't poll faster than it does: the account
   on the other end is a real person's work account. Background work (the
   backfill) goes at a human pace on purpose.
3. **No real data in the repository.** Not in tests, fixtures, logs,
   screenshots, commit messages or issues: no message text, names, e-mail
   addresses, chat or message ids from a real tenant. Fixtures use Ana,
   Bia and Caio. Raw HAR captures never leave your machine. Tools that
   look at real data (`ttuyrmsh inventory`, `bench/*.py`) print counts and
   shapes only.
4. **Try writes on yourself.** While developing, anything other people
   could see (sending, reacting, renaming, a status) goes to your own
   Notes chat (`48:notes`, `ttuyrmsh send me …`) and nowhere else.
5. **The message format is Teams'.** What we send must look in Teams
   exactly as if Teams sent it (emoji as Teams' own, mentions, quotes,
   files). When in doubt, compare with what Teams web sends.

## Tests

```sh
cargo test --profile fast --workspace
```

Three checks run over your own cache, so only you can run them, and they
print shapes, never text. Run the one that matches what you touched:

| touched | run |
|---|---|
| `bubbles.rs` (terminal rendering) | `cargo test --profile fast -p ttuyrmsh-tui -- --ignored renders_the_cache` |
| `tomd.rs`, `from_markdown` | `cargo test --profile fast -p ttuyrmsh-tui -- --ignored markdown_round_trip --nocapture` |
| `draft.rs` | `cargo test --profile fast -p ttuyrmsh-core -- --ignored draft_round_trip --nocapture` |

For the GUI, `python3 -I bench/shot.py --out /tmp/x.png [--scene …]`
renders the page in a headless Chrome with made-up chats: a screenshot
without a window and without real data. `bench/gui.py` runs the real app
on an offscreen display.

## Finding out how Teams does something

Open Teams web, DevTools, Network, do the thing, read the request. Write
down the shape (in the code's doc comment and in the OpenAPI file), never
the values. `ttuyrmsh inventory` counts message types and fields across
your recent chats without showing any of them.

## Commits and pull requests

- One topic per commit; the message says what changed for the user and
  why, in plain English.
- Match the style around you (it is not rustfmt's: lines run long where
  that reads better); no new warnings.
- New user-facing strings in the GUI go through `t()` and get their
  Portuguese and Spanish lines in `ui/i18n-pt.js` and `ui/i18n-es.js`.
- Screenshots in a PR: from `bench/shot.py` or with made-up data only.

## Security

Found something that leaks a token or someone's messages? Don't open an
issue: write to the maintainer (the e-mail in `Cargo.toml`) first.
