//! Conversion between configuration values and module values.

use charlotte_device_core::Value;

/// Convert a TOML value into a module value without losing its shape.
///
/// Booleans, integers, floats, and strings map to the first-class variants.
/// Datetimes become strings; arrays and tables become opaque [`Value::Other`]
/// JSON so a newer module's value round-trips.
pub fn to_device_value(value: &toml::Value) -> Value {
    match value {
        toml::Value::String(v) => Value::String(v.clone()),
        toml::Value::Integer(v) => Value::Int(*v),
        toml::Value::Float(v) => Value::Float(*v),
        toml::Value::Boolean(v) => Value::Bool(*v),
        toml::Value::Datetime(v) => Value::String(v.to_string()),
        toml::Value::Array(_) | toml::Value::Table(_) => {
            let json = serde_json::to_value(value).unwrap_or(serde_json::Value::Null);
            Value::Other(json)
        }
    }
}

/// Convert a module value back into a TOML value.
///
/// This is the inverse of [`to_device_value`] for every shape that produced a
/// first-class variant. Opaque [`Value::Other`] data is converted through JSON;
/// a value TOML cannot represent (for example `null`) falls back to its JSON
/// text so the data is at least not lost.
pub fn from_device_value(value: &Value) -> toml::Value {
    match value {
        Value::Bool(v) => toml::Value::Boolean(*v),
        Value::Int(v) => toml::Value::Integer(*v),
        Value::Float(v) => {
            if v.is_finite() {
                toml::Value::Float(*v)
            } else {
                toml::Value::String(v.to_string())
            }
        }
        Value::String(v) => toml::Value::String(v.clone()),
        Value::Other(json) => toml::Value::try_from(json.clone())
            .unwrap_or_else(|_| toml::Value::String(json.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_class_values_round_trip() {
        for value in [
            Value::Bool(true),
            Value::Int(1600),
            Value::Float(5.5),
            Value::String("balanced".to_owned()),
        ] {
            assert_eq!(to_device_value(&from_device_value(&value)), value);
        }
    }

    #[test]
    fn opaque_objects_round_trip_through_json() {
        let value = Value::Other(serde_json::json!({"effect": "wave", "levels": [1, 2]}));
        let toml = from_device_value(&value);
        assert_eq!(to_device_value(&toml), value);
    }

    #[test]
    fn toml_datetime_becomes_a_string() {
        let value: toml::Value = "2026-12-04T20:15:00Z".parse().expect("datetime");
        assert_eq!(
            to_device_value(&value),
            Value::String("2026-12-04T20:15:00Z".to_owned())
        );
    }
}
