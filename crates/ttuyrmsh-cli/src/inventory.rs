//! `ttuyrmsh inventory`: what the chat service actually sends. Walks the
//! latest page of recent chats and counts each `messagetype` and each field
//! (top level and `properties`) with its value type, plus one example shape
//! per message type with every value replaced by its type.
//!
//! The output carries no message text, names, ids or links, so it can be
//! shared: values become type names, keys that look like ids become `<key>`,
//! and of the HTML content only the name of the first tag is kept.

use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::Result;
use serde::Serialize;
use serde_json::{json, Map, Value};
use ttuyrmsh_core::chatsvc::{ChatClient, Message};
use ttuyrmsh_core::reqwest::Client;

#[derive(Default, Serialize)]
struct TypeStats {
    count: u64,
    /// drawn in the conversation: a bubble (`is_chat`) or an event line
    shown: u64,
    /// hidden because `deletetime` is set
    deleted: u64,
    /// hidden because the content is empty, without `deletetime`
    empty_content: u64,
    /// first HTML tag of the content -> count ("text" when there is none)
    content_starts_with: BTreeMap<String, u64>,
    /// one message of this type, values replaced by their types
    example: Value,
}

#[derive(Default, Serialize)]
struct Inventory {
    chats: u64,
    chat_kinds: BTreeMap<String, u64>,
    messages: u64,
    chats_failed: u64,
    message_types: BTreeMap<String, TypeStats>,
    /// "id", "properties.files"… -> value type -> count
    fields: BTreeMap<String, BTreeMap<String, u64>>,
    /// messages hidden for empty content without `deletetime` (the
    /// suspected bug): their `properties` keys -> count
    empty_content_properties: BTreeMap<String, u64>,
}

pub async fn run(http: &Client, chats: usize, limit: u32, as_json: bool) -> Result<()> {
    let s = crate::load(http).await?;
    let client = ChatClient::new(http.clone(), &s);
    let convs: Vec<_> = client
        .conversations()
        .await?
        .into_iter()
        .filter(|c| c.is_chat())
        .take(chats)
        .collect();

    let mut inv = Inventory::default();
    for (i, c) in convs.iter().enumerate() {
        eprint!("\rreading chat {}/{}…", i + 1, convs.len());
        *inv.chat_kinds.entry(format!("{:?}", c.kind())).or_default() += 1;
        inv.chats += 1;
        match client.latest_page_raw(&c.id, limit).await {
            Ok(msgs) => msgs.iter().for_each(|m| inv.add(m)),
            Err(_) => inv.chats_failed += 1,
        }
        // one request at a time, with a pause: nothing like a bulk download
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    eprint!("\r\x1b[2K");

    if as_json {
        println!("{}", serde_json::to_string_pretty(&inv)?);
    } else {
        inv.print();
    }
    Ok(())
}

impl Inventory {
    fn add(&mut self, raw: &Value) {
        self.messages += 1;
        let ty = raw["messagetype"].as_str().unwrap_or("(none)").to_string();
        let parsed: Option<Message> = serde_json::from_value(raw.clone()).ok();
        let props = properties(raw);

        let st = self.message_types.entry(ty).or_default();
        st.count += 1;
        if let Some(m) = &parsed {
            if m.is_chat() || m.activity().is_some() {
                st.shown += 1;
            }
        }
        let deleted = props.as_ref().is_some_and(|p| p.contains_key("deletetime"));
        let empty = raw["content"].as_str().is_none_or(|c| c.trim().is_empty());
        if deleted {
            st.deleted += 1;
        } else if empty {
            st.empty_content += 1;
            for (k, v) in props.iter().flat_map(|p| p.iter()) {
                let t = type_name(v);
                if !t.contains("[]") && !t.contains("{}") && t != "empty-string" {
                    *self.empty_content_properties.entry(safe_key(k)).or_default() += 1;
                }
            }
        }
        *st.content_starts_with.entry(first_tag(raw["content"].as_str().unwrap_or(""))).or_default() += 1;
        if st.example.is_null() {
            st.example = shape(raw, 0);
        }

        if let Some(obj) = raw.as_object() {
            for (k, v) in obj {
                if k == "properties" {
                    continue;
                }
                *self.fields.entry(safe_key(k)).or_default().entry(type_name(v)).or_default() += 1;
            }
        }
        for (k, v) in props.iter().flat_map(|p| p.iter()) {
            *self
                .fields
                .entry(format!("properties.{}", safe_key(k)))
                .or_default()
                .entry(type_name(v))
                .or_default() += 1;
        }
    }

    fn print(&self) {
        println!("ttuyrmsh inventory · {} chats · {} messages", self.chats, self.messages);
        let kinds: Vec<String> = self.chat_kinds.iter().map(|(k, n)| format!("{n} {k}")).collect();
        println!("chats: {}", kinds.join(", "));
        if self.chats_failed > 0 {
            println!("chats that failed to load: {}", self.chats_failed);
        }

        println!("\nMessage types{:>27}{:>7}{:>8}{:>9}{:>7}", "count", "shown", "hidden", "deleted", "empty");
        let mut types: Vec<_> = self.message_types.iter().collect();
        types.sort_by_key(|(_, s)| std::cmp::Reverse(s.count));
        for (ty, s) in &types {
            println!(
                "  {:<36}{:>7}{:>7}{:>8}{:>9}{:>7}",
                ty,
                s.count,
                s.shown,
                s.count - s.shown,
                s.deleted,
                s.empty_content
            );
        }

        if !self.empty_content_properties.is_empty() {
            println!("\nHidden for empty content without deletetime: their non-empty properties");
            for (k, n) in &self.empty_content_properties {
                println!("  {k:<36}{n:>7}");
            }
        }

        println!("\nContent starts with (first HTML tag)");
        for (ty, s) in &types {
            let tags: Vec<String> = s.content_starts_with.iter().map(|(t, n)| format!("{t} {n}")).collect();
            println!("  {ty}: {}", tags.join(", "));
        }

        println!("\nFields (value types and counts)");
        for (k, types) in &self.fields {
            let t: Vec<String> = types.iter().map(|(t, n)| format!("{t} {n}")).collect();
            println!("  {k:<40}{}", t.join(", "));
        }

        println!("\nOne example per message type (values replaced by their types)");
        for (ty, s) in &types {
            println!("\n── {ty}");
            println!("{}", serde_json::to_string_pretty(&s.example).unwrap_or_default());
        }
    }
}

/// `properties` as an object (sometimes absent).
fn properties(raw: &Value) -> Option<&Map<String, Value>> {
    raw.get("properties").and_then(Value::as_object)
}

/// A JSON string holding an object or array (Teams nests JSON that way).
fn nested_json(s: &str) -> Option<Value> {
    let t = s.trim_start();
    if !(t.starts_with('{') || t.starts_with('[')) {
        return None;
    }
    serde_json::from_str::<Value>(s).ok().filter(|v| v.is_object() || v.is_array())
}

fn type_name(v: &Value) -> String {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(s) if s.is_empty() => "empty-string",
        Value::String(s) => match nested_json(s) {
            Some(Value::Array(a)) if a.is_empty() => "json-string []",
            Some(Value::Object(o)) if o.is_empty() => "json-string {}",
            Some(_) => "json-string",
            None => "string",
        },
        Value::Array(a) if a.is_empty() => "array []",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
    .to_string()
}

/// The value with every leaf replaced by its type name. Arrays keep the
/// shape of their first element; JSON inside strings is opened.
fn shape(v: &Value, depth: usize) -> Value {
    if depth > 8 {
        return json!("…");
    }
    match v {
        Value::String(s) => match nested_json(s) {
            Some(inner) => json!({ "<json-string>": shape(&inner, depth + 1) }),
            None => Value::String(type_name(v)),
        },
        Value::Array(a) => match a.first() {
            Some(first) => json!([shape(first, depth + 1), format!("… {} items", a.len())]),
            None => json!([]),
        },
        Value::Object(o) => {
            let mut out = Map::new();
            for (k, v) in o {
                let k = safe_key(k);
                if !out.contains_key(&k) {
                    out.insert(k, shape(v, depth + 1));
                }
            }
            Value::Object(out)
        }
        _ => Value::String(type_name(v)),
    }
}

/// A field name, or `<key>` when the key itself looks like data: an id,
/// an MRI, a GUID, an address.
fn safe_key(k: &str) -> String {
    let ident = !k.is_empty()
        && k.len() <= 48
        && k.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '@')
        && k.chars().skip(1).all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    let hexish = k.len() >= 16 && k.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    if ident && !hexish {
        k.to_string()
    } else {
        "<key>".to_string()
    }
}

/// Name of the first HTML tag of the content, "text" if it starts with
/// text, "empty" if there is none.
fn first_tag(content: &str) -> String {
    let t = content.trim_start();
    if t.is_empty() {
        return "empty".into();
    }
    let Some(rest) = t.strip_prefix('<') else { return "text".into() };
    let name: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == ':' || *c == '_').collect();
    if name.is_empty() {
        "text".into()
    } else {
        format!("<{name}>")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_that_look_like_data_are_hidden() {
        assert_eq!(safe_key("files"), "files");
        assert_eq!(safe_key("@odata.type"), "@odata.type");
        assert_eq!(safe_key("8:orgid:3f2a9c1e-5b7d-4e8f-9a6b-c4d2e1f0a7b3"), "<key>");
        assert_eq!(safe_key("3f2a9c1e-5b7d-4e8f-9a6b-c4d2e1f0a7b3"), "<key>");
        assert_eq!(safe_key("abcdef0123456789abcd"), "<key>");
        assert_eq!(safe_key("ana@example.com"), "<key>");
        assert_eq!(safe_key("has space"), "<key>");
    }

    #[test]
    fn shapes_keep_no_values() {
        let v = json!({
            "content": "<p>secret text</p>",
            "properties": { "files": "[{\"fileName\":\"report.xlsx\",\"size\":10}]", "n": 3 },
            "8:orgid:abc": "Ana"
        });
        let s = shape(&v, 0).to_string();
        assert!(!s.contains("secret") && !s.contains("report") && !s.contains("Ana") && !s.contains("orgid"));
        assert!(s.contains("fileName") && s.contains("<json-string>") && s.contains("<key>"));
    }

    #[test]
    fn first_tag_only() {
        assert_eq!(first_tag("<URIObject type=\"x\">hi</URIObject>"), "<URIObject>");
        assert_eq!(first_tag("hello"), "text");
        assert_eq!(first_tag("  "), "empty");
    }
}
