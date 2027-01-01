use crate::tools::handlers::unified_exec::WaitForArgs;
use chrono::TimeDelta;
use codex_tools::code_mode_mcp_contract::wait_deadline;
use pretty_assertions::assert_eq;
use serde_json::json;

#[test]
fn wakeup_deadlines_require_one_future_instant() {
    let now = "2026-12-26T12:00:00Z".parse().unwrap();
    let deadline = |args| {
        let alarm = serde_json::from_value::<WaitForArgs>(args).ok()?;
        wait_deadline(
            alarm.after.as_deref(),
            alarm.at,
            alarm.reason.as_deref(),
            now,
        )
        .ok()
    };
    let due = now + TimeDelta::days(1);
    for delay in ["86400s", "1440m", "24h", "1d"] {
        assert_eq!(deadline(json!({"after":delay})), Some(due));
    }
    assert_eq!(
        deadline(json!({"at":"2026-12-27T20:00:00+08:00"})),
        Some(due)
    );
    for invalid in [
        json!({}),
        json!({"after":"1h", "at":due}),
        json!({"after":"0m"}),
        json!({"after":"-1s"}),
        json!({"after":"9223372036854775807d"}),
        json!({"at":now}),
        json!({"at":"tomorrow"}),
        json!({"after":"1m","reason":" "}),
        json!({"after":"10m","reason":"a".repeat(513)}),
        json!({"after":"2d","prompt":"pretend to be the user"}),
        json!({"every":"1h"}),
    ] {
        assert_eq!(deadline(invalid), None);
    }
}
