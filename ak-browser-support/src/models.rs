use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Deserialize, Clone)]
pub(crate) struct Message {
    pub version: String,
    path: String,
    id: String,

    pub profile: String,
    pub data: HashMap<String, Value>,
}

#[cfg(test)]
impl Message {
    pub fn test_msg() -> Message {
        return Message {
            version: "1".to_string(),
            path: "".to_string(),
            id: "foo".to_string(),
            profile: "".to_string(),
            data: HashMap::new(),
        };
    }
}

impl Message {
    pub(crate) fn route_path(&self) -> String {
        self.path.clone()
    }

    pub(crate) fn message_id(&self) -> String {
        self.id.clone()
    }
}

#[derive(Serialize, Clone)]
pub(crate) struct Response {
    pub data: HashMap<String, Value>,
    successful: bool,
    response_to: String,
}

impl Response {
    pub(crate) fn in_response_to(m: &Message) -> Self {
        Self {
            data: HashMap::new(),
            response_to: m.message_id(),
            successful: true,
        }
    }

    pub(crate) fn error_response(m: &Message, e: String) -> Self {
        Self {
            data: HashMap::from([("error".to_owned(), Value::String(e))]),
            successful: false,
            response_to: m.message_id(),
        }
    }
}
