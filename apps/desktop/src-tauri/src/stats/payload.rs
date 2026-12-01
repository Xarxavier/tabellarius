use serde::Serialize;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EventKind {
    Open,
    Heartbeat,
    Close,
}

/// The whole request body. Five fields, nothing else, ever.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Payload {
    pub install_id: Uuid,
    pub session_id: Uuid,
    pub event: EventKind,
    pub version: &'static str,
    pub os: &'static str,
}

impl Payload {
    pub fn new(install_id: Uuid, session_id: Uuid, event: EventKind) -> Self {
        Self {
            install_id,
            session_id,
            event,
            version: env!("CARGO_PKG_VERSION"),
            os: std::env::consts::OS,
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("payload serializes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_has_exactly_the_five_documented_fields() {
        let json: serde_json::Value = serde_json::from_str(
            &Payload::new(Uuid::new_v4(), Uuid::new_v4(), EventKind::Heartbeat).to_json(),
        )
        .unwrap();
        let object = json.as_object().unwrap();
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["event", "installId", "os", "sessionId", "version"]);
        assert_eq!(object["event"], "heartbeat");
        assert_eq!(object["os"], std::env::consts::OS);
        assert_eq!(object["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(
            Uuid::parse_str(object["installId"].as_str().unwrap())
                .unwrap()
                .get_version_num(),
            4
        );
    }
}
