//! `zuse_sensitive::split` for the browser client.
use wasm_bindgen::prelude::*;

/// One piece of a paste. A key has a name and a value; other text has neither.
#[wasm_bindgen(getter_with_clone)]
#[derive(Debug, PartialEq)]
pub struct Part {
    pub text: String,
    pub name: Option<String>,
    pub value: Option<String>,
}

/// `text` cut at every key in it.
#[wasm_bindgen]
pub fn split(text: &str) -> Vec<Part> {
    zuse_sensitive::split(text)
        .into_iter()
        .map(|part| match part {
            zuse_sensitive::Part::Text(text) => Part {
                text: text.to_owned(),
                name: None,
                value: None,
            },
            zuse_sensitive::Part::Key(key) => Part {
                text: key.text.to_owned(),
                name: Some(key.name),
                value: Some(key.value.to_owned()),
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_keeps_its_name_beside_the_text_around_it() {
        let value = format!("sk-ant-{}", "api03-MadeUpValue0123456789abcdefghijk");
        let parts = split(&format!("use ANTHROPIC_API_KEY={value} here"));
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0].text, "use ");
        assert_eq!(parts[0].name, None);
        assert_eq!(parts[1].name.as_deref(), Some("ANTHROPIC_API_KEY"));
        assert_eq!(parts[1].value.as_deref(), Some(&*value));
        assert_eq!(parts[2].text, " here");
    }
}
