# ttuyrmsh-cli

The `ttuyrmsh` binary, the one program the terminal, scripts, agents and
the desktop app all call:

```sh
ttuyrmsh login                 # once, in the browser
ttuyrmsh                       # the terminal app (ttuyrmsh-tui)
ttuyrmsh mcp                   # the MCP server (ttuyrmsh-mcp)
ttuyrmsh send me "hi"          # commands for scripts: send, read, search, chats…
ttuyrmsh --help
```

Build it with `cargo build --release -p ttuyrmsh-cli`.
