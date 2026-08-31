use base64::Engine;
use base64::engine::general_purpose::STANDARD;

const OPENER: &str = "{\"sensor_data\":\"";
const FIELD: &str = "sensor_data=";
const SEPARATOR: &str = "&&&";

/// How the script framed a body it posted to the collection endpoint.
///
/// The framing decides the content type, so a replay has to keep it rather than
/// re-wrap everything as sensor data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Payload {
    /// A bare `sensor_data` string, wrapped into json before it goes out.
    Bare,
    /// The json envelope the script built around a `sensor_data` string.
    Sensor,
    /// A json collection body such as `{"body":"..."}`, posted as it stands.
    Collection,
}

impl Payload {
    /// The content type a browser sends this framing with.
    pub fn content_type(self) -> &'static str {
        match self {
            Payload::Collection => "application/json",
            Payload::Bare | Payload::Sensor => "text/plain;charset=UTF-8",
        }
    }

    /// True when the body carries sensor data rather than a collection body.
    pub fn is_sensor(self) -> bool {
        !matches!(self, Payload::Collection)
    }
}

/// What this request body is, or `None` when it is not one the sensor posts.
pub fn classify(body: &str) -> Option<Payload> {
    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(body) else {
        return body.contains("sensor_data").then_some(Payload::Bare);
    };

    if parsed.get("sensor_data").and_then(|value| value.as_str()).is_some() {
        return Some(Payload::Sensor);
    }

    parsed
        .get("body")
        .and_then(|value| value.as_str())
        .map(|_| Payload::Collection)
}

pub fn extract(body: &str) -> Option<String> {
    if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(body) {
        return parsed
            .get("sensor_data")
            .and_then(|value| value.as_str())
            .map(str::to_string);
    }

    let start = body.find(OPENER)?;
    let from = start + OPENER.len();
    let end = body.rfind("\"}");

    match end {
        Some(end) if end > from => Some(body[from..end].to_string()),
        _ => Some(body[from..].to_string()),
    }
}

pub fn wrap(payload: &str) -> String {
    let payload = retimed(payload);
    serde_json::json!({ "sensor_data": payload }).to_string()
}

fn retimed(payload: &str) -> String {
    let Ok(list) = std::env::var("WRE_AKAMAI_TIMINGS") else {
        return payload.to_string();
    };

    let mut parts: Vec<&str> = payload.split(';').collect();
    if parts.len() < 8 {
        return payload.to_string();
    }

    parts[6] = list.as_str();
    parts.join(";")
}


pub fn payload_of(header: &str) -> Option<String> {
    let field = header.split(SEPARATOR).find(|part| part.starts_with(FIELD))?;
    let encoded = field.trim_start_matches(FIELD);
    let decoded = STANDARD.decode(encoded).ok()?;

    String::from_utf8(decoded).ok()
}

pub fn with_payload(header: &str, payload: &str) -> String {
    let mut fields: Vec<String> = header
        .split(SEPARATOR)
        .filter(|part| !part.starts_with(FIELD))
        .map(str::to_string)
        .collect();

    fields.push(format!("{FIELD}{}", STANDARD.encode(payload.as_bytes())));
    fields.join(SEPARATOR)
}

/// The bytes and content type to post this payload with, wrapping it first when
/// it is still a bare `sensor_data` string.
pub fn encode(payload: &str) -> (String, &'static str) {
    match classify(payload) {
        Some(framed @ (Payload::Sensor | Payload::Collection)) => {
            (payload.to_string(), framed.content_type())
        }
        _ => (wrap(payload), Payload::Bare.content_type()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_payload_comes_out_of_a_post_body() {
        let body = r#"{"sensor_data":"7a74G7m23Vrp0o5c9XJ~1~abc"}"#;
        assert_eq!(extract(body).as_deref(), Some("7a74G7m23Vrp0o5c9XJ~1~abc"));
        assert_eq!(classify(body), Some(Payload::Sensor));
    }

    #[test]
    fn a_payload_with_a_quote_in_it_still_comes_out() {
        let body = "{\"sensor_data\":\"abc\\\"def\"}";
        assert_eq!(extract(body).as_deref(), Some("abc\"def"));
    }

    #[test]
    fn wrapping_round_trips() {
        let payload = "7a74G7m23Vrp";
        assert_eq!(extract(&wrap(payload)).as_deref(), Some(payload));
    }

    #[test]
    fn a_body_json_post_is_a_collection_payload() {
        let body = r#"{"body":"sbsd-follow"}"#;
        assert_eq!(classify(body), Some(Payload::Collection));
        assert!(!classify(body).unwrap().is_sensor());
        assert_eq!(extract(body), None);
        assert_eq!(encode(body), (body.to_string(), "application/json"));
    }

    #[test]
    fn already_wrapped_sensor_json_keeps_text_plain() {
        let body = r#"{"sensor_data":"3;abc"}"#;
        assert_eq!(classify(body), Some(Payload::Sensor));
        assert_eq!(encode(body), (body.to_string(), "text/plain;charset=UTF-8"));
        assert_eq!(extract(body).as_deref(), Some("3;abc"));
    }

    #[test]
    fn a_bare_payload_is_wrapped_and_anything_else_is_not_a_payload() {
        assert_eq!(classify("sensor_data=abc"), Some(Payload::Bare));
        assert_eq!(
            encode("sensor_data=abc"),
            (wrap("sensor_data=abc"), "text/plain;charset=UTF-8")
        );

        assert_eq!(classify(r#"{"other":1}"#), None);
        assert_eq!(classify("hello"), None);
    }

    #[test]
    fn the_telemetry_header_carries_the_payload_in_base64() {
        let header = "a=1&&&b=2&&&sensor_data=N2E3NEc3bTIzVnJw";

        assert_eq!(payload_of(header).as_deref(), Some("7a74G7m23Vrp"));

        let replaced = with_payload(header, "garbage");
        assert_eq!(replaced, "a=1&&&b=2&&&sensor_data=Z2FyYmFnZQ==");
        assert_eq!(payload_of(&replaced).as_deref(), Some("garbage"));
    }
}
