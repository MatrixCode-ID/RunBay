//! The `data/` folder: settings, window state, groups, apps, and run history.

pub mod action_tree;
pub mod atomic;
mod group_tree;
pub mod history;
pub mod ids;
pub mod model;
pub mod pipeline;
pub mod profiles;
pub mod store;

pub use action_tree::{ActionPosition, ActionTree, EntryKey, Visibility};
pub use history::{History, RunRecord, RunStatus, Source};
pub use model::*;
pub use pipeline::{ParallelGroup, Stage, Step, StepRecord};
pub use store::{LoadedApp, Store};
