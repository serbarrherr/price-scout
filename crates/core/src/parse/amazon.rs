use scraper::Html;

use super::{ParseError, Product, selector, text};
use crate::Price;

/// Main price block. Amazon also shows per-unit, struck-through, subscription
/// and related-product prices, so the search never leaves this element.
const PRICE_BLOCK: &str = "#corePriceDisplay_desktop_feature_div";

pub(super) fn parse(page: &Html) -> Result<Product, ParseError> {
    let first = |css: &str| page.select(&selector(css)).next();

    if first("form[action*='validateCaptcha']").is_some() {
        return Err(ParseError::Blocked);
    }
    let title = first("#productTitle")
        .map(text)
        .filter(|title| !title.is_empty())
        .ok_or(ParseError::ProductNotFound)?;

    // Two simple searches, as a nested selector is slow on deeply nested pages.
    let price_to_pay =
        first(PRICE_BLOCK).and_then(|block| block.select(&selector(".priceToPay")).next());
    let price = match price_to_pay {
        Some(element) => {
            let part = |css: &str| element.select(&selector(css)).next().map(text);
            // The whole part carries its own decimal separator: "11,".
            let amount = match (part(".a-price-whole"), part(".a-price-fraction")) {
                (Some(whole), Some(fraction)) => whole + &fraction,
                _ => part(".a-offscreen").ok_or(ParseError::PriceNotFound)?,
            };
            Some(Price::parse_display(&amount)?)
        }
        None if first("#outOfStock").is_some() => None,
        None => return Err(ParseError::PriceNotFound),
    };
    Ok(Product { title, price })
}
