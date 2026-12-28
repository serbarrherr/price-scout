mod amazon;
mod json_ld;

use std::time::{Duration, Instant};

use html5ever::{ParseOpts, driver, tendril::TendrilSink};
use scraper::{ElementRef, Html, HtmlTreeSink, Selector};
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
    #[error("the page takes too long to process")]
    TooComplex,
    #[error(transparent)]
    InvalidPrice(#[from] PriceError),
}

/// Longest title kept, in characters. Real ones are shorter.
const MAX_TITLE: usize = 300;
/// Real pages take well under a second. Crafted ones, such as those with tags
/// nested thousands of levels deep, could otherwise keep the parser busy for hours.
const TIME_LIMIT: Duration = Duration::from_secs(10);
const CHUNK_BYTES: usize = 4 * 1024;

/// Extracts the product shown in a store page.
pub fn parse_product(store: Store, html: &str) -> Result<Product, ParseError> {
    let page = parse_html(html, TIME_LIMIT)?;
    let mut product = match store {
        Store::Amazon => amazon::parse(&page),
        Store::Ldlc | Store::MediaMarkt | Store::Neobyte => json_ld::parse(&page),
    }?;
    product.title = clean_title(&product.title);
    if product.title.is_empty() {
        return Err(ParseError::ProductNotFound);
    }
    Ok(product)
}

/// Parses in chunks, giving up when the time runs out.
fn parse_html(html: &str, limit: Duration) -> Result<Html, ParseError> {
    let start = Instant::now();
    let sink = HtmlTreeSink::new(Html::new_document());
    let mut parser = driver::parse_document(sink, ParseOpts::default());
    let mut rest = html;
    while !rest.is_empty() {
        if start.elapsed() > limit {
            return Err(ParseError::TooComplex);
        }
        let (chunk, tail) = rest.split_at(rest.floor_char_boundary(CHUNK_BYTES));
        parser.process(chunk.into());
        rest = tail;
    }
    Ok(parser.finish())
}

/// Titles come from pages outside our control and end up in notifications. Drops
/// control characters and the invisible ones able to reorder or hide text.
fn clean_title(title: &str) -> String {
    let visible: String = title
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        })
        .take(MAX_TITLE)
        .collect();
    visible.trim().to_owned()
}

fn selector(css: &str) -> Selector {
    Selector::parse(css).expect("selectors are constant and valid")
}

fn text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gives_up_on_pages_crafted_to_be_slow() {
        let start = Instant::now();
        let nested = "<div>".repeat(1_000_000);
        let result = parse_html(&nested, Duration::from_millis(200));
        assert_eq!(result.err(), Some(ParseError::TooComplex));
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn chunks_do_not_break_the_text() {
        let text = "ñ€".repeat(CHUNK_BYTES);
        let page = parse_html(&format!("<h1>{text}</h1>"), TIME_LIMIT).unwrap();
        assert_eq!(page.root_element().text().collect::<String>(), text);
    }
}
