// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

use aw_casting::{
    eval::compact::{Format, decode},
    parse_lines,
};
use serde_json::{Value, json};
use std::time::Instant;

fn reply(format: Format, ids: &[u64]) -> Value {
    let lines: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(index, &id)| {
            let speaker = 1 + index % 2;
            match format {
                Format::Short => json!({"id":id,"s":speaker,"e":"neutral","i":0.5,"c":0.9}),
                Format::Tuple => json!([id, speaker, "neutral", 0.5, 0.9]),
            }
        })
        .collect();
    json!({"b":17,"new":[],"lines":lines})
}

#[test]
fn compact_formats_bind_the_batch_rows_and_new_speakers() {
    for format in [Format::Short, Format::Tuple] {
        let mut data = reply(format, &[101, 105]);
        data["new"] = json!([{"name":"林青","aliases":["阿青"],"age":"adult","gender":"female","description":"领航员"}]);
        let parse = |v: &Value| decode(format, &v.to_string(), 17, &[101, 105], &["林遥".into()]);
        let (new, lines) = parse(&data).unwrap();
        assert_eq!(new[0].name, "林青");
        assert_eq!(lines[1].speaker, "林青");
        for name in ["林遥", ""] {
            let mut invalid = data.clone();
            invalid["new"][0]["name"] = json!(name);
            assert!(parse(&invalid).is_err());
        }
        let mut collision = data.clone();
        collision["new"][0]["aliases"] = json!(["林遥"]);
        assert!(parse(&collision).is_err());
        data["new"] = json!([]);
        assert!(parse(&data).is_err());
        let mut invalid = reply(format, &[101]);
        match format {
            Format::Short => invalid["lines"][0]["c"] = json!(1.1),
            Format::Tuple => invalid["lines"][0][4] = json!(1.1),
        }
        assert!(decode(format, &invalid.to_string(), 17, &[101], &["甲".into()]).is_err());
        assert!(
            decode(
                format,
                &reply(format, &[2, 2]).to_string(),
                17,
                &[2, 2],
                &["甲".into(), "乙".into()]
            )
            .is_err()
        );
    }
}

#[test]
fn object_short_and_tuple_against_missing_duplicate_reordered_and_stale() {
    let ids: Vec<u64> = (100..140).collect();
    let names = ["林遥".to_string(), "林青".to_string()];
    let rows: Vec<_> = (0..ids.len())
        .map(|i| json!({"speaker":names[i%2],"emotion":"neutral","intensity":0.5,"confidence":0.9}))
        .collect();
    let baseline = json!({"lines":rows});
    let expected = parse_lines(&baseline.to_string(), ids.len(), &names).unwrap();
    for (label, format) in [
        ("object", None),
        ("short", Some(Format::Short)),
        ("tuple", Some(Format::Tuple)),
    ] {
        let good = format.map_or_else(|| baseline.clone(), |f| reply(f, &ids));
        let parse = |s: &str| match format {
            None => parse_lines(s, ids.len(), &names),
            Some(f) => decode(f, s, 17, &ids, &names).map(|(_, v)| v),
        };
        let raw = good.to_string();
        let start = Instant::now();
        for _ in 0..500 {
            assert_eq!(parse(&raw).unwrap(), expected);
        }
        let elapsed = start.elapsed();
        let mut rejected = 0;
        let mut shifted = 0;
        for fault in 0..4 {
            let mut bad = good.clone();
            let lines = bad["lines"].as_array_mut().unwrap();
            match fault {
                0 => {
                    lines.remove(8);
                }
                1 => lines[8] = lines[7].clone(),
                2 => lines.swap(8, 9),
                // 旧对象没有批号，无法区分同样行数的过期回复。
                _ => {
                    if format.is_some() {
                        bad["b"] = json!(16);
                    }
                }
            }
            match parse(&bad.to_string()) {
                Err(_) => rejected += 1,
                Ok(v) if v != expected => shifted += 1,
                Ok(_) => {}
            }
        }
        println!(
            "M3 compact {label} bytes={} parse_500_us={} rejected={rejected}/4 silent_shift={shifted}/4 usage=missing",
            raw.len(),
            elapsed.as_micros()
        );
        assert_eq!(
            (rejected, shifted),
            if format.is_some() { (4, 0) } else { (1, 2) }
        );
    }
}
