//! Wording of the notifications shown by the app.

use price_scout_core::Price;
use serde::Serialize;

use crate::db::Change;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Notification {
    /// Identifies the change, so the app can update rather than repeat it.
    pub id: i64,
    pub title: String,
    pub body: String,
    pub url: String,
}

impl Notification {
    /// Describes a change worth a notification. Running out of stock is not:
    /// it stays in the history, and the product's return is what gets announced.
    pub fn for_change(change: &Change) -> Option<Self> {
        let new = change.new?;
        let (title, detail) = match change.old {
            None => ("Vuelve a estar disponible", new.to_string()),
            Some(old) if new == old => return None,
            Some(old) => (
                if new < old {
                    "Baja de precio"
                } else {
                    "Sube de precio"
                },
                format!("{old} → {new} ({})", percentage(old, new)),
            ),
        };
        Some(Self {
            id: change.id,
            title: format!("{title} en {}", change.url.store()),
            body: format!("{}\n{detail}", change.title),
            url: change.url.as_str().to_owned(),
        })
    }
}

/// Relative change with one decimal, for display only.
#[allow(clippy::cast_precision_loss)]
fn percentage(old: Price, new: Price) -> String {
    let (old, new) = (old.cents() as f64, new.cents() as f64);
    format!("{:+.1} %", (new - old) / old * 100.0).replace('.', ",")
}

#[cfg(test)]
mod tests {
    use price_scout_core::ProductUrl;

    use super::*;

    fn notification(old: Option<u64>, new: Option<u64>) -> Option<Notification> {
        Notification::for_change(&Change {
            id: 7,
            url: ProductUrl::parse("https://www.neobyte.es/pc-1.html").unwrap(),
            title: "PC".to_owned(),
            old: old.map(Price::from_cents),
            new: new.map(Price::from_cents),
        })
    }

    #[test]
    fn describes_price_changes() {
        assert_eq!(
            notification(Some(100_000), Some(87_500)),
            Some(Notification {
                id: 7,
                title: "Baja de precio en Neobyte".to_owned(),
                body: "PC\n1000,00 € → 875,00 € (-12,5 %)".to_owned(),
                url: "https://www.neobyte.es/pc-1.html".to_owned(),
            })
        );
        let rise = notification(Some(1_000), Some(1_100)).unwrap();
        assert_eq!(rise.title, "Sube de precio en Neobyte");

        let back = notification(None, Some(1_000)).unwrap();
        assert_eq!(back.title, "Vuelve a estar disponible en Neobyte");
    }

    #[test]
    fn stays_quiet_when_there_is_nothing_to_tell() {
        assert_eq!(notification(Some(1_000), Some(1_000)), None);
        assert_eq!(notification(Some(1_000), None), None);
        assert_eq!(notification(None, None), None);
    }
}
