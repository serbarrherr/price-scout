//! Parser tests on hand-written pages that mirror each store's markup.

use price_scout_core::{ParseError, Price, Product, Store, parse_product};

fn product(title: &str, cents: Option<u64>) -> Result<Product, ParseError> {
    Ok(Product {
        title: title.to_owned(),
        price: cents.map(Price::from_cents),
    })
}

fn json_ld(data: &str) -> String {
    format!(r#"<html><script type="application/ld+json">{data}</script></html>"#)
}

const RELATED: &str = r#"<div id="related"><span class="a-price priceToPay">
    <span class="a-offscreen">3,50 €</span></span></div>"#;

#[test]
fn amazon_reads_the_price_to_pay_and_ignores_the_rest() {
    let html = format!(
        r#"{RELATED}<span id="productTitle">  Pilas
            AA </span>
        <div id="corePriceDisplay_desktop_feature_div">
          <span class="a-price a-text-price"><span class="a-offscreen">1.499,00 €</span></span>
          <span class="a-price priceToPay"><span class="a-offscreen"> </span>
            <span aria-hidden="true"><span class="a-price-whole">1.299<span
              class="a-price-decimal">,</span></span><span class="a-price-fraction">95</span></span>
          </span>
          <span class="a-price"><span class="a-offscreen">1,47 €</span></span>
        </div>"#
    );
    assert_eq!(
        parse_product(Store::Amazon, &html),
        product("Pilas AA", Some(129_995))
    );
}

#[test]
fn amazon_out_of_stock_does_not_borrow_a_related_price() {
    let html =
        format!(r#"<span id="productTitle">Pilas</span><div id="outOfStock"></div>{RELATED}"#);
    assert_eq!(parse_product(Store::Amazon, &html), product("Pilas", None));
}

#[test]
fn amazon_reports_why_a_page_is_unusable() {
    for (html, error) in [
        (
            r#"<form action="/errors/validateCaptcha"></form>"#,
            ParseError::Blocked,
        ),
        ("<html></html>", ParseError::ProductNotFound),
        (
            r#"<span id="productTitle">Pilas</span>"#,
            ParseError::PriceNotFound,
        ),
    ] {
        assert_eq!(parse_product(Store::Amazon, html), Err(error));
    }
}

#[test]
fn json_ld_accepts_the_shapes_used_by_stores() {
    for data in [
        r#"{"@type":"Product","name":"PC","offers":{"priceCurrency":"EUR","price":1198.9}}"#,
        r#"{"@type":["Product"],"name":"PC","offers":[{"priceCurrency":"EUR","price":"1198.90"}]}"#,
        r#"{"@graph":[{"@type":"WebPage"},{"@type":"Product","name":"PC",
            "offers":{"priceCurrency":"EUR","price":"1198.90"}}]}"#,
        r#"{"@type":"BuyAction","object":{"@type":"Product","name":"PC",
            "offers":{"priceCurrency":"EUR","price":1198.9}}}"#,
    ] {
        assert_eq!(
            parse_product(Store::Neobyte, &json_ld(data)),
            product("PC", Some(119_890)),
            "{data}"
        );
    }
}

#[test]
fn json_ld_skips_broken_blocks() {
    let html = json_ld("{oops")
        + &json_ld(r#"{"@type":"Product","name":"PC","offers":{"priceCurrency":"EUR","price":5}}"#);
    assert_eq!(parse_product(Store::Ldlc, &html), product("PC", Some(500)));
}

#[test]
fn json_ld_reports_sold_out_products_without_price() {
    let html = json_ld(
        r#"{"@type":"Product","name":"PC","offers":{"priceCurrency":"EUR","price":5,
            "availability":"https://schema.org/OutOfStock"}}"#,
    );
    assert_eq!(parse_product(Store::MediaMarkt, &html), product("PC", None));
}

#[test]
fn json_ld_rejects_other_currencies_and_missing_data() {
    for (data, error) in [
        (
            r#"{"@type":"Product","name":"PC","offers":{"priceCurrency":"GBP","price":5}}"#,
            ParseError::UnsupportedCurrency("GBP".to_owned()),
        ),
        (
            r#"{"@type":"Product","name":"PC"}"#,
            ParseError::PriceNotFound,
        ),
        (
            r#"{"@type":"ItemList","itemListElement":[{"@type":"Product","name":"Otro"}]}"#,
            ParseError::ProductNotFound,
        ),
    ] {
        assert_eq!(parse_product(Store::Ldlc, &json_ld(data)), Err(error));
    }
}

#[test]
fn titles_cannot_carry_hidden_or_endless_text() {
    let page = |title: &str| {
        json_ld(&format!(
            r#"{{"@type":"Product","name":"{title}","offers":{{"priceCurrency":"EUR","price":5}}}}"#
        ))
    };
    assert_eq!(
        parse_product(Store::Ldlc, &page(r"PC\u202e\u0000\n<b>1</b>\u200b")),
        product("PC <b>1</b>", Some(500))
    );
    let long = parse_product(Store::Ldlc, &page(&"a".repeat(100_000))).unwrap();
    assert_eq!(long.title.len(), 300);
    assert_eq!(
        parse_product(Store::Ldlc, &page(r"\u202e")),
        Err(ParseError::ProductNotFound)
    );
}

#[test]
fn hostile_pages_do_not_crash_the_parser() {
    let nested_json = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    for html in [
        "<div>".repeat(5_000),
        "<b class='priceToPay'>".repeat(50_000),
        json_ld(&nested_json),
        "<".repeat(1_000_000),
        "\0\u{fffd}<script type=\"application/ld+json\">".to_owned(),
    ] {
        for store in [Store::Amazon, Store::Ldlc] {
            assert_eq!(
                parse_product(store, &html),
                Err(ParseError::ProductNotFound)
            );
        }
    }
}
