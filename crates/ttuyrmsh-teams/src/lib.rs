//! ttuyrmsh-teams: an unofficial client for the internal APIs Microsoft
//! Teams' own web client speaks. Nothing here is documented by Microsoft;
//! the shapes come from watching Teams web and are described in
//! `docs/api/openapi.yaml`.
//!
//! - **Login**: [`browser`] drives a real browser through Azure AD,
//!   [`auth`] exchanges the token for a skypetoken, [`session`] keeps it.
//! - **Chat service** (`{region}.ng.msg.teams.microsoft.com`): [`chatsvc`]
//!   (conversations, messages, sending, edits, reactions, saved,
//!   reminders), [`scheduled`] (scheduled send), [`sync`] (what changed
//!   since a cursor), [`calls`] (call history).
//! - **Push**: [`trouter`], Teams' WebSocket of live events.
//! - **Teams' own services and Graph**: [`teams`] (folders, sections,
//!   settings), [`profiles`] (people, presence), [`calendar`],
//!   [`search`] (Substrate), [`media`] and [`upload`] (images),
//!   [`share`] (files through OneDrive).
//! - **Message format**: [`html`] (Teams' HTML both ways), [`activity`]
//!   (cards, files, system events), [`reactions`], [`palette`].
//!
//! It keeps nothing itself: a [`chatsvc::Store`] (ttuyrmsh-core's cache)
//! receives what the service sends.

pub mod activity;
pub mod auth;
pub mod browser;
pub mod calendar;
pub mod calls;
pub mod chatsvc;
pub mod emoji;
mod emoji_ids;
pub mod code;
pub mod feed;
pub mod group_picture;
pub mod html;
pub mod links;
pub mod media;
pub mod palette;
pub mod photos;
pub mod polls;
pub mod profiles;
pub mod reactions;
pub mod scheduled;
pub mod search;
pub mod session;
pub mod share;
pub mod sync;
pub mod teams;
pub mod trouter;
pub mod upload;

/// Re-exported so front-ends use the same HTTP client type.
pub use reqwest;
