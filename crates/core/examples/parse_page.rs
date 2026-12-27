//! Runs the parser on a saved page, to check it against real store markup:
//! `cargo run --example parse_page -- <product-url> <page.html>`

use std::{env, error::Error, fs};

use price_scout_core::{ProductUrl, parse_product};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let [url, path] = args.as_slice() else {
        return Err("usage: parse_page <product-url> <page.html>".into());
    };
    let url = ProductUrl::parse(url)?;
    let product = parse_product(url.store(), &fs::read_to_string(path)?)?;
    let price = product
        .price
        .map_or("out of stock".to_owned(), |price| price.to_string());
    println!("{}: {} | {price}", url.store(), product.title);
    Ok(())
}
