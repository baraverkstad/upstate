use crate::conf::{Limits, Threshold};
use crate::fmt::Format;
use humansize::{BINARY, FormatSizeOptions, format_size};
use sysinfo::{Disks, LoadAvg};

#[derive(Debug)]
struct Violation {
    metric: &'static str,
    mount: Option<String>,
    value: Result<Failure, &'static str>,
}

#[derive(Debug)]
enum Failure {
    Bytes { actual: u64, min: u64 },
    Percent { actual: f64, min: f64 },
    Load { actual: f64, max: f64 },
}

fn minimum(
    metric: &'static str,
    mount: Option<String>,
    threshold: Threshold,
    available: u64,
    total: u64,
) -> Option<Violation> {
    if total == 0 {
        return Some(Violation { metric, mount, value: Err("metric unavailable") });
    }
    let value = match threshold {
        Threshold::Bytes(min) => (available < min).then_some(Failure::Bytes { actual: available, min }),
        Threshold::Percent(min) => {
            let actual = 100.0 * available as f64 / total as f64;
            (actual < min).then_some(Failure::Percent { actual, min })
        }
    };
    value.map(|value| Violation { metric, mount, value: Ok(value) })
}

fn evaluate(limits: &Limits, memory: (u64, u64), load: Option<LoadAvg>, disks: Option<&Disks>) -> Vec<Violation> {
    let mut violations = Vec::new();
    if let Some(threshold) = limits.memory {
        violations.extend(minimum("memory.avail", None, threshold, memory.0, memory.1));
    }
    for (index, metric) in ["loadavg.1m", "loadavg.5m", "loadavg.15m"].into_iter().enumerate() {
        if let Some(max) = limits.load[index] {
            let actual = load.as_ref().map(|load| [load.one, load.five, load.fifteen][index]);
            match actual.filter(|v| v.is_finite()) {
                Some(actual) if actual > max => {
                    violations.push(Violation { metric, mount: None, value: Ok(Failure::Load { actual, max }) })
                }
                None => violations.push(Violation { metric, mount: None, value: Err("metric unavailable") }),
                _ => {}
            }
        }
    }
    for (mount, threshold) in &limits.storage {
        let disk = disks.and_then(|disks| {
            disks
                .iter()
                .find(|disk| disk.mount_point().as_os_str() == std::ffi::OsStr::new(mount))
        });
        match (disks, disk, threshold) {
            (None, _, _) => violations.push(Violation {
                metric: "storage.mount",
                mount: Some(mount.clone()),
                value: Err("storage unavailable"),
            }),
            (_, None, _) => violations.push(Violation {
                metric: "storage.mount",
                mount: Some(mount.clone()),
                value: Err("mount not found"),
            }),
            (_, Some(disk), Some(threshold)) => violations.extend(minimum(
                "storage.free",
                Some(mount.clone()),
                *threshold,
                disk.available_space(),
                disk.total_space(),
            )),
            _ => {}
        }
    }
    violations
}

pub fn report(
    fmt: &mut Format,
    limits: &Limits,
    memory: (u64, u64),
    load: Option<LoadAvg>,
    disks: Option<&Disks>,
) -> usize {
    let violations = evaluate(limits, memory, load, disks);
    if violations.is_empty() {
        return 0;
    }
    fmt.json_open("violations", true, true);
    for violation in &violations {
        let label = match &violation.mount {
            Some(mount) => format!("{} ({mount})", violation.metric),
            None => violation.metric.to_string(),
        };
        fmt.json_open("", false, false);
        fmt.json_key_str("metric", violation.metric);
        if let Some(mount) = &violation.mount {
            fmt.json_key_str("mount", mount);
        }
        let detail = match violation.value {
            Ok(Failure::Bytes { actual, min }) => {
                fmt.json_key_val("actual", actual);
                fmt.json_key_val("min", min);
                fmt.json_key_str("unit", "bytes");
                let sizes = FormatSizeOptions::from(BINARY).decimal_places(1);
                let (a, b) = (format_size(actual, sizes), format_size(min, sizes));
                if a == b {
                    format!("{actual} bytes (< {min} bytes limit)")
                } else {
                    format!("{a} (< {b} limit)")
                }
            }
            Ok(Failure::Percent { actual, min }) => {
                fmt.json_key_val("actual", actual);
                fmt.json_key_val("min", min);
                fmt.json_key_str("unit", "percent");
                if (actual * 10.0).round() / 10.0 >= min {
                    format!("{actual}% (< {min}% limit)")
                } else {
                    format!("{actual:.1}% (< {min}% limit)")
                }
            }
            Ok(Failure::Load { actual, max }) => {
                fmt.json_key_val("actual", actual);
                fmt.json_key_val("max", max);
                fmt.json_key_str("unit", "load");
                if (actual * 100.0).round() / 100.0 <= max {
                    format!("{actual} (> {max} limit)")
                } else {
                    format!("{actual:.2} (> {max} limit)")
                }
            }
            Err(error) => {
                fmt.json_key_str("error", error);
                error.to_string()
            }
        };
        fmt.text_proc_err(label, detail);
        fmt.json_close(false);
    }
    fmt.json_close(true);
    violations.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thresholds_use_raw_values_and_allow_equality() {
        let limits = Limits {
            memory: Some(Threshold::Percent(10.0)),
            load: [Some(1.0), Some(2.0), None],
            ..Limits::default()
        };
        let load = || LoadAvg { one: 1.0, five: 2.001, fifteen: 0.0 };
        let violations = evaluate(&limits, (100, 1000), Some(load()), None);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].metric, "loadavg.5m");
        let violations = evaluate(&limits, (99, 1000), Some(load()), None);
        assert_eq!(violations.len(), 2);
        assert_eq!(violations[0].metric, "memory.avail");
        assert!(minimum("memory.avail", None, Threshold::Bytes(100), 100, 1000).is_none());
        assert!(minimum("memory.avail", None, Threshold::Bytes(100), 99, 1000).is_some());
    }

    #[test]
    fn text_keeps_close_failures_distinguishable() {
        let limits = Limits {
            memory: Some(Threshold::Percent(10.0)),
            load: [Some(1.0), None, None],
            ..Limits::default()
        };
        let load = LoadAvg { one: 1.001, five: 0.0, fifteen: 0.0 };
        let mut output = Vec::new();
        report(
            &mut Format::text().with_output(&mut output),
            &limits,
            (999, 10000),
            Some(load),
            None,
        );
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("9.99% (< 10% limit)"));
        assert!(text.contains("1.001 (> 1 limit)"));
    }

    #[test]
    fn unavailable_metrics_and_missing_mounts_are_counted() {
        let mut limits = Limits {
            memory: Some(Threshold::Bytes(1)),
            load: [Some(1.0), None, Some(2.0)],
            ..Limits::default()
        };
        limits.storage.insert("/missing".into(), None);
        let disks = Disks::new().unwrap();
        let violations = evaluate(&limits, (0, 0), None, Some(&disks));
        assert_eq!(violations.len(), 4);
        assert_eq!(violations[3].metric, "storage.mount");
        assert!(violations.iter().all(|v| v.value.is_err()));
    }

    #[test]
    fn json_violations_include_values_and_errors() {
        let mut limits = Limits { memory: Some(Threshold::Bytes(100)), ..Limits::default() };
        limits.storage.insert("/missing".into(), None);
        let disks = Disks::new().unwrap();
        let mut output = Vec::new();
        {
            let mut fmt = Format::json().with_output(&mut output);
            fmt.json_open("", false, true);
            assert_eq!(report(&mut fmt, &limits, (99, 1000), None, Some(&disks)), 2);
            fmt.json_close(false);
            fmt.finish();
        }
        let json: serde_json::Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(
            json["violations"][0],
            serde_json::json!({"metric":"memory.avail", "actual":99, "min":100, "unit":"bytes"})
        );
        assert_eq!(
            json["violations"][1],
            serde_json::json!({"metric":"storage.mount", "mount":"/missing", "error":"mount not found"})
        );
    }
}
