//! ttuyrmsh-core: the UI-agnostic part of ttuyrmsh (auth, chat service, models).

pub mod activity;
pub mod ai;
pub mod auth;
pub mod backfill;
pub mod browser;
pub mod cache;
pub mod calendar;
pub mod calls;
pub mod chatsvc;
pub mod draft;
mod emoji_ids;
pub mod due;
pub mod html;
pub mod media;
pub mod notify;
pub mod profiles;
pub mod reactions;
pub mod scheduled;
pub mod search;
pub mod session;
pub mod share;
pub mod shared;
pub mod sync;
pub mod tomd;
pub mod trouter;
pub mod teams;
pub mod upload;

/// Re-exported so front-ends use the same HTTP client type.
pub use reqwest;
