//! Self-hosted price monitor: checks products periodically, keeps their price
//! history and sends a push notification when something changes.

pub mod api;
pub mod config;
pub mod db;
pub mod fetch;
pub mod monitor;
pub mod notify;
