//! ttuyrmsh-core: what every ttuyrmsh front-end shares on top of the
//! Teams client ([`ttuyrmsh_teams`]): the local cache, the rich-text
//! draft, history backfill, the Shared tab, due dates, notifications and
//! the Claude helpers.
//!
//! The Teams client's modules are re-exported here, so a front-end needs
//! only this crate: `ttuyrmsh_core::chatsvc` is `ttuyrmsh_teams::chatsvc`.

pub mod ai;
pub mod backfill;
pub mod cache;
pub mod draft;
pub mod due;
pub mod notify;
pub mod shared;
pub mod system;
pub mod tomd;

pub use ttuyrmsh_teams::{
    activity, auth, browser, calendar, calls, chatsvc, code, emoji, feed, group_picture, html, links, media, palette, photos, polls, profiles, reactions, reqwest,
    scheduled, search, session, share, sync, teams, trouter, upload,
};
