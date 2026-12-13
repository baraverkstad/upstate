use super::*;
use serde_json::{Value, json};

fn items() -> Vec<ProcItem> {
    vec![
        ProcItem {
            pid: 10,
            name: "worker".into(),
            cpu: 3661,
            rss: 1536,
            cgroup: None,
            uptime: 172800,
            warn: false,
            msg: String::new(),
        },
        ProcItem {
            pid: 20,
            name: "other".into(),
            cpu: 12,
            rss: 4096,
            cgroup: None,
            uptime: 60,
            warn: true,
            msg: String::new(),
        },
        ProcItem {
            pid: 0,
            name: "missing".into(),
            cpu: 0,
            rss: 0,
            cgroup: None,
            uptime: 0,
            warn: false,
            msg: "service not running".into(),
        },
    ]
}

fn report(json: bool, items: Vec<ProcItem>, sort: Option<SortBy>, limit: Option<usize>) -> String {
    colored::control::set_override(false);
    let mut output = Vec::new();
    {
        let format = if json { fmt::Format::json() } else { fmt::Format::text() };
        let mut format = format.with_output(&mut output);
        format.json_open("", false, true);
        printitems(&mut format, items, sort, limit);
        format.json_close(false);
        format.finish();
    }
    String::from_utf8(output).unwrap()
}

#[test]
fn json_report_fixture() {
    let output = report(true, items(), None, None);
    let value: Value = serde_json::from_str(&output).unwrap();
    let expected: Value = serde_json::from_str(include_str!("../tests/fixtures/report.json")).unwrap();
    assert_eq!(value, expected);
    assert_eq!(output.lines().count(), 1);
}

#[test]
fn empty_and_limited_reports_are_valid_json() {
    for (items, limit) in [(vec![], None), (items(), Some(0))] {
        let output = report(true, items, None, limit);
        assert_eq!(serde_json::from_str::<Value>(&output).unwrap(), json!({"services": []}));
    }
}

#[test]
fn services_sort_before_limit() {
    let unsorted = || {
        [(10, 10, 20, 20), (20, 30, 10, 30), (30, 20, 30, 10)]
            .into_iter()
            .map(|(pid, cpu, rss, uptime)| ProcItem {
                pid,
                name: format!("service-{pid}"),
                cpu,
                rss,
                cgroup: None,
                uptime,
                warn: false,
                msg: String::new(),
            })
            .collect()
    };
    for (sort, expected) in [
        (SortBy::Cpu, [20, 30, 10]),
        (SortBy::Rss, [30, 10, 20]),
        (SortBy::Uptime, [20, 10, 30]),
    ] {
        for limit in [None, Some(1), Some(2)] {
            let output = report(true, unsorted(), Some(sort), limit);
            let value: Value = serde_json::from_str(&output).unwrap();
            let pids: Vec<u64> = value["services"]
                .as_array()
                .unwrap()
                .iter()
                .map(|service| service["pid"].as_u64().unwrap())
                .collect();
            assert_eq!(pids, expected[..limit.unwrap_or(expected.len())], "{sort:?}, limit {limit:?}");
        }
    }
}

#[test]
fn explicit_service_warning_is_preserved() {
    let mut items = items();
    items[0].warn = true;
    items[0].msg = "invalid PID file /run/worker.pid".into();
    let output = report(true, items, None, Some(1));
    let value: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(value["services"][0]["warning"], "invalid PID file /run/worker.pid");
}

#[test]
fn text_report_has_no_json_delimiters() {
    assert_eq!(report(false, items(), None, None), include_str!("../tests/fixtures/report.txt"));
}

#[test]
fn cgroup_memory_is_only_in_json() {
    for (limit, expected) in [
        (proc::CgroupLimit::Bytes(8192), json!({"used": 4096, "limit": 8192})),
        (proc::CgroupLimit::Unlimited, json!({"used": 4096, "limit": null})),
        (proc::CgroupLimit::Unknown, json!({"used": 4096})),
    ] {
        let mut entries = items();
        entries[0].cgroup = Some(proc::CgroupMemory { used: 4096, limit });
        let value: Value = serde_json::from_str(&report(true, entries, None, None)).unwrap();
        assert_eq!(value["services"][0]["cgroup"], expected);
        assert!(value["services"][1].get("cgroup").is_none());
    }
    let mut entries = items();
    entries[0].cgroup = Some(proc::CgroupMemory { used: 4096, limit: proc::CgroupLimit::Unlimited });
    assert_eq!(report(false, entries, None, None), include_str!("../tests/fixtures/report.txt"));
}

#[test]
fn json_report_escapes_service_strings() {
    let name = "worker \"quoted\" \\ path\n\t\r\u{0000} café";
    let warning = "PID file \"/run/a\\b\"\nmissing";
    let error = "error\t\u{001f}";
    let mut items = items();
    items[0].name = name.into();
    items[1].msg = warning.into();
    items[2].msg = error.into();
    let output = report(true, items, None, None);
    let value: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(value["services"][0]["name"], name);
    assert_eq!(value["services"][1]["warning"], warning);
    assert_eq!(value["services"][2]["error"], error);
}

#[test]
fn elapsed_formats_boundaries() {
    for (seconds, expected) in [
        (0, "00:00:00"),
        (59, "00:00:59"),
        (3600, "01:00:00"),
        (86399, "23:59:59"),
        (86400, "1 days"),
    ] {
        assert_eq!(elapsed(seconds), expected);
    }
}

#[test]
fn failed_collection_does_not_publish_partial_json() {
    let mut output = Vec::new();
    let mut format = fmt::Format::json().with_output(&mut output);
    let result = write_report(&mut format, |format| {
        format.json_open("", false, true);
        format.json_key_val("cores", 4);
        Err::<(), _>("collection failed")
    });
    assert_eq!(result, Err("collection failed"));
    drop(format);
    assert!(output.is_empty());
}

#[test]
fn collected_timestamp_is_rfc3339_utc() {
    let value = collected_timestamp();
    assert_eq!(value.len(), 20);
    assert_eq!(&value[4..5], "-");
    assert_eq!(&value[10..11], "T");
    assert_eq!(&value[19..20], "Z");
}

#[test]
fn civil_date_conversion_handles_epoch_and_leap_days() {
    assert_eq!(civil_from_days(0), (1970, 1, 1));
    assert_eq!(civil_from_days(11_016), (2000, 2, 29));
    assert_eq!(civil_from_days(19_782), (2024, 2, 29));
}

#[test]
fn machine_identity_has_expected_fields_and_nulls_are_valid_json() {
    let mut output = Vec::new();
    {
        let mut format = fmt::Format::json().with_output(&mut output);
        format.json_open("", false, true);
        machine_identity(&mut format);
        format.json_key_str("collected", collected_timestamp());
        format.json_close(false);
        format.finish();
    }
    let output = String::from_utf8(output).unwrap();
    let value: Value = serde_json::from_str(&output).unwrap();
    for key in ["hostname", "os", "kernel", "architecture", "collected"] {
        assert!(value.get(key).is_some(), "missing {key}");
    }
    assert!(value["collected"].as_str().unwrap().ends_with('Z'));
}
