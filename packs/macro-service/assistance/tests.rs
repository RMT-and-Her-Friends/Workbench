use super::*;
fn record() -> Value {
    json!({"events":[{"index":1,"action":"move","source":"screen","gapMs":0},
        {"index":2,"action":"click","source":"screen","gapMs":30}],
        "candidates":[{"id":"A","kind":"trim","title":"移除移动","start":1,"end":1},
        {"id":"B","kind":"combine","title":"合并","start":1,"end":2}]})
}
fn failure() -> Value {
    json!({"scope":"window","error":"定位失败","methods":[{"type":"text"}],
        "candidates":[{"id":"C1","title":"确定"}]})
}
fn editing() -> Value {
    json!({"mode":"edit","instruction":"调短时间",
        "steps":[{"index":1,"order":"2.A1","action":"p/s/wait"}],
        "catalog":[{"action":"p/s/wait","title":"等待","fields":{"ms":{"type":"integer"}},"results":[]}]})
}
#[test]
fn data_only_requests_drop_no_unknown_fields_or_unselected_images_silently() {
    for (purpose, payload) in [
        (Purpose::Edit, editing()),
        (Purpose::Organize, record()),
        (Purpose::Repair, failure()),
    ] {
        let review = Review::new(purpose, payload.clone(), vec![]).unwrap();
        assert_eq!(review.context(), &payload);
        let mut forged = payload.clone();
        forged["library"] = json!({"items":[]});
        assert!(Review::new(purpose, forged, vec![]).is_err());
        assert!(Review::new(purpose, payload, vec![json!({"index":3,"image":"x"})]).is_err());
    }
    let mut request = editing();
    request["steps"][0]["definition"] = json!("not a selected field");
    assert!(Review::new(Purpose::Edit, request, vec![]).is_err());
    let mut request = record();
    request["events"][0]["args"] = json!({"private":"unselected"});
    assert!(Review::new(Purpose::Organize, request, vec![]).is_err());
}

#[test]
fn reference_inspection_never_includes_assignments_or_arguments() {
    let base = json!({"mode":"inspect","instruction":"","steps":[
        {"index":1,"order":"1","action":"p/s/wait","saveAs":"result"},
        {"index":2,"order":"2","action":"variable","op":"set"}
    ],"catalog":[],"relations":{"variables":[],"calls":[],"callers":[]}});
    assert!(Review::new(Purpose::Edit, base.clone(), vec![]).is_ok());
    for (index, field) in [(0usize, "args"), (1, "value")] {
        let mut next = base.clone();
        next["steps"][index][field] = json!({"private":"omitted"});
        assert!(Review::new(Purpose::Edit, next, vec![]).is_err());
    }
}

#[test]
fn only_an_approved_subset_of_actual_nonoverlapping_candidates_is_applied() {
    let review = Review::new(Purpose::Organize, record(), vec![]).unwrap();
    let response = |ids: &[&str]| json!({"summary":"检查","suggestions":ids.iter().map(|id|json!({"id":id,"reason":"说明"})).collect::<Vec<_>>()});
    assert!(review.check(&response(&["A", "A"])).is_err());
    assert!(review.check(&response(&["C"])).is_err());
    let all = response(&["B", "A"]);
    review.check(&all).unwrap();
    assert!(review.select(&all, &json!(["A", "B"])).is_err());
    assert!(review.select(&response(&["B"]), &json!(["A"])).is_err());
    assert_eq!(
        review.select(&all, &json!(["B"])).unwrap(),
        json!({"recording":[{"id":"B","start":1,"end":2}]})
    );
    assert_eq!(
        review.select(&all, &json!(["A"])).unwrap(),
        json!({"recording":[{"id":"A","start":1,"end":1},{"index":2}]})
    );
    let mut skipped = record();
    skipped["events"][1]["index"] = json!(3);
    skipped["candidates"][1]["end"] = json!(3);
    assert!(Review::new(Purpose::Organize, skipped, vec![]).is_err());
    assert!(
        review
            .check(&json!({"summary":"整理","suggestions":[],"run":true}))
            .is_err()
    );
}

#[test]
fn repair_supplies_a_single_locator_and_never_a_retry_or_execution_decision() {
    let review = Review::new(Purpose::Repair, failure(), vec![]).unwrap();
    let one = json!({"summary":"定位","suggestions":[{"id":"C1","reason":"候选"},{"text":"下一步","reason":"文字"}]});
    review.check(&one).unwrap();
    assert_eq!(
        review.select(&one, &json!([1])).unwrap(),
        json!({"id":"C1"})
    );
    assert_eq!(
        review.select(&one, &json!([2])).unwrap(),
        json!({"text":"下一步"})
    );
    for bad in [json!([0]), json!([1, 2]), json!(["C1"]), json!([3])] {
        assert!(review.select(&one, &bad).is_err())
    }
    for bad in [
        json!({"id":"C3"}),
        json!({"text":"a\n"}),
        json!({"text":"x","id":"C1"}),
        json!({"id":"C1","retry":true}),
    ] {
        let mut copy = one.clone();
        copy["suggestions"][0] = bad;
        copy["suggestions"][0]["reason"] = json!("test");
        assert!(review.check(&copy).is_err());
    }
}

#[test]
fn edit_is_constrained_to_selected_positions_and_declared_writable_fields() {
    let review = Review::new(Purpose::Edit, editing(), vec![]).unwrap();
    let response = |v| json!({"summary":"缩短等待","changes":[v]});
    let good = response(json!({"index":1,"args":{"ms":10}}));
    review.check(&good).unwrap();
    assert_eq!(
        review.select(&good, &json!([1])).unwrap(),
        json!({"changes":[{"index":1,"args":{"ms":10}}]})
    );
    for args in [
        json!({"index":1,"args":{"ms":10},"saveAs":"secret"}),
        json!({"index":2,"args":{"ms":10}}),
        json!({"index":1,"args":{"op":"run"}}),
        json!({"index":1,"value":42}),
        json!({"index":1,"args":{"ms":{"constructor":"reserved"}}}),
    ] {
        assert!(review.check(&response(args)).is_err())
    }
}

fn advisor(purpose: Purpose) -> Value {
    json!({"grantId":"g-active","plugin":"independent","group":"external","title":"本地","localOnly":true,
        "readOnly":true,"approval":false,"parameters":{"properties":{"context":{"type":"object"}}},
        "metadata":{"local.rmt.macro-assistance.v1":{"purpose":purpose}}})
}
#[test]
fn independent_local_providers_are_narrow_rechecked_and_data_only() {
    use std::sync::{Arc, atomic::AtomicBool};
    for purpose in [Purpose::Edit, Purpose::Organize, Purpose::Repair] {
        let spec = advisor(purpose);
        assert!(local::provider(purpose, &spec));
        for (field, value) in [
            ("group", json!("system")),
            ("localOnly", json!(false)),
            ("readOnly", json!(false)),
            ("approval", json!(true)),
            ("blocked", json!(true)),
            ("grantId", Value::Null),
            ("parameters", json!({})),
            (
                "metadata",
                json!({"local.rmt.flows.v1":{},"local.rmt.macro-assistance.v1":{"purpose":purpose}}),
            ),
        ] {
            let mut changed = spec.clone();
            changed[field] = value;
            assert!(!local::provider(purpose, &changed), "{field}");
        }
    }
    let mut legacy = advisor(Purpose::Edit);
    legacy["metadata"] =
        json!({"local.rmt.actions.v1":{"macro":true,"recording":{"mode":"organize"}}});
    assert!(local::provider(Purpose::Organize, &legacy));
    assert!(!local::provider(Purpose::Edit, &legacy));
    assert!(!local::provider(Purpose::Repair, &legacy));
    legacy["metadata"] = json!({"local.rmt.actions.v1":{"macro":true,"repair":{"mode":"suggest"}}});
    assert!(local::provider(Purpose::Repair, &legacy));
    let review = Review::new(Purpose::Edit, editing(), vec![]).unwrap();
    let entry = || crate::domain::Entry {
        spec: advisor(Purpose::Edit),
        remember: None,
        invoke: Arc::new(|args, _| {
            assert_eq!(json!(args), json!({"context":editing()}));
            Ok(json!({"text":"{\"summary\":\"已检查\"}"}))
        }),
    };
    let run = |id: &str, cancel: bool| {
        local::suggest(&review, vec![entry()], id, &AtomicBool::new(cancel))
    };
    assert_eq!(run("g-active", false).unwrap(), json!({"summary":"已检查"}));
    assert!(run("g-retired", false).is_err());
    assert!(run("g-active", true).is_err());
}
#[test]
fn drafts_require_declared_branches_and_cannot_supply_execution_identity() {
    let mut context = editing();
    context["steps"] = json!([]);
    context["mode"] = json!("draft");
    context["catalog"][0]["branches"] = json!(["body"]);
    let review = Review::new(Purpose::Edit, context, vec![]).unwrap();
    let good = json!({"summary":"新增","steps":[{"action":"p/s/wait","args":{},"branches":{"body":[{"action":"return","value":null}]}}]});
    review.check(&good).unwrap();
    assert!(review.select(&good, &json!([2])).is_err());
    for (key, val) in [
        ("definition", json!("malicious")),
        ("id", json!("new")),
        ("branches", json!({"other":[]})),
        ("args", json!({"_flow":"execute"})),
        ("saveAs", json!("a.b")),
        ("args", json!({"ms":{"$var":"x..y"}})),
    ] {
        let mut bad = good.clone();
        bad["steps"][0][key] = val;
        assert!(review.check(&bad).is_err(), "{key}");
    }
    let mut over = good.clone();
    over["steps"] = json!(vec![json!({"action":"return","value":null}); 65]);
    assert!(review.check(&over).is_err());
}

fn action() -> Value {
    json!({"name":"wait","plugin":"p","server":"s","rawName":"wait","title":"等待","macro":{},
        "macroDefinition":"saved-1","definition":"stamp-1","group":"external","blocked":false,
        "parameters":{"type":"object","properties":{"ms":{"type":"integer","default":50}},"required":["ms"]}})
}
#[test]
fn only_current_tools_can_materialize_nodes_and_only_approved_fields_are_replaced() {
    use super::editor::Editor;
    let mut spec = action();
    let mut context = editing();
    context["steps"][0]["order"] = json!("1");
    context["catalog"][0]["required"] = json!(["ms"]);
    let item = json!({"kind":"macro","id":"a","steps":[{"kind":"tool","id":"step","plugin":"p","server":"s",
        "rawName":"wait","definition":"saved-1","args":{"ms":80},"saveAs":"untouched"}]});
    let mut working = json!({"macroId":"a","revision":"r","targets":["step"]});
    let one = |v: &Value| Editor::bind(&context, &working, &item, std::slice::from_ref(v));
    let edit = one(&spec).unwrap();
    let patch = json!({"changes":[{"index":1,"args":{"ms":10}}]});
    let changed = edit.apply(&patch, "review").unwrap();
    assert_eq!(
        changed,
        json!({"replacements":[{"index":1,"id":"step","field":"args","value":{"ms":10}}]})
    );
    assert!(
        edit.apply(
            &json!({"changes":[{"index":1,"args":{"ms":"wrong"}}]}),
            "review"
        )
        .is_err()
    );
    spec["macroDefinition"] = json!("changed");
    assert!(one(&spec).is_err());
    spec = action();
    spec["blocked"] = json!(true);
    assert!(one(&spec).is_err());
    working["targets"][0] = json!("other");
    assert!(Editor::bind(&context, &working, &item, &[action()]).is_err());
    context["mode"] = json!("draft");
    context["steps"] = json!([]);
    working["targets"] = json!([]);
    let draft = Editor::bind(&context, &working, &item, &[action()]).unwrap();
    let plan = draft
        .apply(
            &json!({"steps":[{"action":"p/s/wait","args":{}}]}),
            "review",
        )
        .unwrap();
    assert_eq!(plan["append"][0]["definition"], "saved-1");
    assert_eq!(plan["append"][0]["args"], json!({"ms":50}));
    assert_eq!(plan["append"][0]["rawName"], "wait");
    assert_ne!(plan["append"][0]["id"], "step");
    assert!(plan["append"][0]["id"].is_string());
}

#[test]
fn reference_and_parameter_overrides_never_release_omitted_or_mismatched_content() {
    use super::editor::Editor;
    let mut context = editing();
    let mut spec = action();
    spec["parameters"]
        .as_object_mut()
        .unwrap()
        .remove("required");
    context["steps"][0]["order"] = json!("2");
    let item = json!({"id":"a","kind":"macro","steps":[{"id":"one","kind":"variable","op":"set","name":"私有","scope":"macro","value":9},
        {"kind":"tool","id":"two","plugin":"p","server":"s","rawName":"wait","definition":"saved-1","args":{"ms":10}}]});
    let working = json!({"macroId":"a","revision":"r","targets":["two"]});
    let check = |ctx: &Value| Editor::bind(ctx, &working, &item, &[spec.clone()]).is_ok();
    assert!(check(&context));
    context["steps"][0]["args"] = json!({"ms":900});
    assert!(!check(&context));
    context["steps"][0]["args"] = json!({"ms":10});
    assert!(check(&context));
    context["catalog"][0]["fields"]["ms"]["type"] = json!("object");
    assert!(!check(&context));
}

#[test]
fn defaults_follow_the_initial_form_and_explicit_incompatible_fields_are_rejected() {
    let mut spec = action();
    spec["parameters"] = json!({"required":["mode"],"properties":{
        "mode":{"type":"string","enum":["wait","skip"],"default":"wait"},"ms":{"type":"integer","default":10,"minimum":0}
    }});
    spec["macro"] = json!({"fieldWhen":{"ms":{"field":"mode","values":["wait"]}}});
    let args = |changes| catalog::arguments(&spec, None, &changes);
    for (supplied, expected) in [
        (json!({"mode":"wait"}), json!({"mode":"wait","ms":10})),
        (json!({"mode":"skip"}), json!({"mode":"skip"})),
        (json!({"mode":"wait","ms":0}), json!({"mode":"wait","ms":0})),
        (
            json!({"mode":{"$var":"动作"}}),
            json!({"mode":{"$var":"动作"}}),
        ),
    ] {
        assert_eq!(args(supplied).unwrap(), expected);
    }
    assert!(args(json!({"mode":"skip","ms":10})).is_err());
    assert!(args(json!({"mode":"wait","ms":-1})).is_err());
}

#[test]
fn action_components_and_literal_escape_sequences_remain_distinct() {
    let mut one = action();
    one["rawName"] = json!("worker/wait");
    let mut two = action();
    two["server"] = json!("s/worker");
    let mut literal = action();
    literal["rawName"] = json!("worker%2Fwait");
    assert_eq!(catalog::key(&one).unwrap(), "p/s/worker%2Fwait");
    assert_eq!(catalog::key(&two).unwrap(), "p/s%2Fworker/wait");
    assert_eq!(catalog::key(&literal).unwrap(), "p/s/worker%252Fwait");
}

#[test]
fn a_recording_screenshot_must_belong_to_one_selected_event_and_cannot_go_to_a_local_advisor() {
    use base64::prelude::*;
    let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let frame = json!({"index":1,"image":png});
    let recorded = |frames| Review::new(Purpose::Organize, record(), frames);
    let review = recorded(vec![frame.clone()]).unwrap();
    let broken = format!(
        "data:image/png;base64,{}",
        BASE64_STANDARD.encode(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\0IEND\xaeB\x60\x82")
    );
    assert!(recorded(vec![json!({"index":1,"image":broken})]).is_err());
    let stop = std::sync::atomic::AtomicBool::new(false);
    assert!(
        local::suggest(&review, vec![], "active", &stop)
            .unwrap_err()
            .contains("截图")
    );
    assert!(recorded(vec![frame.clone(), frame]).is_err());
    assert!(recorded(vec![json!({"index":3,"image":png})]).is_err());
    assert!(recorded(vec![json!({"index":1,"image":"https://invalid/"})]).is_err());
}
