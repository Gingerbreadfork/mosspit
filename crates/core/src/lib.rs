//! Mosspit's core: backend adapters, run state, cost and storage. It has no UI or Tauri code.

pub mod adapters;
pub mod attachment;
pub mod backend;
pub mod cost;
pub mod engine;
pub mod event;
pub mod handover;
pub mod identity;
pub mod ids;
pub mod interview;
pub mod keys;
pub mod log;
pub mod mention;
pub mod notify;
pub mod pass;
pub mod reveal;
pub mod run_state;
pub mod schedule;
pub mod situation;
pub mod store;
pub mod thread;
pub mod view;

#[cfg(any(test, feature = "testkit"))]
pub mod testkit;
