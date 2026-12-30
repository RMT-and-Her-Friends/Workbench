//! The candidate descriptions can leave the macro service. The local control
//! selectors cannot. A suggestion may select one or supply literal OCR text.
use super::*;
pub(super) struct Locators(BTreeMap<String, Value>);
impl Locators {
    pub fn bind(review: &Review, value: &Value) -> Result<Self, String> {
        let candidates = value.as_object().ok_or(INVALID)?;
        require(
            candidates.len() == review.ranges().len() && value.to_string().len() <= 512 * 1024,
            INVALID,
        )?;
        let mut bound = BTreeMap::new();
        for (id, args) in candidates {
            require(
                review.ranges().contains_key(id)
                    && level(args, true)
                    && ["name", "automation_id"]
                        .iter()
                        .any(|k| nonempty(&args[*k], 512)),
                INVALID,
            )?;
            if let Some(path) = args.get("ancestors") {
                require(
                    path.as_array().is_some_and(|rows| {
                        rows.len() <= 31 && rows.iter().all(|r| level(r, false))
                    }),
                    INVALID,
                )?;
            }
            bound.insert(id.clone(), args.clone());
        }
        Ok(Self(bound))
    }

    pub fn apply(&self, chosen: &Value) -> Result<Value, String> {
        let locator = if let Some(id) = chosen["id"].as_str() {
            let args = self.0.get(id).ok_or(REJECTED)?;
            json!({"type":"control","args":args})
        } else {
            let text = chosen["text"].as_str().ok_or(REJECTED)?;
            json!({"type":"text","args":{"text":text}})
        };
        Ok(json!({"locator":locator}))
    }
}

fn level(item: &Value, leaf: bool) -> bool {
    item.as_object().is_some_and(|m| {
        !m.is_empty()
            && m.iter().all(|(k, v)| {
                if leaf && k == "ancestors" {
                    return true;
                }
                (matches!(k.as_str(), "name" | "automation_id" | "control_type")
                    || leaf && matches!(k.as_str(), "parent_name" | "parent_id"))
                    && nonempty(v, 512)
                    && !v.as_str().unwrap().contains('\0')
            })
    })
}

#[test]
fn new_targets_use_only_the_local_copy_of_the_selected_control() {
    let ctx = json!({"scope":"window","error":"无法定位","methods":[{"type":"text"}],"candidates":[{"id":"c","title":"确定"}]});
    let review = Review::new(Purpose::Repair, ctx, vec![]).unwrap();
    let args = json!({"name":"确认","automation_id":"private-identifier","ancestors":[{"control_type":"Window"}]});
    let controls = Locators::bind(&review, &json!({"c":args})).unwrap();
    assert!(!review.context().to_string().contains("private-identifier"));
    assert_eq!(
        controls.apply(&json!({"id":"c"})).unwrap(),
        json!({"locator":{"type":"control","args":args}})
    );
    assert_eq!(
        controls.apply(&json!({"text":"确定"})).unwrap(),
        json!({"locator":{"type":"text","args":{"text":"确定"}}})
    );
    assert!(controls.apply(&json!({"id":"other"})).is_err());
    for invalid in [
        json!({}),
        json!({"d":args}),
        json!({"c":{"name":"ok","op":"run"}}),
        json!({"c":{"name":"ok","ancestors":[{"rawName":"x"}]}}),
    ] {
        assert!(Locators::bind(&review, &invalid).is_err());
    }
}
