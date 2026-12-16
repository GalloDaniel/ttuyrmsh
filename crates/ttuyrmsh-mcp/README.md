# ttuyrmsh-mcp

Microsoft Teams as MCP tools: what `ttuyrmsh mcp` serves over stdio to
Claude Code or any MCP client. `list_chats`, `read_chat`,
`search_messages` (the local cache, or Teams' own search), `send_message`,
`react`, `summarize_chat`, `save_draft` (a reply you approve in the app),
`download_file`, `agenda`, `whoami`.

```sh
claude mcp add ttuyrmsh -- ttuyrmsh mcp
```

Latency and tokens per tool are in [bench/README.md](../../bench/README.md).
