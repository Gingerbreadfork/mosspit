//! One adapter per kind of backend. Each turns its backend's protocol into the shared events.

pub mod acp;
pub mod claude;
pub mod codex;
pub mod hermes;
mod http;
pub mod local;
pub mod openai;

#[cfg(test)]
mod limit_tests;
#[cfg(test)]
mod time_tests;
#[cfg(test)]
mod turn_id_tests;
