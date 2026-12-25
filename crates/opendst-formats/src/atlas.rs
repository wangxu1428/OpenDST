use crate::FormatError;
use std::collections::HashMap;

/// One image rectangle from a Klei atlas XML document.
#[derive(Debug, Clone, PartialEq)]
pub struct AtlasElement {
    pub name: String,
    pub u1: f32,
    pub u2: f32,
    pub v1: f32,
    pub v2: f32,
}

/// Lightweight representation of an atlas XML document.
#[derive(Debug, Clone, PartialEq)]
pub struct KleiAtlas {
    pub texture_filename: String,
    pub elements: HashMap<String, AtlasElement>,
}

/// Parse the small XML dialect emitted by DST's atlas builder.
///
/// This intentionally avoids a general XML dependency: atlas files contain a
/// flat set of `Texture` and `Element` tags, and their attribute values are
/// quoted strings. Unknown tags/attributes are ignored.
pub fn parse_atlas_xml(xml: &str) -> Result<KleiAtlas, FormatError> {
    let mut texture_filename = None;
    let mut elements = HashMap::new();
    let mut cursor = 0usize;
    while let Some(relative) = xml[cursor..].find('<') {
        let start = cursor + relative;
        let Some(end_relative) = xml[start + 1..].find('>') else {
            return Err(FormatError::UnexpectedEof("atlas XML tag"));
        };
        let end = start + 1 + end_relative;
        let raw = xml[start + 1..end].trim();
        cursor = end + 1;
        if raw.is_empty() || raw.starts_with('/') || raw.starts_with('?') || raw.starts_with('!') {
            continue;
        }
        let raw = raw.strip_suffix('/').unwrap_or(raw).trim();
        let (tag_name, attributes) = split_tag(raw);
        if tag_name.eq_ignore_ascii_case("Texture") {
            let filename = attribute(attributes, "filename")
                .or_else(|| attribute(attributes, "name"))
                .ok_or_else(|| FormatError::Invalid("atlas Texture missing filename".into()))?;
            texture_filename = Some(filename);
        } else if tag_name.eq_ignore_ascii_case("Element") {
            let name = required_attribute(attributes, "name")?;
            let u1 = parse_float_attribute(attributes, "u1")?;
            let u2 = parse_float_attribute(attributes, "u2")?;
            let v1 = parse_float_attribute(attributes, "v1")?;
            let v2 = parse_float_attribute(attributes, "v2")?;
            if ![u1, u2, v1, v2].iter().all(|value| value.is_finite()) {
                return Err(FormatError::Invalid(format!("atlas Element {name} has non-finite coordinates")));
            }
            elements.insert(name.clone(), AtlasElement { name, u1, u2, v1, v2 });
        }
    }
    let texture_filename = texture_filename.ok_or_else(|| FormatError::Invalid("atlas Texture tag not found".into()))?;
    Ok(KleiAtlas { texture_filename, elements })
}

/// Compatibility alias for callers that use the shorter type name.
pub type Atlas = KleiAtlas;

impl KleiAtlas {
    pub fn parse(xml: &str) -> Result<Self, FormatError> {
        parse_atlas_xml(xml)
    }
}

fn split_tag(tag: &str) -> (&str, &str) {
    let end = tag.find(char::is_whitespace).unwrap_or(tag.len());
    (&tag[..end], &tag[end..])
}

fn required_attribute(attributes: &str, key: &str) -> Result<String, FormatError> {
    attribute(attributes, key).ok_or_else(|| FormatError::Invalid(format!("atlas Element missing {key}")))
}

fn parse_float_attribute(attributes: &str, key: &str) -> Result<f32, FormatError> {
    let value = required_attribute(attributes, key)?;
    value.parse::<f32>().map_err(|_| FormatError::Invalid(format!("invalid atlas {key}: {value}")))
}

fn attribute(attributes: &str, key: &str) -> Option<String> {
    // Parse attributes one by one so quoted values containing spaces do not
    // accidentally look like additional attributes.
    let bytes = attributes.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() { pos += 1; }
        let key_start = pos;
        while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() && bytes[pos] != b'=' { pos += 1; }
        if key_start == pos { pos += 1; continue; }
        let found_key = &attributes[key_start..pos];
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() { pos += 1; }
        if pos >= bytes.len() || bytes[pos] != b'=' { continue; }
        pos += 1;
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() { pos += 1; }
        let quote = *bytes.get(pos)?;
        if quote != b'\'' && quote != b'"' { return None; }
        pos += 1;
        let value_start = pos;
        while pos < bytes.len() && bytes[pos] != quote { pos += 1; }
        if pos >= bytes.len() { return None; }
        if found_key == key { return Some(unescape_xml(&attributes[value_start..pos])); }
        pos += 1;
    }
    None
}

fn unescape_xml(value: &str) -> String {
    value.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_texture_and_element_attributes() {
        let xml = r#"<Atlas><Texture filename="images/a.tex"/><Elements><Element name="thing.tex" u1="0.1" u2="0.3" v1="0.2" v2="0.4"/></Elements></Atlas>"#;
        let parsed = parse_atlas_xml(xml).unwrap();
        assert_eq!(parsed.texture_filename, "images/a.tex");
        assert_eq!(parsed.elements["thing.tex"].u2, 0.3);
    }

    #[test]
    fn rejects_truncated_tag() {
        assert!(matches!(parse_atlas_xml("<Atlas><Texture"), Err(FormatError::UnexpectedEof(_))));
    }
}
