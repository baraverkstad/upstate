use colored::Colorize;
use humansize::{BINARY, FormatSizeOptions, format_size};
use indoc::indoc;
use std::collections;
use std::fmt::Display;
use std::process;
use std::time;
use sysinfo::*;

mod conf;
mod fmt;
mod limits;
mod proc;

#[cfg(test)]
mod tests;

use conf::SortBy;

struct ProcItem {
    pid: u32,
    name: String,
    cpu: u64,
    rss: u64,
    cgroup: Option<proc::CgroupMemory>,
    uptime: u64,
    warn: bool,
    msg: String,
}

fn error<T: Display>(msg: T) {
    eprintln!("\n{}: {}", "ERROR".red(), msg);
}

fn warning<T: Display>(msg: T) {
    eprintln!("{}: {}", "WARNING".yellow(), msg);
}

fn usage() {
    eprint!(indoc! {r#"
        Prints a machine and service status report.

        Syntax: upstate [options]

        Options:
          --help        Show usage information (also -h and -?).
          --version     Show version information.
          --no-summary  Exclude machine status from output.
          --no-services Exclude services list from output.
          --limited     Show configured services only.
          --complete    Show all services (default).
          --sort=<key>  Sort services by cpu, rss, or uptime.
          --limit=<n>   Limit the number of services shown.
          --json        Print the report in JSON output format.

        Returns:
          Non-zero if a required service is missing or a resource check fails.

        Files:
          etc/upstate.toml
          etc/upstate.conf (legacy)
          etc/upstate.toml.d/
          etc/upstate.conf.d/ (legacy)
    "#});
}

fn main() -> Result<(), sysinfo::Error> {
    if std::env::args().skip(1).any(|arg| arg == "--version") {
        eprintln!("Upstate ({}, {}, @{})", env!("VERSION"), env!("DATE"), env!("COMMIT"));
        eprintln!("# Server metrics for man & machine. See --help for details.");
        process::exit(0);
    }
    let config = conf::Config::new().unwrap_or_else(|err| {
        if err.kind() == std::io::ErrorKind::InvalidData {
            error(err);
            process::exit(1);
        }
        warning(err);
        conf::Config::empty()
    });
    let mut summary = config.display_summary != conf::SummaryDisplay::None;
    let mut services_mode = config.display_services;
    let mut fmt = if config.format == conf::OutputFormat::Json {
        fmt::Format::json()
    } else {
        fmt::Format::text()
    };
    let mut sort = config.sort;
    let mut limit = config.limit;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--no-summary" => summary = false,
            "--no-services" => services_mode = conf::ServiceDisplay::None,
            "--limited" => services_mode = conf::ServiceDisplay::Required,
            "--complete" => services_mode = conf::ServiceDisplay::All,
            "--json" => fmt = fmt::Format::json(),
            "--help" | "-h" | "-?" => {
                usage();
                process::exit(0);
            }
            s if s.starts_with("--sort=") => {
                sort = match s.trim_start_matches("--sort=") {
                    "cpu" => Some(conf::SortBy::Cpu),
                    "rss" | "mem" => Some(conf::SortBy::Rss),
                    "time" | "uptime" => Some(conf::SortBy::Uptime),
                    _ => {
                        error(format!("invalid sort option: {}", s));
                        process::exit(1);
                    }
                };
            }
            s if s.starts_with("--limit=") => {
                limit = match s.trim_start_matches("--limit=").parse() {
                    Ok(n) => Some(n),
                    Err(_) => {
                        error(format!("invalid limit option: {}", s));
                        process::exit(1);
                    }
                };
            }
            unknown => {
                usage();
                error(format!("invalid command-line argument: {}", unknown));
                process::exit(1);
            }
        }
    }
    let refresh = RefreshKind::everything()
        .with_processes(ProcessRefreshKind::everything().without_gpu_usage().without_gpu_memory());
    let sys = System::new_with_specifics(refresh)?;
    let ret = write_report(&mut fmt, |fmt| {
        fmt.json_open("", false, true);
        let mut violations = if summary {
            if fmt.is_json() {
                machine_identity(fmt);
            }
            let load = match System::load_average() {
                Ok(value) => Some(value),
                Err(_) if config.limits.load.iter().any(Option::is_some) => None,
                Err(err) => return Err(err),
            };
            cpusummary(&sys, fmt, load.as_ref())?;
            memsummary(&sys, fmt);
            let disks = match Disks::new_with_refreshed_list() {
                Ok(value) => Some(value),
                Err(_) if !config.limits.storage.is_empty() => None,
                Err(err) => return Err(err),
            };
            storagesummary(fmt, disks.as_ref());
            limits::evaluate(
                &config.limits,
                (sys.available_memory(), sys.total_memory()),
                load,
                disks.as_ref(),
            )
        } else {
            Vec::new()
        };
        let mut missing = 0;
        if services_mode != conf::ServiceDisplay::None {
            let show_all = services_mode == conf::ServiceDisplay::All;
            missing = procsummary(&sys, fmt, &config, show_all, sort, limit, &mut violations);
        }
        limits::report(fmt, &violations);
        if fmt.is_json() {
            fmt.json_key_str("collected", collected_timestamp());
        }
        fmt.json_close(false);
        Ok::<_, sysinfo::Error>((missing + violations.len()).min(255) as i32)
    })?;
    process::exit(ret);
}

fn machine_identity(fmt: &mut fmt::Format) {
    let hostname = System::host_name().ok();
    fmt.json_key_opt_str("hostname", hostname.as_deref());
    fmt.json_open("os", false, false);
    let name = System::name().ok();
    let version = System::os_version().ok();
    fmt.json_key_opt_str("name", name.as_deref());
    fmt.json_key_opt_str("version", version.as_deref());
    fmt.json_close(false);
    let kernel = System::kernel_version().ok();
    fmt.json_key_opt_str("kernel", kernel.as_deref());
    let architecture = System::cpu_arch();
    fmt.json_key_opt_str("architecture", Some(&architecture));
}

fn collected_timestamp() -> String {
    let seconds = time::SystemTime::now()
        .duration_since(time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = (seconds / 86_400) as i64;
    let day_seconds = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        day_seconds / 3600,
        day_seconds / 60 % 60,
        day_seconds % 60
    )
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    (year, month, day)
}

fn write_report<T, E>(fmt: &mut fmt::Format, collect: impl FnOnce(&mut fmt::Format) -> Result<T, E>) -> Result<T, E> {
    let result = collect(fmt)?;
    fmt.finish();
    Ok(result)
}

fn elapsed(secs: u64) -> String {
    let mins = secs / 60;
    let hours = mins / 60;
    let days = hours / 24;
    if days > 0 {
        format!("{} days", days)
    } else {
        format!("{:02}:{:02}:{:02}", hours, mins % 60, secs % 60)
    }
}

fn cpusummary(sys: &System, fmt: &mut fmt::Format, loadavg: Option<&LoadAvg>) -> Result<(), sysinfo::Error> {
    let cores = System::physical_core_count().unwrap_or(1);
    let uptime = System::uptime()?;
    let load = loadavg.map(|loadavg| format!("{:.2}, {:.2}, {:.2}", loadavg.one, loadavg.five, loadavg.fifteen));
    let procs = sys.processes().len();
    let detail = [
        format!("up {}", elapsed(uptime)),
        format!("{} processes", procs),
        format!("{} cores", cores),
    ];
    fmt.text_summary("loadavg:", load.as_deref().unwrap_or("unavailable"), &detail.join(" \u{2219} "));
    fmt.json_key_val("cores", cores);
    fmt.json_key_val("cpus", sys.cpus().len());
    fmt.json_key_val("uptime", uptime);
    fmt.json_key_val(
        "loadavg",
        load.map(|load| format!("[{load}]")).unwrap_or_else(|| "null".to_string()),
    );
    fmt.json_key_val("processes", procs);
    Ok(())
}

fn memsummary(sys: &System, fmt: &mut fmt::Format) {
    let sizefmt = FormatSizeOptions::from(BINARY).decimal_places(1);
    let total = sys.total_memory();
    let avail = sys.available_memory();
    let availpct = 100_f64 * avail as f64 / total as f64;
    let used = sys.used_memory();
    let swap = sys.used_swap();
    let mem = format!("{} ({:.1}%) avail", format_size(avail, sizefmt), availpct);
    let mut detail = vec![
        format!("{} used", format_size(used, sizefmt)),
        format!("{} total", format_size(total, sizefmt)),
    ];
    if swap > 0 {
        detail.insert(1, format!("{} swap", format_size(swap, sizefmt)));
    }
    fmt.text_summary("memory:", &mem, &detail.join(" \u{2219} "));
    fmt.json_open("memory", false, true);
    fmt.json_key_val("total", total);
    fmt.json_key_val("avail", avail);
    fmt.json_key_val("used", used);
    fmt.json_key_val("swap", swap);
    fmt.json_close(false);
}

fn storagesummary(fmt: &mut fmt::Format, disks: Option<&Disks>) {
    let sizefmt = FormatSizeOptions::from(BINARY).decimal_places(1);
    let mut devices = collections::HashSet::new();
    fmt.json_open("storage", true, true);
    for disk in disks.into_iter().flat_map(|disks| disks.iter()) {
        if let DiskKind::Unknown(_) = disk.kind() {
            continue;
        } else if devices.contains(disk.name()) {
            continue;
        } else {
            devices.insert(disk.name());
        }
        let total = disk.total_space();
        let avail = disk.available_space();
        let availpct = 100_f64 * avail as f64 / total as f64;
        let info = format!("{} ({:.1}%) free", format_size(avail, sizefmt), availpct);
        let detail = [
            format!("{} used", format_size(total - avail, sizefmt)),
            format!("{} total", format_size(total, sizefmt)),
            format!("on {}", disk.mount_point().display()),
        ];
        fmt.text_summary("storage:", &info, &detail.join(" \u{2219} "));
        fmt.json_open("", false, false);
        fmt.json_key_val("total", total);
        fmt.json_key_val("used", total - avail);
        fmt.json_key_val("free", avail);
        fmt.json_key_str("dev", disk.name().to_str().unwrap_or(""));
        fmt.json_key_str("mount", disk.mount_point().display());
        fmt.json_close(false);
    }
    fmt.json_close(true);
}

fn procsummary(
    sys: &System,
    fmt: &mut fmt::Format,
    conf: &conf::Config,
    all: bool,
    sort: Option<SortBy>,
    limit: Option<usize>,
    violations: &mut Vec<limits::Violation>,
) -> usize {
    let now = time::SystemTime::now();
    let epoch = now.duration_since(time::UNIX_EPOCH).unwrap_or_default().as_secs();
    let procs = proc::ProcessMap::new(sys);
    let mut services = procs.services();
    services.sort();
    let mut names = collections::HashMap::new();
    if all || conf.needs_service_names(&procs) {
        for &pid in &services {
            let Some(process) = sys.process(Pid::from_u32(pid)) else { continue };
            if process.exe().is_none() && process.memory() == 0 {
                continue;
            }
            names.insert(pid, procs.raw_service_name(pid, process.name().to_str().unwrap_or_default()));
        }
    }
    let mut name_replacements = collections::HashMap::new();
    let mut unavailable_runtimes = collections::HashSet::new();
    for runtime in ["docker", "podman"] {
        if conf.needs_runtime(runtime, &procs) || names.values().any(|name| name.starts_with(&format!("{runtime}/"))) {
            if let Some(runtime_names) = proc::runtime_names(runtime) {
                name_replacements.extend(runtime_names);
            } else {
                unavailable_runtimes.insert(runtime);
            }
        }
    }
    for name in names.values_mut() {
        *name = proc::resolve_service_name(name, &name_replacements);
    }
    let mut rss_by_pid = collections::HashMap::new();
    let mut items = vec![];
    let mut errors = 0;

    // Configured services
    for (title, pid, err, rss_max) in conf.service_matches(&procs, &names, &unavailable_runtimes) {
        if pid == 0 {
            items.push(ProcItem {
                pid: 0,
                name: title,
                cpu: 0,
                rss: 0,
                cgroup: None,
                uptime: 0,
                warn: false,
                msg: err,
            });
            errors += 1;
            continue;
        }
        // Display each PID once, but check every matching service definition.
        let rss = rss_by_pid.entry(pid).or_insert_with(|| {
            let (cpu, rss) = procs.stat(&pid);
            if let Some(proc) = sys.process(Pid::from_u32(pid)) {
                items.push(ProcItem {
                    pid,
                    name: title.clone(),
                    cpu,
                    rss,
                    cgroup: fmt.is_json().then(|| procs.cgroup_memory(pid)).flatten(),
                    uptime: epoch - proc.start_time(),
                    warn: !err.is_empty(),
                    msg: err,
                });
            }
            rss
        });
        if let Some(max) = rss_max {
            violations.extend(limits::rss(&title, pid, *rss, max));
        }
    }

    // Other services
    for pid in services {
        if all
            && !rss_by_pid.contains_key(&pid)
            && let Some(name) = names.get(&pid)
            && let Some(proc) = sys.process(Pid::from_u32(pid))
        {
            let uptime = epoch - proc.start_time();
            let (cputime, rssbytes) = procs.stat(&pid);
            items.push(ProcItem {
                pid,
                name: name.clone(),
                cpu: cputime,
                rss: rssbytes,
                cgroup: fmt.is_json().then(|| procs.cgroup_memory(pid)).flatten(),
                uptime,
                warn: true,
                msg: String::new(),
            });
        }
    }

    printitems(fmt, items, sort, limit);
    errors
}

fn printitems(fmt: &mut fmt::Format, mut items: Vec<ProcItem>, sort: Option<SortBy>, limit: Option<usize>) {
    if let Some(s) = sort {
        items.sort_by(|a, b| match s {
            SortBy::Cpu => b.cpu.cmp(&a.cpu),
            SortBy::Rss => b.rss.cmp(&a.rss),
            SortBy::Uptime => b.uptime.cmp(&a.uptime),
        });
    }
    if let Some(n) = limit
        && n < items.len()
    {
        items.truncate(n);
    }

    // Print
    fmt.json_open("services", true, true);
    for item in items {
        printitem(fmt, item);
    }
    fmt.json_close(true);
}

fn printitem(fmt: &mut fmt::Format, item: ProcItem) {
    let sizefmt = FormatSizeOptions::from(BINARY).decimal_places(1);
    let label = format!("{} [{}]", item.name, item.pid);
    let detail = [
        format!("cpu {}", elapsed(item.cpu)),
        format!("up {}", elapsed(item.uptime)),
        format!("{} rss", format_size(item.rss, sizefmt)),
    ];
    if item.pid == 0 {
        fmt.text_proc_err(label, item.msg.clone());
    } else if item.warn {
        fmt.text_proc_warn(label, detail.join(" \u{2219} "));
        if !item.msg.is_empty() {
            fmt.text_proc_more("Warning:", item.msg.clone());
        }
    } else {
        fmt.text_proc_ok(label, detail.join(" \u{2219} "));
    }
    fmt.json_open("", false, false);
    fmt.json_key_val("pid", item.pid);
    fmt.json_key_str("name", item.name);
    if item.pid == 0 {
        fmt.json_key_str("error", item.msg.clone());
    } else {
        fmt.json_key_val("cputime", item.cpu);
        fmt.json_key_val("uptime", item.uptime);
        fmt.json_key_val("rss", item.rss);
        if let Some(cgroup) = item.cgroup {
            fmt.json_open("cgroup", false, false);
            fmt.json_key_val("used", cgroup.used);
            match cgroup.limit {
                proc::CgroupLimit::Bytes(limit) => fmt.json_key_val("limit", limit),
                proc::CgroupLimit::Unlimited => fmt.json_key_val("limit", "null"),
                proc::CgroupLimit::Unknown => {}
            }
            fmt.json_close(false);
        }
    }
    if item.warn {
        if item.msg.is_empty() {
            fmt.json_key_str("warning", "not listed in config");
        } else {
            fmt.json_key_str("warning", item.msg);
        }
    }
    fmt.json_close(false);
}
