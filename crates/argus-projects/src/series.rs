//! `GET usage/series?range=24h|7d|30d|1y`: token use per hour (24h) or per day
//! (the others) in local time, from the usage records the daemon stores. `1y`
//! is 53 whole weeks of days, so a calendar of weeks is full whatever day it is.
//!
//! A record keeps a session's totals, not the time of each request, so all of
//! a record's tokens land in the bucket of its `finished_at` (the time of its
//! last response). A long session therefore counts in the hour or day it last
//! answered in.

use anyhow::{bail, Result};
use argus_core::UsageRecord;
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Modes whose records carry what the proxy removed and added.
const PROXY_MODES: [&str; 2] = ["proxy", "proxy-background"];

/// The offset of local time from UTC at `unix`, in seconds.
#[cfg(unix)]
fn utc_offset(unix: i64) -> i64 {
    let t = unix as libc::time_t;
    // SAFETY: `tm` is plain data that `localtime_r` fills in; both pointers
    // are valid for the call, and the result is checked before use.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let filled = unsafe { !libc::localtime_r(&t, &mut tm).is_null() };
    if filled {
        // `c_long`: 32 bits on some targets.
        tm.tm_gmtoff as i64
    } else {
        0
    }
}

#[cfg(not(unix))]
fn utc_offset(_unix: i64) -> i64 {
    0
}

/// The start of the local hour or day `unix` falls in.
fn bucket_start(unix: i64, size: i64, offset: &dyn Fn(i64) -> i64) -> i64 {
    unix - (unix + offset(unix)).rem_euclid(size)
}

/// Net tokens the proxy kept out of a record's requests (what `status`
/// reports as `net_tokens`): removed minus added, for proxy records only. In a
/// held-out conversation that is what came shortened by `argus wrap` already.
fn saved(r: &UsageRecord) -> i64 {
    match r.mode.as_str() {
        "proxy-holdout" => r.removed_tokens_sent,
        mode if PROXY_MODES.contains(&mode) => r.removed_tokens_sent - r.added_tokens_sent,
        _ => 0,
    }
}

/// The series for `range` at `now` (unix seconds).
pub fn usage_series(records: &[UsageRecord], range: &str, now: i64) -> Result<Value> {
    usage_series_in(records, range, now, &utc_offset)
}

fn usage_series_in(records: &[UsageRecord], range: &str, now: i64, offset: &dyn Fn(i64) -> i64) -> Result<Value> {
    let (count, size, bucket) = match range {
        "24h" => (24, 3600, "hour"),
        "7d" => (7, 86_400, "day"),
        "30d" => (30, 86_400, "day"),
        "1y" => (53 * 7, 86_400, "day"),
        other => bail!("`range` must be 24h, 7d, 30d or 1y, not {other:?}"),
    };
    // Bucket starts, oldest first. Days are stepped from noon so a change of
    // summer time cannot skip or repeat one.
    let last = bucket_start(now, size, offset);
    let starts: Vec<i64> = (0..count)
        .rev()
        .map(|k| {
            if size == 3600 {
                last - k * 3600
            } else {
                bucket_start(last + 43_200 - k * 86_400, 86_400, offset)
            }
        })
        .collect();
    let first = starts[0];
    let mut sums = vec![[0i64; 6]; starts.len()];
    let mut totals = [0i64; 6];
    let mut models: BTreeMap<String, [i64; 4]> = BTreeMap::new();
    for r in records {
        let at = if r.finished_at > 0 { r.finished_at } else { r.started_at };
        if at < first {
            continue;
        }
        let i = starts.partition_point(|s| *s <= at).saturating_sub(1);
        let requests = argus_usage::stored_requests(r).unwrap_or(0) as i64;
        let row = [
            requests,
            r.input_tokens.max(0),
            r.cached_input_tokens.max(0),
            r.output_tokens.max(0),
            r.reasoning_tokens.max(0),
            saved(r),
        ];
        for k in 0..6 {
            sums[i][k] += row[k];
            totals[k] += row[k];
        }
        let model = if r.model.is_empty() {
            "unknown"
        } else {
            r.model.as_str()
        };
        let m = models.entry(model.to_string()).or_default();
        for k in 0..4 {
            m[k] += row[k + 1];
        }
    }
    let as_json = |t: i64, s: &[i64; 6]| json!({ "t": t, "requests": s[0], "input": s[1], "cached": s[2], "output": s[3], "reasoning": s[4], "saved": s[5] });
    let buckets: Vec<Value> = starts.iter().zip(&sums).map(|(t, s)| as_json(*t, s)).collect();
    let mut by_model: Vec<(String, [i64; 4])> = models.into_iter().collect();
    by_model.sort_by(|a, b| (b.1[0] + b.1[2]).cmp(&(a.1[0] + a.1[2])).then_with(|| a.0.cmp(&b.0)));
    let by_model: Vec<Value> = by_model
        .into_iter()
        .map(|(model, m)| json!({ "model": model, "input": m[0], "cached": m[1], "output": m[2], "reasoning": m[3] }))
        .collect();
    Ok(json!({
        "range": range,
        "bucket": bucket,
        "buckets": buckets,
        "totals": { "requests": totals[0], "input": totals[1], "cached": totals[2], "output": totals[3], "reasoning": totals[4], "saved": totals[5] },
        "by_model": by_model,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(finished_at: i64, input: i64, mode: &str, removed: i64, added: i64) -> UsageRecord {
        UsageRecord {
            model: "gpt-test".to_string(),
            finished_at,
            input_tokens: input,
            cached_input_tokens: input / 2,
            output_tokens: 10,
            reasoning_tokens: 4,
            mode: mode.to_string(),
            removed_tokens_sent: removed,
            added_tokens_sent: added,
            monitor: r#"{"requests":3}"#.to_string(),
            ..UsageRecord::default()
        }
    }

    #[test]
    fn day_buckets_in_local_time() {
        // UTC+2: local midnight of 1970-01-11 is 9 days 22 hours after the epoch.
        let plus2 = |_: i64| 7200;
        let now = 10 * 86_400 + 3600; // 01:00 UTC = 03:00 local on day 10
        let records = vec![
            rec(now - 60, 100, "proxy", 50, 20),
            rec(now - 86_400, 40, "history", 0, 0),
            // Held out: only what came shortened counts.
            rec(now - 86_400, 0, "proxy-holdout", 12, 5),
            rec(now - 30 * 86_400, 1, "proxy", 1, 0),
        ];
        let v = usage_series_in(&records, "7d", now, &plus2).unwrap();
        assert_eq!(v["bucket"], "day");
        let buckets = v["buckets"].as_array().unwrap();
        assert_eq!(buckets.len(), 7);
        assert_eq!(buckets[6]["t"], 10 * 86_400 - 7200);
        assert_eq!(buckets[6]["input"], 100);
        assert_eq!(buckets[6]["saved"], 30);
        assert_eq!(buckets[6]["requests"], 3);
        assert_eq!(buckets[5]["input"], 40);
        assert_eq!(v["totals"]["input"], 140);
        assert_eq!(v["totals"]["saved"], 30 + 12);
        assert_eq!(v["by_model"][0]["model"], "gpt-test");
        assert_eq!(v["by_model"][0]["cached"], 70);
    }

    #[test]
    fn a_year_is_53_weeks_of_days() {
        let utc = |_: i64| 0;
        let now = 1000 * 86_400 + 3600;
        let records = [
            rec(now - 370 * 86_400, 7, "proxy", 0, 0),
            rec(now - 371 * 86_400, 9, "proxy", 0, 0),
        ];
        let v = usage_series_in(&records, "1y", now, &utc).unwrap();
        let buckets = v["buckets"].as_array().unwrap();
        assert_eq!((buckets.len(), v["bucket"].as_str()), (371, Some("day")));
        assert_eq!(buckets[370]["t"], 1000 * 86_400);
        assert_eq!(
            (&buckets[0]["t"], &buckets[0]["input"]),
            (&json!(630 * 86_400), &json!(7))
        );
        assert_eq!(v["totals"]["input"], 7, "the day before is not in it");
    }

    #[test]
    fn hour_buckets_and_bad_range() {
        let utc = |_: i64| 0;
        let now = 100 * 3600 + 1800;
        let v = usage_series_in(&[rec(now, 5, "proxy", 0, 0)], "24h", now, &utc).unwrap();
        let buckets = v["buckets"].as_array().unwrap();
        assert_eq!((buckets.len(), v["bucket"].as_str()), (24, Some("hour")));
        assert_eq!(buckets[23]["t"], 100 * 3600);
        assert_eq!(buckets[0]["t"], 77 * 3600);
        assert!(usage_series(&[], "1h", now).is_err());
    }
}
