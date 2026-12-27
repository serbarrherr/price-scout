//! Reader for schema.org `Product` data, which stores embed for search engines.

use scraper::Html;
use serde_json::Value;

use super::{ParseError, Product, selector};
use crate::Price;

pub(super) fn parse(page: &Html) -> Result<Product, ParseError> {
    let product = page
        .select(&selector("script[type='application/ld+json']"))
        .filter_map(|script| serde_json::from_str(&script.text().collect::<String>()).ok())
        .find_map(|data: Value| find_product(&data).cloned())
        .ok_or(ParseError::ProductNotFound)?;

    let title = product["name"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or(ParseError::ProductNotFound)?
        .to_owned();

    let offer = match &product["offers"] {
        Value::Array(offers) => offers.first(),
        Value::Null => None,
        offer => Some(offer),
    }
    .ok_or(ParseError::PriceNotFound)?;

    let sold_out = offer["availability"].as_str().is_some_and(|value| {
        ["OutOfStock", "SoldOut", "Discontinued"]
            .iter()
            .any(|state| value.ends_with(state))
    });
    if sold_out {
        return Ok(Product { title, price: None });
    }

    match offer["priceCurrency"].as_str() {
        Some("EUR") => {}
        other => {
            return Err(ParseError::UnsupportedCurrency(
                other.unwrap_or("none").to_owned(),
            ));
        }
    }
    let amount = match &offer["price"] {
        Value::String(price) => price.clone(),
        Value::Number(price) => price.to_string(),
        _ => return Err(ParseError::PriceNotFound),
    };
    let price = Some(Price::parse_decimal(&amount)?);
    Ok(Product { title, price })
}

/// Looks for the page's product at the top level, in a list, in a `@graph` or as
/// the object of a `BuyAction` (MediaMarkt). Deeper products are ignored because
/// they are usually recommendations.
fn find_product(data: &Value) -> Option<&Value> {
    match data {
        Value::Array(items) => items.iter().find_map(find_product),
        Value::Object(_) if is_product(&data["@type"]) => Some(data),
        Value::Object(fields) if data["@type"] == "BuyAction" => {
            fields.get("object").and_then(find_product)
        }
        Value::Object(fields) => fields.get("@graph").and_then(find_product),
        _ => None,
    }
}

fn is_product(kind: &Value) -> bool {
    match kind {
        Value::String(kind) => kind == "Product",
        Value::Array(kinds) => kinds.iter().any(is_product),
        _ => false,
    }
}
