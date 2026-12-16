# ttuyrmsh-core

What ttuyrmsh's front-ends share on top of the Teams client
([`ttuyrmsh-teams`](../ttuyrmsh-teams), re-exported here):

- `cache`: SQLite with the raw JSON Teams sent, deflate-compressed with a
  preset dictionary; edits kept as versions; full-text search; the
  "chain" that says how far back a chat is known without holes.
- `draft`: the rich-text message being written, and its HTML both ways.
- `backfill`: every chat's history into the cache, at a human pace.
- `shared`, `due`, `notify`: the Shared tab, due dates on saved
  messages, desktop notifications.
- `ai`, `tomd`: Claude helpers (summaries, rewrites, frames) and
  Teams' HTML as Markdown.

`cargo run -p ttuyrmsh-core --example demo -- /tmp/demo` makes a
made-up ttuyrmsh home (Ana, Bia and Caio) for screenshots and demos.
