//! Calls to another service always belong to one live incoming request.
//! No installation, workspace, task, or tool settings are read by this SDK.
use super::*;
use serde::Deserialize;

#[derive(Debug)]
pub struct Error {
    pub code: String,
    pub detail: String,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}
impl std::error::Error for Error {}
fn failure(code: &str, detail: &str) -> Error {
    Error {
        code: code.into(),
        detail: detail.into(),
    }
}
fn decode(mut reply: Value) -> Result<Value, Error> {
    if let Some(code) = reply["error"]["code"].as_str() {
        return Err(failure(
            code,
            reply["error"]["detail"]
                .as_str()
                .unwrap_or("服务调用失败。"),
        ));
    }
    reply
        .get_mut("value")
        .map(Value::take)
        .ok_or_else(|| failure("unconfirmed", "服务未返回可验证的回执。"))
}

#[derive(Debug, Clone, Copy)]
pub struct Services {
    request: u64,
}
impl Services {
    /// Extract the host's channel only from a complete invocation frame.
    pub fn from_frame(frame: &Value) -> Option<Self> {
        if frame["serviceClient"] != true {
            return None;
        }
        Some(Self {
            request: frame["id"].as_u64().filter(|n| *n != 0)?,
        })
    }

    fn exchange(&self, mut msg: Value, stop: &AtomicBool) -> Result<Value, Error> {
        if stop.load(Ordering::Acquire) {
            return Err(failure("notDispatched", "服务请求已取消。"));
        }
        msg["op"] = json!("service");
        msg["request"] = json!(self.request);
        let dispatch = domain::Dispatch {
            cancelled: stop,
            operation: None,
            before_click: None,
            selector: None,
        };
        let reply = send_rpc(msg, Some(&dispatch)).map_err(|e| failure("unconfirmed", &e))?;
        decode(reply)
    }

    pub fn discover(
        &self,
        service: &str,
        version: u64,
        stop: &AtomicBool,
    ) -> Result<Option<Service>, Error> {
        let value = self.exchange(json!({"service":service,"version":version}), stop)?;
        if value.is_null() {
            return Ok(None);
        }
        let invalid = || failure("serviceProtocol", "服务注册与请求不一致。");
        let reference: Reference = serde_json::from_value(value).map_err(|_| invalid())?;
        if reference.service != service
            || reference.version != version
            || reference.instance.is_empty()
            || reference.operations.is_empty()
        {
            return Err(invalid());
        }
        Ok(Some(Service {
            reference,
            client: *self,
        }))
    }
}

/// Non-secret display and continuity data. The host checks the selected
/// installation, registration and original live connection on every call.
#[derive(Deserialize, Debug)]
pub struct Reference {
    pub service: String,
    pub version: u64,
    pub plugin: String,
    pub stamp: String,
    pub activation: String,
    pub instance: String,
    pub operations: Vec<String>,
}
#[derive(Debug)]
pub struct Service {
    reference: Reference,
    client: Services,
}
impl Service {
    pub fn reference(&self) -> &Reference {
        &self.reference
    }
    pub fn supports(&self, operation: &str) -> bool {
        self.reference
            .operations
            .iter()
            .any(|value| value == operation)
    }
    pub fn call(&self, operation: &str, params: Value, stop: &AtomicBool) -> Result<Value, Error> {
        if !self.supports(operation) {
            return Err(failure("notDispatched", "目标服务未开放该方法。"));
        }
        let target = &self.reference;
        self.client.exchange(
            json!({"service":target.service,"version":target.version,
            "instance":target.instance,"operation":operation,"params":params}),
            stop,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_commands_never_borrow_request_fields_from_params() {
        let mut frame = json!({"id":34,"params":{"id":19,"serviceClient":true}});
        assert!(Services::from_frame(&frame).is_none());
        frame["serviceClient"] = json!(true);
        let session = Services::from_frame(&frame).unwrap();
        assert_eq!(session.request, 34);
        let stop = AtomicBool::new(true);
        assert_eq!(
            session.discover("test", 1, &stop).unwrap_err().code,
            "notDispatched"
        );
    }
    #[test]
    fn a_missing_envelope_never_becomes_a_successful_null_or_a_safe_retry() {
        assert_eq!(decode(json!({"value":null})).unwrap(), Value::Null);
        assert_eq!(decode(json!({})).unwrap_err().code, "unconfirmed");
        for code in ["writeUnknown", "notDispatched", "serviceProtocol"] {
            assert_eq!(
                decode(json!({"error":{"code":code}})).unwrap_err().code,
                code
            );
        }
    }
}
