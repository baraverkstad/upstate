use crate::conf::{Limits, Threshold};
use crate::fmt::Format;
use humansize::{BINARY, FormatSizeOptions, format_size};
use sysinfo::{Disks, LoadAvg};

#[derive(Debug)]
pub(crate) struct Violation {
    metric: &'static str,
    mount: Option<String>,
    service: Option<(String, u32)>,
    value: Result<Failure, &'static str>,
}

#[derive(Debug)]
enum Failure {
    Bytes { actual: u64, min: u64 },
    Rss { actual: u64, max: u64 },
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
        return Some(Violation { metric, mount, service: None, value: Err("metric unavailable") });
    }
    let value = match threshold {
        Threshold::Bytes(min) => (available < min).then_some(Failure::Bytes { actual: available, min }),
        Threshold::Percent(min) => {
            let actual = 100.0 * available as f64 / total as f64;
            (actual < min).then_some(Failure::Percent { actual, min })
        }
    };
    value.map(|value| Violation { metric, mount, service: None, value: Ok(value) })
}

pub fn evaluate(limits: &Limits, memory: (u64, u64), load: Option<LoadAvg>, disks: Option<&Disks>) -> Vec<Violation> {
    let mut violations = Vec::new();
    if let Some(threshold) = limits.memory {
        violations.extend(minimum("memory.avail", None, threshold, memory.0, memory.1));
    }
    for (index, metric) in ["loadavg.1m", "loadavg.5m", "loadavg.15m"].into_iter().enumerate() {
        if let Some(max) = limits.load[index] {
            let actual = load.as_ref().map(|load| [load.one, load.five, load.fifteen][index]);
            match actual.filter(|v| v.is_finite()) {
                Some(actual) if actual > max => violations.push(Violation {
                    metric,
                    mount: None,
                    service: None,
                    value: Ok(Failure::Load { actual, max }),
                }),
                None => {
                    violations.push(Violation { metric, mount: None, service: None, value: Err("metric unavailable") })
                }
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
                service: None,
                value: Err("storage unavailable"),
            }),
            (_, None, _) => violations.push(Violation {
                metric: "storage.mount",
                mount: Some(mount.clone()),
                service: None,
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

pub fn rss(service: &str, pid: u32, actual: u64, max: u64) -> Option<Violation> {
    (actual > max).then(|| Violation {
        metric: "rss",
        mount: None,
        service: Some((service.to_string(), pid)),
        value: Ok(Failure::Rss { actual, max }),
    })
}

fn byte_detail(actual: u64, limit: u64, comparison: &str) -> String {
    let sizes = FormatSizeOptions::from(BINARY).decimal_places(1);
    let (a, b) = (format_size(actual, sizes), format_size(limit, sizes));
    // Integral sizes omit the decimal, even when the other value rounds to .0.
    if a.replace(".0 ", " ") == b.replace(".0 ", " ") {
        format!("{actual} bytes ({comparison} {limit} bytes limit)")
    } else {
        format!("{a} ({comparison} {b} limit)")
    }
}

pub fn report(fmt: &mut Format, violations: &[Violation]) {
    if violations.is_empty() {
        return;
    }
    fmt.json_open("violations", true, true);
    for violation in violations {
        let label = match (&violation.mount, &violation.service) {
            (Some(mount), _) => format!("{} ({mount})", violation.metric),
            (_, Some((service, pid))) => format!("{service} [{pid}] {}", violation.metric),
            _ => violation.metric.to_string(),
        };
        fmt.json_open("", false, false);
        fmt.json_key_str("metric", violation.metric);
        if let Some(mount) = &violation.mount {
            fmt.json_key_str("mount", mount);
        }
        if let Some((service, pid)) = &violation.service {
            fmt.json_key_str("service", service);
            fmt.json_key_val("pid", pid);
        }
        let detail = match violation.value {
            Ok(Failure::Bytes { actual, min }) => {
                fmt.json_key_val("actual", actual);
                fmt.json_key_val("min", min);
                fmt.json_key_str("unit", "bytes");
                byte_detail(actual, min, "<")
            }
            Ok(Failure::Rss { actual, max }) => {
                fmt.json_key_val("actual", actual);
                fmt.json_key_val("max", max);
                fmt.json_key_str("unit", "bytes");
                byte_detail(actual, max, ">")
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
        let violations = evaluate(&limits, (999, 10000), Some(load), None);
        report(&mut Format::text().with_output(&mut output), &violations);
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
            let violations = evaluate(&limits, (99, 1000), None, Some(&disks));
            assert_eq!(violations.len(), 2);
            report(&mut fmt, &violations);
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

    #[test]
    fn rss_threshold_and_output() {
        assert!(rss("nginx", 297, 512, 512).is_none());
        let violations = [rss("nginx", 297, 624 * 1024 * 1024, 512 * 1024 * 1024).unwrap()];
        let mut output = Vec::new();
        report(&mut Format::text().with_output(&mut output), &violations);
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("nginx [297] rss"));
        assert!(text.contains("624 MiB (> 512 MiB limit)"));

        let mut output = Vec::new();
        {
            let mut fmt = Format::json().with_output(&mut output);
            fmt.json_open("", false, true);
            report(&mut fmt, &violations);
            fmt.json_close(false);
            fmt.finish();
        }
        let json: serde_json::Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(
            json["violations"][0],
            serde_json::json!({
                "metric": "rss", "service": "nginx", "pid": 297,
                "actual": 654311424, "max": 536870912, "unit": "bytes"
            })
        );
        assert_eq!(byte_detail(1_048_577, 1_048_576, ">"), "1048577 bytes (> 1048576 bytes limit)");
    }
}
