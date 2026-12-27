use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Store {
    Amazon,
    Ldlc,
    MediaMarkt,
    Neobyte,
}

impl Store {
    /// Identifies the store a URL belongs to, rejecting anything that is not
    /// plain https on one of the known hosts. Redirect targets must pass this
    /// check before being followed.
    pub fn from_url(url: &Url) -> Result<Self, UrlError> {
        if url.scheme() != "https"
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(UrlError::Insecure);
        }
        url.host_str()
            .and_then(Self::from_host)
            .ok_or(UrlError::UnsupportedStore)
    }

    fn from_host(host: &str) -> Option<Self> {
        match host.strip_prefix("www.").unwrap_or(host) {
            "amazon.es" => Some(Self::Amazon),
            "ldlc.com" => Some(Self::Ldlc),
            "mediamarkt.es" => Some(Self::MediaMarkt),
            "neobyte.es" => Some(Self::Neobyte),
            _ => None,
        }
    }
}

impl fmt::Display for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Amazon => "Amazon",
            Self::Ldlc => "LDLC",
            Self::MediaMarkt => "MediaMarkt",
            Self::Neobyte => "Neobyte",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum UrlError {
    #[error("malformed URL")]
    Malformed,
    #[error("only plain https URLs are accepted")]
    Insecure,
    #[error("store not supported")]
    UnsupportedStore,
    #[error("URL does not point to a product")]
    NotAProduct,
}

/// A product URL that is safe to request.
///
/// The server fetches URLs typed by users from inside a home network, so only
/// exact hosts from a fixed list are accepted.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProductUrl {
    store: Store,
    url: Url,
}

impl ProductUrl {
    /// Validates a URL and drops tracking data, so that every link to the same
    /// product yields the same value.
    pub fn parse(input: &str) -> Result<Self, UrlError> {
        let mut url = Url::parse(input.trim()).map_err(|_| UrlError::Malformed)?;
        let store = Store::from_url(&url)?;

        if store == Store::Amazon {
            let path = format!("/dp/{}", asin(&url).ok_or(UrlError::NotAProduct)?);
            url.set_path(&path);
        } else if url.path() == "/" {
            return Err(UrlError::NotAProduct);
        }
        url.set_query(None);
        url.set_fragment(None);
        Ok(Self { store, url })
    }

    pub const fn store(&self) -> Store {
        self.store
    }

    pub const fn as_url(&self) -> &Url {
        &self.url
    }

    pub fn as_str(&self) -> &str {
        self.url.as_str()
    }
}

/// Finds Amazon's ten-character product identifier in `/dp/<id>` or `/gp/product/<id>`.
fn asin(url: &Url) -> Option<String> {
    let segments: Vec<&str> = url.path_segments()?.collect();
    let id = segments.iter().enumerate().find_map(|(i, segment)| {
        let is_marker =
            *segment == "dp" || (*segment == "product" && i > 0 && segments[i - 1] == "gp");
        is_marker.then(|| segments.get(i + 1)).flatten()
    })?;
    (id.len() == 10 && id.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then(|| id.to_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amazon_links_to_the_same_product_are_equal() {
        let expected = ProductUrl::parse("https://www.amazon.es/dp/B00CWNMV4G").unwrap();
        assert_eq!(expected.store(), Store::Amazon);
        for link in [
            "https://www.amazon.es/dp/B00CWNMV4G?tag=someone-21&psc=1",
            "https://www.amazon.es/Pilas-AA/dp/B00CWNMV4G/ref=sr_1_1#reviews",
            "https://www.amazon.es/gp/product/b00cwnmv4g",
        ] {
            assert_eq!(ProductUrl::parse(link).as_ref(), Ok(&expected), "{link}");
        }
    }

    #[test]
    fn recognises_every_store() {
        for (link, store) in [
            (
                "https://www.ldlc.com/es-es/ficha/PB00770955.html",
                Store::Ldlc,
            ),
            (
                "https://www.mediamarkt.es/es/product/_x-1.html",
                Store::MediaMarkt,
            ),
            ("https://neobyte.es/x-1.html", Store::Neobyte),
        ] {
            assert_eq!(ProductUrl::parse(link).unwrap().store(), store);
        }
    }

    #[test]
    fn rejects_urls_that_could_reach_other_hosts() {
        for (link, error) in [
            ("http://192.168.1.1/?amazon.es", UrlError::Insecure),
            (
                "https://192.168.1.1/dp/B00CWNMV4G",
                UrlError::UnsupportedStore,
            ),
            ("https://localhost/amazon.es", UrlError::UnsupportedStore),
            (
                "https://amazon.es.evil.test/dp/B00CWNMV4G",
                UrlError::UnsupportedStore,
            ),
            (
                "https://evilamazon.es/dp/B00CWNMV4G",
                UrlError::UnsupportedStore,
            ),
            (
                "https://www.amazon.es@evil.test/dp/B00CWNMV4G",
                UrlError::Insecure,
            ),
            (
                "https://www.amazon.es:8443/dp/B00CWNMV4G",
                UrlError::Insecure,
            ),
            ("file:///etc/passwd", UrlError::Insecure),
            ("amazon.es", UrlError::Malformed),
        ] {
            assert_eq!(ProductUrl::parse(link), Err(error), "{link}");
        }
    }

    #[test]
    fn rejects_pages_that_are_not_products() {
        for link in [
            "https://www.amazon.es/",
            "https://www.amazon.es/dp/short",
            "https://www.neobyte.es/",
        ] {
            assert_eq!(
                ProductUrl::parse(link),
                Err(UrlError::NotAProduct),
                "{link}"
            );
        }
    }
}
