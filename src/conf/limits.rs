use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, de};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Threshold {
    Bytes(u64),
    Percent(f64),
}

impl<'de> Deserialize<'de> for Threshold {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        parse_threshold(&value, true).map_err(de::Error::custom)
    }
}

fn parse_threshold(value: &str, round_up: bool) -> Result<Threshold, String> {
    let invalid = || format!("invalid threshold: {value}");
    let (index, _) = value.char_indices().last().ok_or_else(invalid)?;
    let (number, unit) = value.split_at(index);
    if !number.bytes().all(|c| c.is_ascii_digit() || c == b'.')
        || number.is_empty()
        || number.starts_with('.')
        || number.ends_with('.')
        || number.matches('.').count() > 1
    {
        return Err(invalid());
    }
    if unit == "%" {
        let percent: f64 = number.parse().map_err(|_| invalid())?;
        let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
        let whole = whole.trim_start_matches('0');
        let in_range = whole.len() < 3 || (whole == "100" && fraction.bytes().all(|c| c == b'0'));
        return if percent.is_finite() && in_range {
            Ok(Threshold::Percent(percent))
        } else {
            Err(invalid())
        };
    }
    let power = match unit {
        "K" => 1,
        "M" => 2,
        "G" => 3,
        "T" => 4,
        _ => return Err(invalid()),
    };
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    let whole: u128 = whole.parse().map_err(|_| invalid())?;
    let scale = 1024u128.pow(power);
    let mut bytes = whole.checked_mul(scale).ok_or_else(invalid)?;
    if !fraction.is_empty() {
        let numerator: u128 = fraction.parse().map_err(|_| invalid())?;
        let divisor = 10u128.checked_pow(fraction.len() as u32).ok_or_else(invalid)?;
        let scaled = numerator.checked_mul(scale).ok_or_else(invalid)?;
        let fractional_bytes = if round_up { scaled.div_ceil(divisor) } else { scaled / divisor };
        bytes = bytes.checked_add(fractional_bytes).ok_or_else(invalid)?;
    }
    Ok(Threshold::Bytes(u64::try_from(bytes).map_err(|_| invalid())?))
}

#[derive(Debug, Default)]
pub struct Limits {
    pub memory: Option<Threshold>,
    pub load: [Option<f64>; 3],
    pub storage: BTreeMap<String, Option<Threshold>>,
}

#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(super) struct ServiceLimits {
    pub(super) rss: Rss,
}

#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Rss {
    #[serde(deserialize_with = "byte_threshold")]
    pub(super) max: Option<u64>,
}

fn byte_threshold<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u64>, D::Error> {
    let value = String::deserialize(deserializer)?;
    match parse_threshold(&value, false).map_err(de::Error::custom)? {
        Threshold::Bytes(bytes) => Ok(Some(bytes)),
        Threshold::Percent(_) => Err(de::Error::custom("RSS maximum must be a binary size")),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct LimitsFragment {
    memory: Memory,
    loadavg: Load,
    storage: Vec<Storage>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Memory {
    avail: Minimum,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Minimum {
    min: Option<Threshold>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Load {
    #[serde(rename = "1m")]
    one: Maximum,
    #[serde(rename = "5m")]
    five: Maximum,
    #[serde(rename = "15m")]
    fifteen: Maximum,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Maximum {
    #[serde(deserialize_with = "nonnegative")]
    max: Option<f64>,
}

fn nonnegative<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<f64>, D::Error> {
    let value = f64::deserialize(deserializer)?;
    if value.is_finite() && value >= 0.0 {
        Ok(Some(value))
    } else {
        Err(de::Error::custom("load maximum must be finite and nonnegative"))
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Storage {
    #[serde(deserialize_with = "absolute_mount")]
    mount: String,
    #[serde(default)]
    free: Minimum,
}

fn absolute_mount<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let mount = String::deserialize(deserializer)?;
    if std::path::Path::new(&mount).is_absolute() {
        Ok(mount)
    } else {
        Err(de::Error::custom("storage mount must be an absolute path"))
    }
}

impl Limits {
    pub(super) fn merge(&mut self, fragment: LimitsFragment) {
        if let Some(memory) = fragment.memory.avail.min {
            self.memory = Some(memory);
        }
        for (old, new) in self.load.iter_mut().zip([
            fragment.loadavg.one.max,
            fragment.loadavg.five.max,
            fragment.loadavg.fifteen.max,
        ]) {
            if new.is_some() {
                *old = new;
            }
        }
        for storage in fragment.storage {
            self.storage.insert(storage.mount, storage.free.min);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(input: &str) -> Result<LimitsFragment, toml::de::Error> {
        toml::from_str(input)
    }

    #[test]
    fn merges_by_metric_and_exact_mount() {
        let mut limits = Limits::default();
        limits.merge(parse("memory.avail.min = '1.5G'\nloadavg.1m.max = 6\nloadavg.5m.max = 3.5\n[[storage]]\nmount = '/'\nfree.min = '10G'\n[[storage]]\nmount = '/data'\n").unwrap());
        limits.merge(parse("memory.avail.min = '10%'\nloadavg.1m.max = 0\n[[storage]]\nmount = '/'\n[[storage]]\nmount = '/data/'\nfree.min = '1K'\n").unwrap());
        assert_eq!(limits.memory, Some(Threshold::Percent(10.0)));
        assert_eq!(limits.load, [Some(0.0), Some(3.5), None]);
        assert_eq!(limits.storage.get("/"), Some(&None));
        assert_eq!(limits.storage.get("/data"), Some(&None));
        assert_eq!(limits.storage.get("/data/"), Some(&Some(Threshold::Bytes(1024))));
    }

    #[test]
    fn accepts_sizes_and_percent_boundaries() {
        for (text, expected) in [
            ("1.5G", Threshold::Bytes(1610612736)),
            ("0.1K", Threshold::Bytes(103)),
            ("2T", Threshold::Bytes(2 * 1024u64.pow(4))),
            ("0%", Threshold::Percent(0.0)),
            ("100%", Threshold::Percent(100.0)),
        ] {
            let parsed = parse(&format!("memory.avail.min = '{text}'")).unwrap();
            assert_eq!(parsed.memory.avail.min, Some(expected));
        }
    }

    #[test]
    fn rejects_invalid_limits() {
        for input in [
            "memory.avail.min = '101%'",
            "memory.avail.min = '-1G'",
            "memory.avail.min = 'NaN%'",
            "memory.avail.min = '1GB'",
            "memory.avail.min = '18446744073709551616T'",
            "memory.avail.min = '1é'",
            "memory.avail.min = ['1G', '10%']",
            "memory.avail.min = 1",
            "memory.available.min = '1G'",
            "loadavg.1m.max = -1",
            "loadavg.1m.max = inf",
            "loadavg.2m.max = 1",
            "[[storage]]\nfree.min = '1G'",
            "[[storage]]\nmount = '/'\nfree.max = '1G'",
            "[[storage]]\nmount = ''",
            "[[storage]]\nmount = 'relative'",
            "memory.avail.min = '100.000000000000001%'",
        ] {
            assert!(parse(input).is_err(), "accepted {input}");
        }
    }
}
