//! The hand-written JSON-Schema subset validator (`inspectSchema` /
//! `validateNode` port) and the schema inspection it runs before
//! validation. Extracted verbatim from `activity_contract.rs` as the
//! third split cut (after `pattern` and `source_guard`); the parent
//! header keeps the deviation register.
//!
//! Only `validate_schema` crosses this seam (the fixture check calls
//! it). The shared JS-semantics helpers (`deep_equal`, `js_interp`,
//! `json_stringify`, `array_items`, ...) stay in the parent and are
//! imported here; `type_name_of` and `matches_type` are schema-only and
//! moved along.

use serde_json::Value;

use super::fail;
use super::js_value::{
    array_items, as_integer_i128, deep_equal, is_js_integer, is_object, js_interp, json_stringify,
    present, property_path, NULL_VALUE,
};
use super::pattern::{pattern_compile, pattern_matches};

const SUPPORTED_SCHEMA_KEYWORDS: [&str; 16] = [
    "$defs",
    "$ref",
    "type",
    "properties",
    "required",
    "additionalProperties",
    "enum",
    "const",
    "minimum",
    "maximum",
    "minItems",
    "maxItems",
    "uniqueItems",
    "items",
    "prefixItems",
    "pattern",
];

fn type_name_of(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(_) => "boolean".to_string(),
        Value::Number(_) => "number".to_string(),
        Value::String(_) => "string".to_string(),
        Value::Array(_) => "array".to_string(),
        Value::Object(_) => "object".to_string(),
    }
}

fn matches_type(value: &Value, type_name: &str) -> bool {
    match type_name {
        "null" => matches!(value, Value::Null),
        "boolean" => matches!(value, Value::Bool(_)),
        "object" => is_object(value),
        "array" => matches!(value, Value::Array(_)),
        "number" => value
            .as_number()
            .is_some_and(|n| n.as_f64().is_some_and(|f| f.is_finite())),
        "integer" => is_js_integer(value),
        "string" => matches!(value, Value::String(_)),
        _ => false,
    }
}

// ─── JSON-Schema subset (inspectSchema / validateNode) ──────────────────────

fn inspect_schema(schema: &Value, path: &str) -> Result<(), String> {
    if matches!(schema, Value::Bool(_)) {
        return Ok(());
    }
    if !is_object(schema) {
        return Err(fail(path, "schema must be an object or boolean"));
    }
    let object = match schema {
        Value::Object(map) => map,
        _ => unreachable!(),
    };
    for keyword in object.keys() {
        if !SUPPORTED_SCHEMA_KEYWORDS.contains(&keyword.as_str()) {
            return Err(fail(
                path,
                &format!("unsupported schema keyword '{keyword}'"),
            ));
        }
    }
    if let Some(reference) = object.get("$ref") {
        let valid = reference.as_str().is_some_and(|s| s.starts_with("#/"));
        if !valid {
            return Err(fail(
                &format!("{path}.$ref"),
                "only local JSON-pointer $ref values are supported",
            ));
        }
    }
    if let Some(type_value) = object.get("type") {
        let types = array_items(type_value);
        let type_list: Vec<&Value> = if matches!(type_value, Value::Array(_)) {
            types
        } else {
            vec![type_value]
        };
        let valid_names = [
            "null", "boolean", "object", "array", "number", "integer", "string",
        ];
        if type_list.is_empty()
            || type_list
                .iter()
                .any(|t| !valid_names.contains(&t.as_str().unwrap_or("")))
        {
            return Err(fail(&format!("{path}.type"), "unsupported or empty type"));
        }
    }
    if let Some(required) = object.get("required") {
        let valid = matches!(required, Value::Array(_))
            && array_items(required).iter().all(|item| item.is_string());
        if !valid {
            return Err(fail(
                &format!("{path}.required"),
                "required must be an array of property names",
            ));
        }
    }
    if let Some(enumeration) = object.get("enum") {
        if !matches!(enumeration, Value::Array(_)) {
            return Err(fail(&format!("{path}.enum"), "enum must be an array"));
        }
    }
    for keyword in ["minimum", "maximum"] {
        if let Some(bound) = object.get(keyword) {
            let valid = bound
                .as_number()
                .and_then(|n| n.as_f64())
                .is_some_and(|f| f.is_finite());
            if !valid {
                return Err(fail(
                    &format!("{path}.{keyword}"),
                    &format!("{keyword} must be a finite number"),
                ));
            }
        }
    }
    for keyword in ["minItems", "maxItems"] {
        if let Some(bound) = object.get(keyword) {
            let valid = is_js_integer(bound) && as_integer_i128(bound).is_some_and(|v| v >= 0);
            if !valid {
                return Err(fail(
                    &format!("{path}.{keyword}"),
                    &format!("{keyword} must be a non-negative integer"),
                ));
            }
        }
    }
    if let Some(unique) = object.get("uniqueItems") {
        if !matches!(unique, Value::Bool(_)) {
            return Err(fail(
                &format!("{path}.uniqueItems"),
                "uniqueItems must be boolean",
            ));
        }
    }
    if let Some(pattern) = object.get("pattern") {
        let Some(pattern_text) = pattern.as_str() else {
            return Err(fail(&format!("{path}.pattern"), "pattern must be a string"));
        };
        if let Err(detail) = pattern_compile(pattern_text) {
            return Err(fail(
                &format!("{path}.pattern"),
                &format!("invalid regular expression ({detail})"),
            ));
        }
    }
    if let Some(defs) = object.get("$defs") {
        if !is_object(defs) {
            return Err(fail(&format!("{path}.$defs"), "$defs must be an object"));
        }
        if let Value::Object(defs) = defs {
            for (name, definition) in defs {
                inspect_schema(definition, &format!("{path}.$defs.{name}"))?;
            }
        }
    }
    if let Some(properties) = object.get("properties") {
        if !is_object(properties) {
            return Err(fail(
                &format!("{path}.properties"),
                "properties must be an object",
            ));
        }
        if let Value::Object(properties) = properties {
            for (name, definition) in properties {
                inspect_schema(definition, &format!("{path}.properties.{name}"))?;
            }
        }
    }
    if let Some(additional) = object.get("additionalProperties") {
        inspect_schema(additional, &format!("{path}.additionalProperties"))?;
    }
    if let Some(items) = object.get("items") {
        inspect_schema(items, &format!("{path}.items"))?;
    }
    if let Some(prefix_items) = object.get("prefixItems") {
        if !matches!(prefix_items, Value::Array(_)) {
            return Err(fail(
                &format!("{path}.prefixItems"),
                "prefixItems must be an array",
            ));
        }
        for (index, definition) in array_items(prefix_items).iter().enumerate() {
            inspect_schema(definition, &format!("{path}.prefixItems[{index}]"))?;
        }
    }
    Ok(())
}

fn resolve_json_pointer(root: &Value, pointer: &Value, path: &str) -> Result<Value, String> {
    let Some(pointer_text) = pointer.as_str() else {
        return Err(fail(
            path,
            "only local JSON-pointer $ref values are supported",
        ));
    };
    if !pointer_text.starts_with("#/") {
        return Err(fail(
            path,
            "only local JSON-pointer $ref values are supported",
        ));
    }
    let mut current: Value = root.clone();
    for raw_part in pointer_text[2..].split('/') {
        let part = raw_part.replace("~1", "/").replace("~0", "~");
        let next = match &current {
            Value::Object(map) => map.get(&part).cloned(),
            Value::Array(items) => {
                if part == "length" {
                    Some(Value::from(items.len()))
                } else if let Ok(index) = part.parse::<usize>() {
                    items.get(index).cloned()
                } else {
                    None
                }
            }
            _ => None,
        };
        match next {
            Some(value) => current = value,
            None => {
                return Err(fail(
                    path,
                    &format!("unresolved local $ref '{pointer_text}'"),
                ));
            }
        }
    }
    Ok(current)
}

fn validate_node(
    value: &Value,
    schema: &Value,
    path: &str,
    root_schema: &Value,
    ref_stack: &mut Vec<String>,
) -> Result<(), String> {
    match schema {
        Value::Bool(true) => return Ok(()),
        Value::Bool(false) => return Err(fail(path, "value is forbidden by false schema")),
        _ => {}
    }
    if !is_object(schema) {
        return Err(fail(path, "schema must be an object or boolean"));
    }
    let schema_object = match schema {
        Value::Object(map) => map,
        _ => unreachable!(),
    };

    if let Some(reference) = schema_object.get("$ref") {
        if let Some(reference_text) = reference.as_str() {
            if ref_stack.iter().any(|seen| seen == reference_text) {
                return Err(fail(
                    path,
                    &format!("recursive $ref '{reference_text}' is not supported"),
                ));
            }
        }
        let target = resolve_json_pointer(root_schema, reference, &format!("{path}.$ref"))?;
        let mut target_stack = ref_stack.clone();
        if let Some(reference_text) = reference.as_str() {
            target_stack.push(reference_text.to_string());
        }
        validate_node(value, &target, path, root_schema, &mut target_stack)?;
        // Deliberate source quirk: sibling keywords of `$ref` are checked
        // as well; the branch does not return early.
    }

    if let Some(type_value) = schema_object.get("type") {
        let type_list: Vec<&Value> = if matches!(type_value, Value::Array(_)) {
            array_items(type_value)
        } else {
            vec![type_value]
        };
        if !type_list
            .iter()
            .any(|t| t.as_str().is_some_and(|name| matches_type(value, name)))
        {
            let expected = type_list
                .iter()
                .map(|t| match t.as_str() {
                    Some(name) => name.to_string(),
                    None => js_interp(t),
                })
                .collect::<Vec<_>>()
                .join(" or ");
            return Err(fail(
                path,
                &format!("expected type {expected}, got {}", type_name_of(value)),
            ));
        }
    }

    if let Some(const_value) = schema_object.get("const") {
        if !deep_equal(value, const_value) {
            return Err(fail(
                path,
                &format!("expected const {}", json_stringify(const_value)),
            ));
        }
    }
    if let Some(enumeration) = schema_object.get("enum") {
        let candidates = array_items(enumeration);
        if !candidates
            .iter()
            .any(|candidate| deep_equal(value, candidate))
        {
            return Err(fail(
                path,
                &format!("value {} is not in enum", json_stringify(value)),
            ));
        }
    }

    if value.is_number() {
        if let Some(minimum) = schema_object.get("minimum") {
            if let (Some(actual), Some(bound)) = (value.as_f64(), minimum.as_f64()) {
                if actual < bound {
                    return Err(fail(path, &format!("must be >= {}", js_interp(minimum))));
                }
            }
        }
        if let Some(maximum) = schema_object.get("maximum") {
            if let (Some(actual), Some(bound)) = (value.as_f64(), maximum.as_f64()) {
                if actual > bound {
                    return Err(fail(path, &format!("must be <= {}", js_interp(maximum))));
                }
            }
        }
    }

    if let Value::String(text) = value {
        if let Some(pattern) = schema_object.get("pattern") {
            if let Some(pattern_text) = pattern.as_str() {
                match pattern_matches(pattern_text, text) {
                    Ok(true) => {}
                    Ok(false) => {
                        return Err(fail(path, &format!("must match pattern {pattern_text}")));
                    }
                    Err(detail) => {
                        return Err(fail(
                            &format!("{path}.pattern"),
                            &format!("invalid regular expression ({detail})"),
                        ));
                    }
                }
            }
        }
    }

    if let Value::Array(items) = value {
        if let Some(min_items) = schema_object.get("minItems") {
            if let Some(bound) = as_integer_i128(min_items) {
                if (items.len() as i128) < bound {
                    return Err(fail(
                        path,
                        &format!("must contain at least {} items", js_interp(min_items)),
                    ));
                }
            }
        }
        if let Some(max_items) = schema_object.get("maxItems") {
            if let Some(bound) = as_integer_i128(max_items) {
                if (items.len() as i128) > bound {
                    return Err(fail(
                        path,
                        &format!("must contain at most {} items", js_interp(max_items)),
                    ));
                }
            }
        }
        if matches!(schema_object.get("uniqueItems"), Some(Value::Bool(true))) {
            for index in 0..items.len() {
                if items[..index]
                    .iter()
                    .any(|earlier| deep_equal(earlier, &items[index]))
                {
                    return Err(fail(
                        &format!("{path}[{index}]"),
                        "duplicate item violates uniqueItems",
                    ));
                }
            }
        }
        let prefix: Vec<&Value> = match schema_object.get("prefixItems") {
            Some(Value::Array(_)) => {
                array_items(schema_object.get("prefixItems").unwrap_or(&NULL_VALUE))
            }
            _ => Vec::new(),
        };
        for (index, definition) in prefix.iter().enumerate() {
            if index >= items.len() {
                continue;
            }
            validate_node(
                &items[index],
                definition,
                &format!("{path}[{index}]"),
                root_schema,
                ref_stack,
            )
            .map_err(|message| format!("{path}[{index}] (prefixItems): {message}"))?;
        }
        if let Some(items_schema) = schema_object.get("items") {
            for (index, item) in items.iter().enumerate().skip(prefix.len()) {
                validate_node(
                    item,
                    items_schema,
                    &format!("{path}[{index}]"),
                    root_schema,
                    ref_stack,
                )
                .map_err(|message| format!("{path}[{index}] (items): {message}"))?;
            }
        }
    }

    if is_object(value) {
        if let Some(required) = schema_object.get("required") {
            for key in array_items(required) {
                if let Some(key_text) = key.as_str() {
                    if present(value, key_text).is_none() {
                        return Err(fail(
                            &property_path(path, key_text),
                            "required property is missing",
                        ));
                    }
                }
            }
        }
        let properties = schema_object.get("properties");
        if let Value::Object(entries) = value {
            for (key, item) in entries {
                let item_path = property_path(path, key);
                let property_schema = match properties {
                    Some(Value::Object(property_map)) => property_map.get(key),
                    _ => None,
                };
                if let Some(property_schema) = property_schema {
                    validate_node(item, property_schema, &item_path, root_schema, ref_stack)?;
                } else if matches!(
                    schema_object.get("additionalProperties"),
                    Some(Value::Bool(false))
                ) {
                    return Err(fail(
                        &item_path,
                        "additionalProperties forbids this property",
                    ));
                } else if let Some(additional) = schema_object.get("additionalProperties") {
                    if is_object(additional) {
                        validate_node(item, additional, &item_path, root_schema, ref_stack)?;
                    }
                }
            }
        }
    }
    Ok(())
}

pub(super) fn validate_schema(value: &Value, schema: &Value) -> Result<(), String> {
    inspect_schema(schema, "$schema")?;
    let mut ref_stack = Vec::new();
    validate_node(value, schema, "$", schema, &mut ref_stack)
}
