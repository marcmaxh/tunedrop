//! User-facing text never lives in Rust code. Core returns a [`Message`]
//! (a key plus parameters); every front end renders it from `i18n/<lang>.json`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The English strings, embedded so the CLI and tests can render messages.
/// The desktop UI imports the same file.
pub const EN_JSON: &str = include_str!("../../../i18n/en.json");

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub key: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, String>,
}

impl Message {
    pub fn new(key: &str) -> Self {
        Self { key: key.to_owned(), params: BTreeMap::new() }
    }

    pub fn with(mut self, name: &str, value: impl ToString) -> Self {
        self.params.insert(name.to_owned(), value.to_string());
        self
    }
}

/// Renders messages from a flat `{ "key": "text with {param}" }` JSON table.
pub struct Catalog {
    table: BTreeMap<String, String>,
}

impl Catalog {
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        Ok(Self { table: serde_json::from_str(json)? })
    }

    pub fn english() -> Self {
        Self::from_json(EN_JSON).expect("i18n/en.json is valid JSON")
    }

    pub fn contains(&self, key: &str) -> bool {
        self.table.contains_key(key)
    }

    pub fn render(&self, msg: &Message) -> String {
        let Some(template) = self.table.get(&msg.key) else {
            return msg.key.clone();
        };
        let mut out = template.clone();
        for (name, value) in &msg.params {
            out = out.replace(&format!("{{{name}}}"), value);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_params_and_falls_back_to_key() {
        let c = Catalog::from_json(r#"{"a":"Hello {who}"}"#).unwrap();
        assert_eq!(c.render(&Message::new("a").with("who", "Dad")), "Hello Dad");
        assert_eq!(c.render(&Message::new("missing")), "missing");
    }

    #[test]
    fn every_placeholder_is_simple() {
        // UI and core both render "{name}" placeholders; keep them plain words.
        let table: BTreeMap<String, String> = serde_json::from_str(EN_JSON).unwrap();
        for (k, v) in table {
            for part in v.split('{').skip(1) {
                let name = part.split('}').next().unwrap();
                assert!(name.chars().all(|c| c.is_ascii_lowercase() || c == '_'), "{k}: {{{name}}}");
            }
        }
    }

    #[test]
    fn english_catalog_parses() {
        assert!(Catalog::english().contains("quality.cd"));
    }
}
