//! `citrustool-tui` as a library: the app state machine, its screens and the terminal loop. The
//! binary only parses its arguments; tests drive [`app::App`] headless.

pub mod app;
pub mod browser;
pub mod dialog;
pub mod files;
pub mod palette;
pub mod report;
pub mod terminal;
pub mod text;
pub mod texture;
pub mod worker;
