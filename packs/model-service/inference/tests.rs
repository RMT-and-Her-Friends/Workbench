use super::*;
fn request() -> Value {
    json!({"operationId":"e3bf7d54-1e2a-4388-991d-66d49ce32be7",
    "target":{"connection":"03db6247-6fc1-41cf-b81f-2804caf56da8","base":"http://localhost:8123","model":"main","images":false,"tools":false,"recipient":"opaque","revision":"bound"},
    "messages":[{"role":"user","text":"one"}]})
}
fn prepared(p: Value) -> Result<Payload, String> {
    let request = Inference::parse(p)?;
    request.prepare(&AtomicBool::new(false))
}
#[test]
fn a_plain_generation_needs_neither_tools_nor_a_conversation() {
    let body = prepared(request()).unwrap();
    assert_eq!(body.messages, vec![json!({"role":"user","content":"one"})]);
    assert!(body.tools.is_empty());
    for field in [
        "token", "apiKey", "base", "history", "task", "skills", "owner",
    ] {
        let mut changed = request();
        changed[field] = json!("not accepted");
        assert!(prepared(changed).is_err());
    }
}
#[test]
fn unsupported_inputs_and_arbitrary_urls_are_never_silently_sent_or_dropped() {
    let mut req = request();
    req["messages"][0]["images"] = json!(["https://example.invalid/source"]);
    assert!(prepared(req.clone()).is_err());
    req["target"]["images"] = json!(true);
    assert!(prepared(req.clone()).is_err());
    req["messages"][0]["images"] = json!(["data:image/png;base64,iVBORw0KGgo="]);
    assert!(prepared(req).is_err());
    let mut req = request();
    req["tools"] = json!([{"name":"score","description":"test","parameters":{"type":"object"}}]);
    assert!(prepared(req.clone()).is_err());
    req["target"]["tools"] = json!(true);
    let body = prepared(req.clone()).unwrap();
    assert_eq!(body.tools[0]["function"]["name"], "score");
    let duplicate = req["tools"][0].clone();
    req["tools"].as_array_mut().unwrap().push(duplicate);
    assert!(prepared(req).is_err());
}
#[test]
fn a_result_must_match_one_requested_call_and_no_input_can_send_remote_content() {
    let mut req = request();
    req["target"]["tools"] = json!(true);
    let follow = json!({"role":"tool","text":"done","callId":"job"});
    req["messages"].as_array_mut().unwrap().push(follow.clone());
    assert!(prepared(req.clone()).is_err());
    req["messages"][1] = json!({"role":"assistant","text":"","calls":[{"name":"score","id":"job","arguments":"{}"}]});
    assert!(prepared(req.clone()).is_err());
    req["messages"].as_array_mut().unwrap().push(follow.clone());
    let body = prepared(req.clone()).unwrap();
    assert_eq!(
        body.messages[1]["tool_calls"][0]["function"]["arguments"],
        "{}"
    );
    assert_eq!(body.messages[2]["tool_call_id"], "job");
    req["messages"].as_array_mut().unwrap().push(follow);
    assert!(prepared(req).is_err());
}
