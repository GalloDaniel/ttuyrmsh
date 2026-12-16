//! ttuyrmsh-tui: Teams in a terminal (ratatui), what `ttuyrmsh` runs with
//! no command. The binary itself is ttuyrmsh-cli.

mod ai;
mod bubbles;
mod composer;
mod diff;
mod picker;
mod tui;
pub mod util;

pub use tui::run;
