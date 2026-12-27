mod amazon;
mod json_ld;

use scraper::{ElementRef, Html, Selector};
use serde::Serialize;
use thiserror::Error;

use crate::{Price, PriceError, Store};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Product {
    pub title: String,
    /// `None` when the store lists the product but has no offer for it.
    pub price: Option<Price>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ParseError {
    #[error("the store asked for human verification")]
    Blocked,
    #[error("no product found in the page")]
    ProductNotFound,
    #[error("product found, but its price could not be located")]
    PriceNotFound,
    #[error("unsupported currency: {0}")]
    UnsupportedCurrency(String),
    #[error(transparent)]
    InvalidPrice(#[from] PriceError),
}

/// Extracts the product shown in a store page.
pub fn parse_product(store: Store, html: &str) -> Result<Product, ParseError> {
    let page = Html::parse_document(html);
    match store {
        Store::Amazon => amazon::parse(&page),
        Store::Ldlc | Store::MediaMarkt | Store::Neobyte => json_ld::parse(&page),
    }
}

fn selector(css: &str) -> Selector {
    Selector::parse(css).expect("selectors are constant and valid")
}

fn text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}
