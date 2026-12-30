//! A producer proposes a new business credential without changing ownership.
//! Only the host can install its interaction after user and producer consent.
use super::*;

const SERVER: &str = r#"
import {serve} from './service.mjs'
import {randomUUID} from 'node:crypto'
await serve('meter',1,ctx=>{
    let count=0,attempts=0,mode='allow',resume
    const tickets=new Map()
    // A broken provider may acknowledge a different offer even when the
    // returned business value itself satisfies the declared contract.
    const write=process.stdout.write.bind(process.stdout)
    process.stdout.write=line=>{
        const frame=JSON.parse(line)
        if(mode==='unrelated'&&frame.acceptedHandover){
            frame.acceptedHandover='not-the-offer'
            return write(JSON.stringify(frame)+'\n')
        }
        return write(line)
    }
    ctx.on('drain',()=>true)
    ctx.register('read',()=>[attempts,count])
    ctx.register('set',p=>{mode=p.mode;resume?.()})
    ctx.register('start',async(_,{admitTask})=>{
        const job=await admitTask({id:'same',name:'Sample job',stop(){}})
        return job.taskId
    })
    ctx.register('inspect',({job},{task})=>{
        if(task.taskId!==job)throw Error('mismatch')
        if(!tickets.has(task.interaction))tickets.set(task.interaction,randomUUID())
        return tickets.get(task.interaction)
    })
    ctx.register('answer',({job,seal},{task})=>{
        if(task.taskId!==job||!seal||tickets.get(task.interaction)!==seal)throw Error('wrong seal')
        return ++count
    })
    ctx.register('take',async({job},{task,handover})=>{
        attempts++
        if(job!==task.taskId||!handover||handover.to.name===handover.from.name)throw Error('wrong offer')
        const seal=randomUUID()
        tickets.set(handover.id,seal)
        if(mode==='deny')throw Error('not pending')
        if(mode==='malformed')return handover.accept(42)
        if(mode==='hold')await new Promise(resolve=>{resume=resolve})
        return handover.accept(seal)
    })
})
"#;

fn session(home: &Home) -> Session {
    let dir = package(
        home,
        "studio",
        json!({
            "requires":{"runtime":{"node":">=22"},"capabilities":[
                "services.bindings.v1","services.drain.v1","tasks.admission.v1","tasks.continuation.v1","tasks.handover.v1"]},
            "runtimeService":{"api":1,"provides":{"meter":1},"script":"server.mjs","taskSource":"sample",
                "contract":{"publisher":"sample.lab","contractId":"meter","requires":["meter.read"],"drain":true,
                    "operations":{"read":{},"set":{},"start":{"task":{"opens":"sample"}},
                    "inspect":{"task":{"continues":"sample","field":"job"},
                        "params":{"type":"object","required":["job"],"properties":{"job":{"type":"string"}}}},
                    "answer":{"write":true,"task":{"continues":"sample","field":"job"},
                        "params":{"type":"object","required":["job","seal"],"properties":{"job":{"type":"string"},"seal":{"type":"string"}}}},
                    "take":{"write":true,"task":{"takesOver":"sample","field":"job"},"requires":["meter.take"],
                        "params":{"type":"object","required":["job"],"maxProperties":1,"properties":{"job":{"type":"string"}}},
                        "result":{"type":"string"}}}}}
        }),
    );
    fs::write(dir.join("server.mjs"), SERVER).unwrap();
    fs::write(
        dir.join("service.mjs"),
        include_str!("../../../../../../../sdk/service.mjs"),
    )
    .unwrap();
    for name in ["left", "right", "third", "viewer", "plain"] {
        let permissions = match name {
            "viewer" => json!(["meter.read"]),
            _ => json!(["meter.read", "meter.take"]),
        };
        let consumer = package(
            home,
            name,
            json!({
                "requires":{"capabilities":["services.bindings.v1","tasks.handover.v1"]},
                "frontend":{"api":1,"permissions":(if name=="plain" {json!([])} else {json!(["tasks.handover"])}),"views":["titlebar"],"requiresServices":{"meter":1},
                    "serviceContracts":{"meter":{"publisher":"sample.lab","contractId":"meter"}},
                    "servicePermissions":{"meter":permissions},"requiredOperations":{"meter":["read"]}}
            }),
        );
        fs::write(consumer.join("main.js"), "export function activate() {}").unwrap();
    }
    Session::connect(home, &["left", "right", "third", "viewer", "plain"])
}

impl Session {
    fn prepare(&mut self, client: &str, op: &str, params: Value) -> (Request, services::Admission) {
        let mut req = self.call(client, op, params);
        self.desk.seq += 1;
        req.id = self.desk.seq;
        let (admission, _) = self.desk.gateway.admit(&mut req).unwrap();
        (req, admission)
    }
    fn offer(&mut self, client: &str, job: &Value) -> (Request, services::Admission) {
        let (req, mut offer) = self.prepare(client, "take", json!({"job":job}));
        let prompt = offer.handover_text().unwrap();
        assert!(prompt.contains(job.as_str().unwrap()) && prompt.contains(client));
        assert!(
            prompt.contains("studio") && prompt.contains("sample") && prompt.contains("answer")
        );
        offer.approve_handover();
        (req, offer)
    }
    fn send(&mut self, (req, admission): (Request, services::Admission)) -> Value {
        self.desk.hub.route(&req, admission);
        let answer = reply(&mut self.desk);
        assert_eq!(answer["id"], req.id);
        answer
    }
    fn gain(&mut self, client: &str, job: &Value) -> Value {
        let request = self.offer(client, job);
        let result = self.send(request);
        assert!(result["value"].is_string(), "{result}");
        assert!(result.get("acceptedHandover").is_none());
        result["value"].clone()
    }
    fn unqualified(&mut self, client: &str, op: &str, params: Value) {
        let mut req = self.call(client, op, params);
        assert!(self.desk.gateway.admit(&mut req).is_err());
    }
}

#[test]
fn approval_and_a_valid_producer_proposal_are_both_necessary_to_change_the_holder() {
    let home = home();
    let mut s = session(&home);
    let job = s.request("start", json!({}));
    let params = json!({"job":job});
    let original = s.request("inspect", params.clone());
    for client in ["viewer", "plain", "left"] {
        s.unqualified(client, "take", params.clone());
    }
    s.unqualified("right", "inspect", params.clone());
    s.unqualified("right", "take", json!({"job":job,"approved":true}));
    let mut fake = s.call("right", "take", params.clone());
    fake.params["approved"] = json!(true);
    fake.params["handover"] = json!(true);
    let (admission, _) = s.desk.gateway.admit(&mut fake).unwrap();
    assert_eq!(s.send((fake, admission))["error"]["code"], "notDispatched");
    assert_eq!(s.request("read", json!({})), json!([0, 0]));
    for mode in ["deny", "malformed"] {
        s.request("set", json!({"mode":mode}));
        let offer = s.offer("right", &job);
        let denied = s.send(offer);
        assert!(denied.get("error").is_some(), "{denied}");
        assert_eq!(s.request("inspect", params.clone()), original);
        s.unqualified("right", "inspect", params.clone());
    }
    let unknown = s.desk.diagnostic("studio")["health"]["unknownWrites"]
        .as_u64()
        .unwrap();
    s.request("set", json!({"mode":"unrelated"}));
    let offer = s.offer("right", &job);
    let invalid = s.send(offer);
    assert_eq!(invalid["error"]["code"], "writeUnknown", "{invalid}");
    assert!(invalid.get("value").is_none());
    assert_eq!(
        s.desk.diagnostic("studio")["health"]["unknownWrites"],
        unknown + 1
    );
    assert_eq!(s.request("inspect", params.clone()), original);
    s.unqualified("right", "inspect", params.clone());
    s.request("set", json!({"mode":"allow"}));
    let stale = s.prepare("left", "answer", json!({"job":job,"seal":original}));
    let competing = s.offer("third", &job);
    let next = s.gain("right", &job);
    assert_ne!(next, original);
    assert_eq!(s.send(competing)["error"]["code"], "notDispatched");
    s.unqualified("left", "inspect", params.clone());
    s.unqualified("third", "inspect", params.clone());
    s.ext.reload(None).unwrap();
    assert_eq!(
        s.desk.read(s.call("right", "inspect", params.clone())),
        next
    );
    assert!(
        s.desk
            .issue(s.call("right", "answer", json!({"job":job,"seal":original})))
            .get("error")
            .is_some()
    );
    assert_eq!(
        s.desk
            .read(s.call("right", "answer", json!({"job":job,"seal":next}))),
        1
    );
    let last = s.gain("left", &job);
    assert_ne!(last, next);
    assert_ne!(last, original);
    assert_eq!(s.send(stale)["error"]["code"], "notDispatched");
    assert_eq!(s.request("read", json!({})), json!([5, 1]));
    assert_eq!(s.request("inspect", params), last);
    let snapshot = s
        .ledger
        .handle(request(2, "tasks.snapshot", json!({})))
        .unwrap()
        .to_string();
    for key in [&original, &next, &last] {
        assert!(!snapshot.contains(key.as_str().unwrap()));
    }
    drop(s.desk);
    s.ext.tools.shutdown();
}

#[test]
fn a_stale_or_cancelled_offer_does_not_adopt_the_job() {
    let home = home();
    let mut s = session(&home);
    let job = s.request("start", json!({}));
    let params = json!({"job":job});
    let original = s.request("inspect", params.clone());
    let stale = s.offer("right", &job);
    toggle(&s.ext, "right", false);
    toggle(&s.ext, "right", true);
    assert_eq!(s.send(stale)["error"]["code"], "notDispatched");
    s.request("set", json!({"mode":"hold"}));
    let (req, offer) = s.offer("right", &job);
    let cancel = offer.cancel.clone();
    s.desk.hub.route(&req, offer);
    let until = Instant::now() + LIMIT;
    while s.request("read", json!({}))[0] == 0 {
        assert!(Instant::now() < until);
    }
    cancel.cancel();
    s.request("set", json!({"mode":"allow"}));
    assert_eq!(s.request("inspect", params.clone()), original);
    s.unqualified("right", "inspect", params.clone());
    let site = s.desk.diagnostic("studio");
    let wait = begin(&mut s.desk, &site);
    let seal = s.gain("third", &job);
    assert_ne!(seal, original);
    assert_eq!(s.desk.read(s.call("third", "inspect", params)), seal);
    s.desk
        .hub
        .drain(&action(&site, "cancel", Some(&wait)))
        .unwrap();
    drop(s.desk);
    s.ext.tools.shutdown();
}

#[test]
fn losing_the_original_activation_requires_a_fresh_review_and_never_auto_reconnects() {
    let home = home();
    let mut s = session(&home);
    let job = s.request("start", json!({}));
    let first = s.offer("right", &job);
    toggle(&s.ext, "left", false);
    toggle(&s.ext, "left", true);
    let denied = s.send(first);
    assert_eq!(denied["error"]["code"], "notDispatched", "{denied}");
    assert_eq!(s.request("read", json!({})), json!([0, 0]));
    s.unqualified("left", "inspect", json!({"job":job}));
    let (req, review) = s.offer("right", &job);
    let text = review.handover_text().unwrap();
    assert!(
        text.contains("原工作区已断开") && text.contains("Sample job"),
        "{text}"
    );
    let seal = s.send((req, review))["value"].clone();
    assert!(seal.is_string());
    assert_eq!(
        s.desk.read(s.call("right", "inspect", json!({"job":job}))),
        seal
    );
    drop(s.desk);
    s.ext.tools.shutdown();
}

#[test]
fn handover_reply_rechecks_the_prior_actor_while_other_traffic_stays_live() {
    let home = home();
    let mut s = session(&home);
    let job = s.request("start", json!({}));
    s.request("set", json!({"mode":"hold"}));
    let (req, offer) = s.offer("right", &job);
    s.desk.hub.route(&req, offer);
    let until = Instant::now() + LIMIT;
    while s.request("read", json!({}))[0] == 0 {
        assert!(Instant::now() < until);
    }
    s.unqualified("left", "inspect", json!({"job":job}));
    s.unqualified("third", "take", json!({"job":job}));
    toggle(&s.ext, "left", false);
    toggle(&s.ext, "left", true);
    let release = s.call("left", "set", json!({"mode":"allow"}));
    let id = submit(&mut s.desk, release);
    let replies = [reply(&mut s.desk), reply(&mut s.desk)];
    assert!(
        replies
            .iter()
            .any(|v| v["id"] == id && v.get("error").is_none())
    );
    let stale = replies.iter().find(|v| v["id"] == req.id).unwrap();
    assert!(stale.get("error").is_some() && stale.get("value").is_none());
    s.unqualified("right", "inspect", json!({"job":job}));
    let seal = s.gain("third", &job);
    assert_eq!(
        s.desk.read(s.call("third", "inspect", json!({"job":job}))),
        seal
    );
    drop(s.desk);
    s.ext.tools.shutdown();
}
