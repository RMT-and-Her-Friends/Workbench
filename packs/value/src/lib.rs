//! Typed JSON comparison shared by predicate evaluators and data transformations.
use serde_json::{Number, Value};
use std::cmp::Ordering;

fn integer(n: &Number) -> Option<i128> {
    n.as_i64()
        .map(i128::from)
        .or_else(|| n.as_u64().map(i128::from))
}

fn compare_numbers(a: &Number, b: &Number) -> Ordering {
    match (integer(a), integer(b)) {
        (Some(x), Some(y)) => x.cmp(&y),
        (None, None) => a.as_f64().partial_cmp(&b.as_f64()).unwrap(),
        (None, Some(_)) => compare_numbers(b, a).reverse(),
        (Some(x), None) => {
            // All JSON integers fit in i128. A saturating cast of a larger
            // finite float still sorts outside their range, without rounding x.
            let y = b.as_f64().unwrap();
            x.cmp(&(y as i128))
                .then_with(|| 0.0_f64.partial_cmp(&y.fract()).unwrap())
        }
    }
}

pub fn numeric_order(a: &Value, b: &Value) -> Option<Ordering> {
    Some(compare_numbers(a.as_number()?, b.as_number()?))
}

pub fn equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => compare_numbers(x, y).is_eq(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(left, right)| equal(left, right))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(key, left)| y.get(key).is_some_and(|right| equal(left, right)))
        }
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn equality_is_recursive_without_coercing_other_types() {
        let values = json!([{"n":[2.0, -0.0]}]);
        assert!(equal(&values, &json!([{"n":[2,0]}])));
        for other in [
            json!([{"n":["2",0]}]),
            json!([{"n":[2,false]}]),
            json!([{"n":[0,2]}]),
        ] {
            assert!(!equal(&values, &other));
        }
        assert!(!equal(&json!({"a":null}), &json!({"b":null})));
    }

    #[test]
    fn ordering_does_not_round_large_integers_to_floats() {
        let numbers = json!([
            -1e200,
            i64::MIN,
            -1.5,
            -1,
            -0.5,
            0,
            0.5,
            1.0,
            9007199254740992.0,
            9007199254740993u64,
            u64::MAX,
            18446744073709551616.0,
            1e200
        ]);
        for pair in numbers.as_array().unwrap().windows(2) {
            assert_eq!(numeric_order(&pair[0], &pair[1]), Some(Ordering::Less));
            assert_eq!(numeric_order(&pair[1], &pair[0]), Some(Ordering::Greater));
        }
        assert_eq!(numeric_order(&json!("1"), &json!(1)), None);
    }
}
