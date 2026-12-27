//! Domain logic for Price Scout: exact prices, supported stores and page parsing.
//!
//! This crate performs no I/O. Callers download a page and hand over its HTML,
//! which keeps every parser testable offline.

mod parse;
mod price;
mod store;

pub use parse::{ParseError, Product, parse_product};
pub use price::{Price, PriceError};
pub use store::{ProductUrl, Store, UrlError};
