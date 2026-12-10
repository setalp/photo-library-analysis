//! Compatibility fallback for decimal parser cycles and long convergence tails.
//! This changes hash inputs only; persisted evidence and artifact bytes stay intact.
use anyhow::{Result, ensure};
use serde_json::{Number, Value};
use std::collections::BTreeMap;

const MAX_NUMBER_STEPS: usize = 1024;
const MAX_TOTAL_STEPS: usize = 2_000_000;
const MAX_MEMO_ENTRIES: usize = 65_536;

struct Normalizer {
    remaining: usize,
    memo: BTreeMap<String, Number>,
}
impl Normalizer {
    fn number(&mut self, mut number: Number) -> Result<Number> {
        let mut positions: BTreeMap<String, usize> = BTreeMap::new();
        let mut orbit: Vec<(String, Number)> = Vec::new();
        let canonical = loop {
            let text = number.to_string();
            if let Some(saved) = self.memo.get(&text) {
                break saved.clone();
            }
            if let Some(&start) = positions.get(&text) {
                // Retain the Number itself: parsing its chosen spelling again
                // advances to the next cycle member in the legacy parser.
                break orbit[start..]
                    .iter()
                    .min_by(|a, b| a.0.cmp(&b.0))
                    .expect("a repeated representation has a nonempty cycle")
                    .1
                    .clone();
            }
            ensure!(
                orbit.len() < MAX_NUMBER_STEPS && self.remaining > 0,
                "Dossier numeric canonicalization work limit exceeded"
            );
            self.remaining -= 1;
            positions.insert(text.clone(), orbit.len());
            orbit.push((text.clone(), number.clone()));
            let next: Number = serde_json::from_str(&text)?;
            if next.to_string() == text {
                break number;
            }
            number = next;
        };
        for (text, _) in orbit {
            if self.memo.len() >= MAX_MEMO_ENTRIES {
                break;
            }
            self.memo.insert(text, canonical.clone());
        }
        Ok(canonical)
    }

    fn normalize(&mut self, value: &mut Value) -> Result<()> {
        match value {
            Value::Number(number) if number.is_f64() => {
                *number = self.number(number.clone())?;
            }
            Value::Array(values) => {
                for value in values {
                    self.normalize(value)?;
                }
            }
            Value::Object(values) => {
                for value in values.values_mut() {
                    self.normalize(value)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// One exact JSON parser step on each number. All other Value variants already
/// have their stable JSON representation after the initial to_value conversion.
/// Compare spellings: numeric equality loses signed zero and number-type bytes.
fn roundtrip(value: &mut Value) -> Result<bool> {
    let mut changed = false;
    match value {
        Value::Number(number) => {
            // Pinned serde_json preserves every i64/u64 decimal spelling.
            // Integral f64 values and signed zero still follow the float path.
            if number.is_i64() || number.is_u64() {
                return Ok(false);
            }
            let text = number.to_string();
            let next: Number = serde_json::from_str(&text)?;
            changed = next.to_string() != text;
            *number = next;
        }
        Value::Array(values) => {
            for value in values {
                changed |= roundtrip(value)?;
            }
        }
        Value::Object(values) => {
            for value in values.values_mut() {
                changed |= roundtrip(value)?;
            }
        }
        _ => {}
    }
    Ok(changed)
}

// Pinned serde_json rejects the 128th nested Array/Object, including empty
// containers. Keep its original error path (and position) for those rare inputs.
fn needs_depth_fallback(value: &Value, depth: usize) -> bool {
    match value {
        Value::Array(values) => {
            depth + 1 >= 128 || values.iter().any(|v| needs_depth_fallback(v, depth + 1))
        }
        Value::Object(values) => {
            depth + 1 >= 128 || values.values().any(|v| needs_depth_fallback(v, depth + 1))
        }
        _ => false,
    }
}

pub(super) fn fingerprint(mut value: Value) -> Result<String> {
    if needs_depth_fallback(&value, 0) {
        return legacy_fingerprint(value);
    }
    if legacy_rounds(&mut value)? {
        return Ok(crate::model::digest(&serde_json::to_vec(&value)?));
    }
    normalized_fingerprint(value)
}

/// True means a complete historical round was stable; false leaves the exact
/// ninth-parse input for Normalizer, whose work accounting stays unchanged.
fn legacy_rounds(value: &mut Value) -> Result<bool> {
    for _ in 0..8 {
        if !roundtrip(value)? {
            return Ok(true);
        }
    }
    // The old fallback reparsed round eight's bytes once before Normalizer.
    // This ninth step matters to the exact orbit, memo order and work charges.
    roundtrip(value)?;
    Ok(false)
}

fn normalized_fingerprint(mut value: Value) -> Result<String> {
    Normalizer {
        remaining: MAX_TOTAL_STEPS,
        memo: BTreeMap::new(),
    }
    .normalize(&mut value)?;
    Ok(crate::model::digest(&serde_json::to_vec(&value)?))
}

/// Historical implementation, retained for the rare parser-depth error path
/// and as the compatibility oracle in tests/explicit local measurements.
fn legacy_fingerprint(value: Value) -> Result<String> {
    let mut bytes = serde_json::to_vec(&value)?;
    drop(value);
    for _ in 0..8 {
        let next = serde_json::to_vec(&serde_json::from_slice::<Value>(&bytes)?)?;
        if next == bytes {
            return Ok(crate::model::digest(&bytes));
        }
        bytes = next;
    }
    normalized_fingerprint(serde_json::from_slice(&bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parity(value: &impl serde::Serialize) {
        let original = serde_json::to_value(value).unwrap();
        let expected = legacy_fingerprint(original.clone());
        let actual = fingerprint(original.clone());
        assert_eq!(
            actual.is_ok(),
            expected.is_ok(),
            "success/error mismatch for {original}"
        );
        if let (Ok(actual), Ok(expected)) = (actual, expected) {
            assert_eq!(actual, expected, "hash mismatch for {original}");
        }
    }

    #[test]
    fn integer_fast_path_preserves_extremes_and_mixed_float_rounds() {
        let mut integers = vec![
            serde_json::json!(i64::MIN),
            serde_json::json!(i64::MAX),
            serde_json::json!(u64::MAX),
            serde_json::json!(0_i64),
            serde_json::json!(0_u64),
            serde_json::json!(9_007_199_254_740_991_u64),
            serde_json::json!(9_007_199_254_740_993_u64),
        ];
        let mut state = 0xd1b5_4a32_d192_ed03_u64;
        for _ in 0..2048 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            integers.push(serde_json::json!(state));
            integers.push(serde_json::json!(state as i64));
        }
        let integer_value = Value::Array(integers);
        parity(&integer_value);
        let mut unchanged = integer_value.clone();
        assert!(!roundtrip(&mut unchanged).unwrap());
        assert_eq!(
            serde_json::to_vec(&unchanged).unwrap(),
            serde_json::to_vec(&integer_value).unwrap()
        );
        let mixed = serde_json::json!({
            "integers": integer_value,
            "floats": [-0.0, 0.0, 1.0, -1.0, 9_007_199_254_740_992.0],
            "cycles": [5.904_683_541_031_949e-251, 3.309_293_529_313_979e-202],
            "tail": -8.084_917_856_989_876e-44,
        });
        for number in mixed["floats"].as_array().unwrap() {
            let number = number.as_number().unwrap();
            assert!(number.is_f64() && !number.is_i64() && !number.is_u64());
        }
        parity(&mixed);
        let mut inplace = mixed.clone();
        let mut bytes = serde_json::to_vec(&mixed).unwrap();
        for _ in 0..12 {
            let next =
                serde_json::to_vec(&serde_json::from_slice::<Value>(&bytes).unwrap()).unwrap();
            assert_eq!(roundtrip(&mut inplace).unwrap(), next != bytes);
            assert_eq!(serde_json::to_vec(&inplace).unwrap(), next);
            bytes = next;
        }
    }

    #[test]
    fn numeric_steps_preserve_full_json_rounds_for_diverse_finite_values() {
        let special = [
            f64::MAX,
            f64::MIN,
            f64::MIN_POSITIVE,
            f64::from_bits(1),
            -f64::from_bits(1),
            -0.0,
            0.0,
            1.0,
            -1.0,
            9_007_199_254_740_992.0,
            5.904_683_541_031_949e-251,
            3.309_293_529_313_979e-202,
            -8.084_917_856_989_876e-44,
        ];
        for number in special {
            parity(&number);
        }
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut corpus = Vec::new();
        for _ in 0..8192 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let number = f64::from_bits(state);
            if number.is_finite() {
                parity(&number);
                // Keep values that the pinned parser accepts for whole-tree
                // parity; rejecting finite extremes were compared individually.
                if legacy_fingerprint(serde_json::json!(number)).is_ok() {
                    corpus.push(serde_json::json!({"n":number,"stable":[1,1.0,-0.0,"1.0"]}));
                }
            }
        }
        let fixture = serde_json::json!({
            "z":corpus,"a":{"escaped\nkey":"\u{0000}\n\\\"हिन्दी 🐈 \u{2028}","01":"-0.0"},
            "types":[null,true,false,i64::MIN,u64::MAX,1,1.0,-0.0,0.0],
            "cycles":[5.904_683_541_031_949e-251,3.309_293_529_313_979e-202],
            "tail":-8.084_917_856_989_876e-44,
        });
        parity(&fixture);
        let mut inplace = fixture.clone();
        let mut bytes = serde_json::to_vec(&fixture).unwrap();
        for _ in 0..12 {
            let next =
                serde_json::to_vec(&serde_json::from_slice::<Value>(&bytes).unwrap()).unwrap();
            let changed = roundtrip(&mut inplace).unwrap();
            assert_eq!(changed, next != bytes);
            assert_eq!(serde_json::to_vec(&inplace).unwrap(), next);
            bytes = next;
        }
    }

    #[test]
    fn initial_custom_serialization_still_orders_keys_once() {
        use serde::ser::SerializeMap;
        struct DeliberateMap(std::cell::Cell<usize>);
        impl serde::Serialize for DeliberateMap {
            fn serialize<S: serde::Serializer>(
                &self,
                serializer: S,
            ) -> std::result::Result<S::Ok, S::Error> {
                self.0.set(self.0.get() + 1);
                let mut map = serializer.serialize_map(Some(4))?;
                map.serialize_entry("z", &-0.0_f64)?;
                map.serialize_entry("a", &1.0_f64)?;
                map.serialize_entry("🐈", &"escaped\nstring")?;
                map.serialize_entry("z", &5.904_683_541_031_949e-251_f64)?;
                map.end()
            }
        }
        let old = DeliberateMap(std::cell::Cell::new(0));
        let new = DeliberateMap(std::cell::Cell::new(0));
        assert_eq!(
            super::super::fingerprint(&new).unwrap(),
            legacy_fingerprint(serde_json::to_value(&old).unwrap()).unwrap()
        );
        assert_eq!(old.0.get(), 1);
        assert_eq!(new.0.get(), 1);
    }

    #[test]
    fn parser_container_depth_and_error_behavior_are_preserved() {
        for depth in [0, 1, 126, 127, 128, 129] {
            for leaf in [
                Value::Null,
                serde_json::json!(-0.0),
                serde_json::json!([]),
                serde_json::json!({}),
            ] {
                let extra = usize::from(leaf.is_array() || leaf.is_object());
                let mut value = leaf;
                for level in 0..depth {
                    value = if level % 2 == 0 {
                        serde_json::json!([value])
                    } else {
                        serde_json::json!({"k":value})
                    };
                }
                let old = legacy_fingerprint(value.clone()).map_err(|e| e.to_string());
                let new = fingerprint(value).map_err(|e| e.to_string());
                assert_eq!(new, old, "depth {depth} extra {extra}");
                assert_eq!(new.is_ok(), depth + extra < 128);
            }
        }
    }

    #[test]
    fn fallback_frontier_memo_and_exact_work_charges_match_history() {
        let value = serde_json::json!({"a":[5.904_683_541_031_949e-251,1.0,-0.0],
            "b":[3.309_293_529_313_979e-202,5.904_683_541_031_949e-251],
            "c":-8.084_917_856_989_876e-44});
        let mut bytes = serde_json::to_vec(&value).unwrap();
        for _ in 0..8 {
            let next =
                serde_json::to_vec(&serde_json::from_slice::<Value>(&bytes).unwrap()).unwrap();
            assert_ne!(bytes, next);
            bytes = next;
        }
        let old_frontier: Value = serde_json::from_slice(&bytes).unwrap();
        let mut frontier = value;
        assert!(!legacy_rounds(&mut frontier).unwrap());
        assert_eq!(
            serde_json::to_vec(&frontier).unwrap(),
            serde_json::to_vec(&old_frontier).unwrap()
        );
        assert_eq!(
            (MAX_NUMBER_STEPS, MAX_TOTAL_STEPS, MAX_MEMO_ENTRIES),
            (1024, 2_000_000, 65_536)
        );
        for budget in [0, 1, 2, 4, 8, 16, 32, 128, MAX_TOTAL_STEPS] {
            for full_memo in [false, true] {
                let memo: BTreeMap<String, Number> = if full_memo {
                    (0..MAX_MEMO_ENTRIES - 1)
                        .map(|i| {
                            let n = Number::from_f64(i as f64 + 1_000_000.5).unwrap();
                            (n.to_string(), n)
                        })
                        .collect()
                } else {
                    BTreeMap::new()
                };
                let mut old = Normalizer {
                    remaining: budget,
                    memo: memo.clone(),
                };
                let mut new = Normalizer {
                    remaining: budget,
                    memo,
                };
                let mut a = old_frontier.clone();
                let mut b = frontier.clone();
                assert_eq!(
                    old.normalize(&mut a).map_err(|e| e.to_string()),
                    new.normalize(&mut b).map_err(|e| e.to_string())
                );
                assert_eq!(old.remaining, new.remaining);
                assert_eq!(
                    serde_json::to_vec(&a).unwrap(),
                    serde_json::to_vec(&b).unwrap()
                );
                assert_eq!(
                    serde_json::to_vec(&old.memo).unwrap(),
                    serde_json::to_vec(&new.memo).unwrap()
                );
                assert!(new.memo.len() <= MAX_MEMO_ENTRIES);
            }
        }
    }

    /// Explicit local-only compatibility/measurement hook. Input remains outside
    /// Git; output is aggregate size, time and a boolean, never source content.
    #[test]
    #[ignore = "requires an explicitly selected local JSON fixture"]
    fn local_fixture_parity() {
        let path = std::env::var_os("ATLAS_NUMERIC_FIXTURE").expect("set ATLAS_NUMERIC_FIXTURE");
        let file = std::fs::File::open(path).unwrap();
        let bytes = file.metadata().unwrap().len();
        let value: Value = serde_json::from_reader(std::io::BufReader::new(file)).unwrap();
        let start = std::time::Instant::now();
        let expected =
            legacy_fingerprint(serde_json::to_value(&value).unwrap()).map_err(|e| e.to_string());
        let old_ms = start.elapsed().as_millis();
        let start = std::time::Instant::now();
        let actual = super::super::fingerprint(&value).map_err(|e| e.to_string());
        let new_ms = start.elapsed().as_millis();
        assert_eq!(actual, expected);
        println!(
            "{{\"fixture_bytes\":{bytes},\"equal\":true,\"old_ms\":{old_ms},\"new_ms\":{new_ms}}}"
        );
    }

    #[test]
    fn legacy_successes_keep_their_exact_hashes() {
        for value in [
            serde_json::json!({"box":[0.1,0.2,0.3,0.4],"n":1.0}),
            serde_json::json!([i64::MIN, u64::MAX, -0.0, 0.0, "1", 1]),
            serde_json::json!({"nested":{"source":"fixture","weight":0.973}}),
        ] {
            let mut bytes = serde_json::to_vec(&value).unwrap();
            let mut old_hash = None;
            for _ in 0..8 {
                let next =
                    serde_json::to_vec(&serde_json::from_slice::<Value>(&bytes).unwrap()).unwrap();
                if bytes == next {
                    old_hash = Some(crate::model::digest(&bytes));
                    break;
                }
                bytes = next;
            }
            assert_eq!(
                super::super::fingerprint(&value).unwrap(),
                old_hash.unwrap()
            );
        }
    }

    #[test]
    fn long_tails_and_multiple_cycles_keep_hashes_across_reloads() {
        let mut value = serde_json::json!({
            "cycles":[5.904_683_541_031_949e-251, 3.309_293_529_313_979e-202],
            "tail":{"number":-8.084_917_856_989_876e-44},
            "integers":[i64::MIN,u64::MAX],
            "signed_zero":[-0.0,0.0]
        });
        let original = value.clone();
        let expected = super::super::fingerprint(&value).unwrap();
        assert_eq!(value, original);
        for _ in 0..40 {
            value = serde_json::from_slice(&serde_json::to_vec(&value).unwrap()).unwrap();
            assert_eq!(super::super::fingerprint(&value).unwrap(), expected);
        }
        for pair in [
            (serde_json::json!(-0.0), serde_json::json!(0.0)),
            (serde_json::json!("1"), serde_json::json!(1)),
            (serde_json::json!([1, 2]), serde_json::json!([2, 1])),
            (serde_json::json!(u64::MAX), serde_json::json!(u64::MAX - 1)),
        ] {
            assert_ne!(
                super::super::fingerprint(&pair.0).unwrap(),
                super::super::fingerprint(&pair.1).unwrap()
            );
        }
    }

    #[test]
    fn a_long_tail_keeps_its_hash_when_reload_enters_the_legacy_fast_path() {
        let mut value = serde_json::json!(-8.084_917_856_989_876e-44);
        let expected = super::super::fingerprint(&value).unwrap();
        let mut changed = 0;
        for _ in 0..40 {
            let next = serde_json::from_slice(&serde_json::to_vec(&value).unwrap()).unwrap();
            changed += usize::from(value != next);
            value = next;
            assert_eq!(super::super::fingerprint(&value).unwrap(), expected);
        }
        assert!(
            changed > 8,
            "fixture must exercise the slow-to-fast boundary"
        );
        assert_eq!(
            expected,
            crate::model::digest(&serde_json::to_vec(&value).unwrap())
        );
    }

    #[test]
    fn exhausted_work_is_explicit_and_never_replaced_by_rounding() {
        let mut value = serde_json::json!([5.904_683_541_031_949e-251]);
        let original = value.clone();
        let error = Normalizer {
            remaining: 0,
            memo: BTreeMap::new(),
        }
        .normalize(&mut value)
        .unwrap_err();
        assert!(error.to_string().contains("work limit"));
        assert_eq!(value, original);
    }
}
