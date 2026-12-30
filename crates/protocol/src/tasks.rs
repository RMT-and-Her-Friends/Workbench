//! Connection-local addresses are never used as public task identities.
//! Numbers are sequenced admissions. Strings retain the original v1
//! report-only semantics, including numeric-looking strings.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(untagged)]
pub enum TaskHandle {
    Report(String),
    Admission(u64),
}

impl TaskHandle {
    pub fn parse(wire: &Value) -> Option<Self> {
        if let Some(s) = wire.as_str() {
            return ((1..=256).contains(&s.len()) && !s.starts_with("ext:"))
                .then(|| Self::Report(s.into()));
        }
        let n = wire.as_u64()?;
        (1..=9_007_199_254_740_991)
            .contains(&n)
            .then_some(Self::Admission(n))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AdmissionState {
    Active { task_id: String },
    Stopping { task_id: String },
    Terminal { task_id: String },
    Rejected,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdmissionReceipt {
    pub request: u64,
    #[serde(flatten)]
    pub status: AdmissionState,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn handles_preserve_type_and_receipts_do_not_need_task_data() {
        for v in [
            json!(1),
            json!("1"),
            json!("admit/1"),
            json!(9_007_199_254_740_991u64),
        ] {
            let h = TaskHandle::parse(&v).unwrap();
            assert_eq!(json!(h), v);
        }
        for v in [
            json!(0),
            json!(-1),
            json!(""),
            json!(1.5),
            json!("ext:a"),
            json!(9_007_199_254_740_992u64),
        ] {
            assert!(TaskHandle::parse(&v).is_none());
        }
        let response = AdmissionReceipt {
            request: 1,
            status: AdmissionState::Active {
                task_id: "public".into(),
            },
        };
        assert_eq!(
            json!(response),
            json!({"request":1,"state":"active","taskId":"public"})
        );
        assert_eq!(
            serde_json::from_value::<AdmissionReceipt>(json!(response)).unwrap(),
            response
        );
        assert!(
            serde_json::from_value::<AdmissionReceipt>(json!({"request":1,"state":"active"}))
                .is_err()
        );
    }
}
