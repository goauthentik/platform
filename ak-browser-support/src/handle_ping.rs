use crate::{
    models::{Message, Response},
    path_handler::PathHandler,
};

impl PathHandler {
    pub(crate) fn handle_ping(msg: &Message) -> Response {
        let mut res = Response::in_response_to(msg);
        res.data.insert(
            "ping".to_owned(),
            serde_json::Value::String("pong".to_owned()),
        );
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ping() {
        let res = PathHandler::handle_ping(&Message::test_msg());
        assert_eq!(res.data.get("ping").unwrap().as_str().unwrap(), "pong");
    }
}
