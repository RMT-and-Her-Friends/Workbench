use super::*;

fn contract() -> Value {
    json!({"contractId":"example/v2","requires":["b","a"],"operations":{
        "save":{"write":true,"params":{"type":"object","required":["item","label"],
          "properties":{"item":{"type":"array","items":{"type":"integer"}},"label":{"type":"string"}}}},
        "select":{"picker":"file"},"export":{"optional":true}}})
}

fn ready() -> Value {
    json!({"api":1,"service":"example","version":2,"op":"ready",
        "registration":registration(&contract(),&["save"],&[]).unwrap()})
}

#[test]
fn missing_optional_and_legacy_are_distinct() {
    let c = contract();
    let r = negotiate("example", 2, &c, &ready()).unwrap();
    assert!(r.verified());
    assert!(r.supports("save", &c["operations"]["save"]));
    assert!(!r.supports("export", &c["operations"]["export"]));
    assert_eq!(
        r.supports("select", &c["operations"]["select"]),
        cfg!(windows)
    );
    let old = json!({"api":1,"op":"ready","service":"example"});
    assert!(
        !negotiate("example", 2, &Value::Null, &old)
            .unwrap()
            .verified()
    );
    assert!(negotiate("example", 2, &c, &old).is_err());
}

#[test]
fn reject_before_dispatch_even_if_version_or_digest_alone_would_match() {
    let c = contract();
    for (pointer, value, reason) in [
        ("/version", json!(3), "v2"),
        ("/registration/contractId", json!("other"), "标识"),
        ("/registration/digest", json!("other"), "摘要"),
        ("/registration/methods", json!(["export"]), "example.save"),
        ("/registration/methods", json!(["save", "save"]), "重复"),
        ("/registration/methods", json!(["save", "select"]), "宿主"),
        ("/registration/methods", json!(["save", "other"]), "未声明"),
    ] {
        let mut r = ready();
        *r.pointer_mut(pointer).unwrap() = value;
        assert!(
            negotiate("example", 2, &c, &r)
                .unwrap_err()
                .contains(reason)
        );
    }
    let mut c = c;
    c["resume"] = json!(true);
    let mut r = ready();
    r["registration"]["digest"] = json!(digest(&c));
    assert!(
        negotiate("example", 2, &c, &r)
            .unwrap_err()
            .contains("runtime.resume")
    );
}

#[test]
fn signatures_ignore_order_and_labels_but_retain_structure() {
    let mut c = contract();
    let expected = digest(&c);
    c["requires"] = json!(["a", "b"]);
    c["operations"]["save"]["params"]["required"] = json!(["label", "item"]);
    c["operations"]["save"]["itemLabel"] = json!("标签");
    assert_eq!(digest(&c), expected);
    c["operations"]["save"]["params"]["properties"]["item"]["items"]["type"] = json!("number");
    assert_ne!(digest(&c), expected);
}

#[test]
fn schema_rejects_unimplemented_vocabulary_and_errors_never_include_payload() {
    let mut c = contract();
    let shape = &c["operations"]["save"]["params"];
    check(shape, &json!({"label":"ok","item":[1,2],"future":true})).unwrap();
    let bad = check(shape, &json!({"label":"ok","item":[1,"private"]})).unwrap_err();
    assert!(bad.contains("item") && !bad.contains("private"));
    assert!(
        check(shape, &json!({"item":[]}))
            .unwrap_err()
            .contains("label")
    );
    for shape in [
        json!({"type":"string","pattern":"a"}),
        json!({"type":"integer","items":{}}),
        json!({"type":"string","enum":["a","a"]}),
        json!({"type":"object","required":["absent"]}),
    ] {
        c["operations"]["save"]["params"] = shape;
        assert!(validate(&c).is_err());
    }
}

#[test]
fn bounded_alternatives_are_checked_and_match_the_node_digest() {
    let mut c = json!({"contractId":"sample/v1","operations":{"lookup":{"result":{"anyOf":[{"type":"object","maxProperties":0},{"type":"string","enum":["yes","no"]},{"type":"null"}]}}}});
    validate(&c).unwrap();
    let expected = "cbeee998d014a43547fc90e2268aef9a298a8255f9d3f233a174ad6fab542026";
    assert_eq!(digest(&c), expected);
    let shape = &mut c["operations"]["lookup"]["result"];
    for good in [json!({}), json!("yes"), Value::Null] {
        check(shape, &good).unwrap();
    }
    for bad in [json!({"private":"secret"}), json!("private"), json!([])] {
        assert!(!check(shape, &bad).unwrap_err().contains("private"));
    }
    shape["anyOf"][1]["enum"] = json!(["no", "yes"]);
    shape["anyOf"].as_array_mut().unwrap().reverse();
    assert_eq!(digest(&c), expected);
    for bad in [
        json!({"type":"object","maxProperties":-1}),
        json!({"type":"object","maxProperties":129}),
        json!({"type":"object","properties":{"x":{"type":"string"}},"required":["x"],"maxProperties":0}),
        json!({"anyOf":[{"type":"null"}]}),
        json!({"anyOf":[{"type":"number"},{"type":"number"}]}),
        json!({"anyOf":[{"type":"string"},null]}),
        json!({"anyOf":[{"type":"string"},{"type":"null"}],"type":"string"}),
        json!({"anyOf":vec![json!({"type":"null"});9]}),
    ] {
        c["operations"]["lookup"]["result"] = bad;
        assert!(validate(&c).is_err());
    }
}

#[test]
fn publisher_is_part_of_registration_and_cannot_claim_an_unqualified_authority() {
    let mut c = contract();
    for invalid in [
        "",
        "Sample.lab",
        ".sample",
        "bad..lab",
        "-bad",
        "sample-",
        "a/b",
    ] {
        c["publisher"] = json!(invalid);
        assert!(validate(&c).is_err(), "{invalid}");
    }
    assert!(validate(&json!({"publisher":"sample.lab"})).is_err());
    c["publisher"] = json!("sample.lab");
    validate(&c).unwrap();
    let mut advertised = ready();
    advertised["registration"] = registration(&c, &["save"], &[]).unwrap();
    negotiate("example", 2, &c, &advertised).unwrap();
    assert!(negotiate("example", 2, &c, &ready()).is_err());
    c["publisher"] = json!("other.lab");
    assert!(negotiate("example", 2, &c, &advertised).is_err());
    c["operations"]["save"]["runAuthority"] = json!("old");
    assert!(validate(&c).is_err());
    c.as_object_mut().unwrap().remove("publisher");
    validate(&c).unwrap();
}

#[test]
fn draining_while_busy_requires_an_explicit_negotiated_hook() {
    let mut c = contract();
    c["drain"] = json!(true);
    assert_ne!(digest(&contract()), digest(&c));
    let mut r = ready();
    r["registration"] = registration(&c, &["save"], &["quiesce"]).unwrap();
    assert!(
        negotiate("example", 2, &c, &r)
            .err()
            .unwrap()
            .contains("runtime.drain")
    );
    r["registration"] = registration(&c, &["save"], &["drain"]).unwrap();
    negotiate("example", 2, &c, &r).unwrap();
    assert!(validate(&json!({"drain":true})).is_err());
    c["drain"] = json!("yes");
    assert!(validate(&c).is_err());
}

#[test]
fn a_follow_up_requires_a_matching_origin_and_a_required_typed_task_key() {
    let mut spec = json!({"contractId":"meters", "operations":{
        "start":{"task":{"opens":"export"}},
        "confirm":{"task":{"continues":"export","field":"job"},
            "params":{"type":"object","required":["job"],"properties":{"job":{"type":"string"}}}}
    }});
    validate(&spec).unwrap();
    let original = digest(&spec);
    for change in [
        json!({"continues":"another","field":"job"}),
        json!({"continues":"export","field":"not_required"}),
        json!({"opens":"export","continues":"export","field":"job"}),
        json!({"continues":"export","field":"job","allowOthers":true}),
        json!(null),
    ] {
        let mut bad = spec.clone();
        bad["operations"]["confirm"]["task"] = change;
        assert!(validate(&bad).is_err(), "{bad}");
        assert_ne!(digest(&bad), original);
    }
    let mut bad = spec.clone();
    bad["operations"]["confirm"]["params"]["properties"]["job"]["type"] = json!("integer");
    assert!(validate(&bad).is_err());
    bad["operations"]["confirm"]["params"]["properties"]["job"]["type"] = json!("string");
    bad["operations"]["confirm"]["params"]["required"] = json!([]);
    assert!(validate(&bad).is_err());
    let mut bad = spec.clone();
    bad["operations"]["start"]["task"] = json!({"opens":"export","field":"job"});
    assert!(validate(&bad).is_err());
    spec.as_object_mut().unwrap().remove("contractId");
    assert!(validate(&spec).is_err());
}

#[test]
fn only_an_explicit_narrow_request_can_take_over_a_task() {
    let spec = json!({"contractId":"meters","requires":["meter.read"],"operations":{
        "start":{"task":{"opens":"export"}},
        "inspect":{"task":{"continues":"export","field":"job"},
            "params":{"type":"object","required":["job"],"properties":{"job":{"type":"string"}}}},
        "take":{"task":{"takesOver":"export","field":"job"},"write":true,"requires":["meter.take"],
            "params":{"type":"object","required":["job"],"maxProperties":1,"properties":{"job":{"type":"string"}}},
            "result":{"type":"string"}}
    }});
    validate(&spec).unwrap();
    let mut copy = spec.clone();
    copy["operations"]
        .as_object_mut()
        .unwrap()
        .remove("inspect");
    assert!(
        validate(&copy).is_err(),
        "there is no interaction to transfer"
    );
    for key in ["write", "requires", "result"] {
        let mut invalid = spec.clone();
        invalid["operations"]["take"]
            .as_object_mut()
            .unwrap()
            .remove(key);
        assert!(validate(&invalid).is_err(), "{key}");
    }
    for (key, value) in [
        ("task", json!({"takesOver":"other","field":"job"})),
        (
            "task",
            json!({"takesOver":"export","field":"job","continues":"export"}),
        ),
        ("requires", json!([])),
        ("requires", json!(["meter.read"])),
        ("write", json!(false)),
        ("approval", json!({"kind":"action"})),
        ("delegation", json!({})),
        ("params", spec["operations"]["inspect"]["params"].clone()),
    ] {
        let mut invalid = spec.clone();
        invalid["operations"]["take"][key] = value;
        assert!(validate(&invalid).is_err(), "{invalid}");
    }
}
