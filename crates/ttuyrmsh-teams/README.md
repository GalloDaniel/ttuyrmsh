# ttuyrmsh-teams

An unofficial Rust client for the internal APIs Microsoft Teams' own web
client speaks: login (Azure AD through a real browser, then Teams'
skypetoken), the chat service (chats, messages, sending, edits, reactions,
forwards, pins, saved messages, reminders, scheduled send), the Trouter push
socket, presence, chat list sections, people, images, files through
OneDrive, calendar and message search; and Teams' message HTML both ways.

It keeps nothing itself: give a `ChatClient` a `chatsvc::Store` and every
message and conversation fetched is written there raw (ttuyrmsh-core's
SQLite cache is one).

```rust
use ttuyrmsh_teams::{chatsvc::{http_client, ChatClient}, session::Session};

let http = http_client();
let mut session = Session::load()?;          // after `ttuyrmsh login`
session.ensure_fresh(&http).await?;
let client = ChatClient::new(http, &session);
for c in client.conversations().await?.iter().take(5) {
    println!("{}", c.id);
}
client.send_html("48:notes", "<p>hello from Rust</p>", &session.display_name,
                 &ttuyrmsh_teams::chatsvc::new_client_message_id()).await?;
```

What each endpoint takes and returns is in
[`docs/api/openapi.yaml`](../../docs/api/openapi.yaml). None of it is
documented by Microsoft, and it can change any day.
