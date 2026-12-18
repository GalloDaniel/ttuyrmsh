# What does what

Teams next to ttuyrmsh's three faces: the **TUI** (`ttuyrmsh`, a terminal
app), the **GUI** (`ttuyrmsh-gui`, a light desktop window) and the **MCP**
server (`ttuyrmsh mcp`, Teams for Claude Code and other agents). The CLI
(`ttuyrmsh send`, `read`, `search`…) sits with the MCP: scripts and agents.

✅ does it · ◐ partly (see the note) · — not there · 🌐 hands over to Teams web

## Chats

|                                                 | Teams | TUI | GUI | MCP / CLI |
|-------------------------------------------------|:-----:|:---:|:---:|:---------:|
| 1:1, group and meeting chats                    | ✅ | ✅ | ✅ | ✅ |
| Notes (chat with yourself)                      | ✅ | ✅ | ✅ | ✅ |
| Live: new messages, edits, reactions, typing    | ✅ | ✅ | ✅ | ◐ `watch` |
| Unread, read receipts ("Seen")                  | ✅ | ✅ | ✅ | — |
| Sections (Favorites, your own), move chats      | ✅ | ✅ | ✅ | — |
| Reorder a section's chats (custom order)        | ✅ | ◐ shows it | ✅ drag by the dots | — |
| New section                                     | ✅ | ✅ | ✅ | — |
| Section menu: unread only, sort, rename, remove | ✅ | ◐ shows it | ✅ | — |
| Unread / Chats / Meetings filters               | ✅ | ✅ | ✅ | ◐ `list_chats` query |
| Mute, hide, mark unread                         | ✅ | ✅ | ✅ | — |
| Nicknames and #tags for chats                   | — | ✅ | ✅ | — |
| Icons for sections and groups                   | ✅ emoji, picture | — | ✅ only here | — |
| New chat, group with a name                     | ✅ | ✅ | ✅ | — |
| Members: add, remove, rename, leave             | ✅ | ✅ | ✅ | — |
| Group picture: Teams' pictures, emoji, upload   | ✅ | — | ✅ | — |
| Shared tab (files and links of a chat)          | ✅ | ✅ | ✅ | — |
| Long history, offline, from the disk            | ◐ | ✅ | ✅ | ✅ |
| History backfill for local search               | — | ✅ | ✅ | ✅ `backfill` |

## Messages

|                                                 | Teams | TUI | GUI | MCP / CLI |
|-------------------------------------------------|:-----:|:---:|:---:|:---------:|
| Rich text: bold, lists, code, quotes, tables, colors | ✅ | ✅ | ✅ | ✅ Markdown |
| Mentions (kept while you trim them, and on edit) | ✅ | ✅ | ✅ | — |
| Emoji, as Teams' own                            | ✅ | ✅ | ✅ | ✅ |
| Reply (quote)                                   | ✅ | ✅ | ✅ | ✅ |
| Edit, delete, edit history                      | ◐ no history | ✅ | ✅ | ✅ edit, delete |
| Reactions (every Teams emoji), who reacted      | ✅ | ✅ | ✅ | ✅ `react` |
| Forward (with comment, several at once)         | ✅ | ✅ | ✅ | — |
| Pin for everyone                                | ✅ | ✅ | ✅ | — |
| Save, with a due date                           | ◐ no due date | ✅ | ✅ | ◐ `saved` |
| Remind me (Teams' reminders)                    | ✅ | ✅ | ✅ | — |
| Scheduled send                                  | ✅ | ✅ | ✅ | ✅ `send --at` |
| Drafts per chat, kept across restarts           | ✅ | ✅ | ✅ | ✅ `save_draft` |
| Images: see, paste, send                        | ✅ | ◐ previews in kitty, WezTerm, foot… | ✅ | ◐ `send --file` |
| Files: send (OneDrive, as Teams), download, open | ✅ | ✅ | ✅ | ✅ `send --file`, `download_file` |
| Cards, Loop components, polls                   | ✅ | ◐ shown as text and a link | ◐ polls and forms (`Action.Execute`) answered, inputs checked as Teams; the rest as text and a link | ◐ |
| Make a poll (Polls, from Microsoft Forms)       | ✅ | — | ✅ group chats, our own dialog | — |
| Urgent / important                              | ✅ | ◐ shown | ◐ shown | — |
| Copy a message's link                           | ✅ | ✅ | ✅ | — |

## Finding things

|                                                 | Teams | TUI | GUI | MCP / CLI |
|-------------------------------------------------|:-----:|:---:|:---:|:---------:|
| Search as you type, offline (accents ignored)   | — | ✅ | ✅ | ✅ |
| Teams' own server search                        | ✅ | ✅ | ✅ | ✅ `server: true` |
| A result opens its chat at the message          | ✅ | ✅ | ✅ | — |
| Go to a chat by name                            | ✅ | ✅ | ✅ | ✅ |

## People, calendar, calls

|                                                 | Teams | TUI | GUI | MCP / CLI |
|-------------------------------------------------|:-----:|:---:|:---:|:---------:|
| Presence, profile card                          | ✅ | ✅ | ✅ | ◐ `presence` (counts only) |
| Your status and status message                  | ✅ | ✅ | ✅ | — |
| Agenda, the meeting on now, Join                | ✅ | ✅ | ✅ | ✅ `agenda` |
| "Meeting started" bar, Join                     | ✅ | — | ✅ | — |
| Answer invitations, new Teams meeting           | ✅ | ✅ | ✅ | — |
| Call history                                    | ✅ | ✅ | ✅ | — |
| Calls and meetings (audio, video, screen)       | ✅ | 🌐 | 🌐 | 🌐 |
| Desktop notifications (messages, calls, meetings) | ✅ | ✅ | ✅ | — |
| Activity (the bell: mentions, reactions, replies, invitations) | ✅ | — | ◐ read here, not marked read in Teams | — |

## Claude

|                                                 | Teams | TUI | GUI | MCP / CLI |
|-------------------------------------------------|:-----:|:---:|:---:|:---------:|
| Summary of a chat (80 messages, 24 h, 7 days)   | ◐ Copilot, paid | ✅ | ✅ | ✅ `summarize_chat` |
| Rewrite what you typed                          | ◐ Copilot, paid | ✅ | ✅ | — |
| Ask Claude about some messages (a "frame"), only you see it | — | ✅ | ✅ | — |
| … with a full Claude Code session in your repo  | — | ✅ | ✅ | — |
| Claude proposes a reply; you send it            | — | ✅ | ✅ | ✅ `save_draft` |
| Teams as tools for any agent                    | — | — | — | ✅ |

## Not here, on purpose

|                                                 | Teams | TUI | GUI | MCP / CLI |
|-------------------------------------------------|:-----:|:---:|:---:|:---------:|
| Teams and channels                              | ✅ | — | — | — |
| Several accounts at once                        | ◐ | — | — | — |
| Apps, tabs, Planner, Whiteboard…                | ✅ | — | — | — |

## Comfort

|                                                 | Teams | TUI | GUI | MCP / CLI |
|-------------------------------------------------|:-----:|:---:|:---:|:---------:|
| English, Portuguese, Spanish                    | ✅ | ◐ English | ✅ | English |
| Light and dark themes                           | ✅ | your terminal's | ✅ | — |
| Keyboard first                                  | ◐ | ✅ | ✅ | — |
| Mouse                                           | ✅ | ✅ | ✅ | — |
| Over SSH                                        | — | ✅ | — | ✅ |
| Runs on Linux                                   | ◐ web only | ✅ | ✅ | ✅ |

And what it costs to have it open all day is in the
[benchmarks](../bench/README.md).
