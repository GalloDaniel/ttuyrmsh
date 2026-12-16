# ttuyrmsh-tui

Teams in a terminal (ratatui): what `ttuyrmsh` runs with no command. Chat
list with sections, rich-text composer, reactions, replies, edits,
attachments, image previews, the agenda, search, saved messages,
reminders and Claude's help, in ~33 MB.

A library with one entry point, `run`; the binary is
[`ttuyrmsh-cli`](../ttuyrmsh-cli). Rendering is checked against a
snapshot (`tests/preview.txt`) and against your own cache:

```sh
cargo test --profile fast -p ttuyrmsh-tui -- --ignored renders_the_cache
```
