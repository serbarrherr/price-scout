//! Self-hosted price monitor: checks products periodically, keeps their price
//! history and tells the app when something changes.

pub mod api;
pub mod auth;
pub mod config;
pub mod db;
pub mod fetch;
pub mod monitor;
pub mod notification;
