use regex::RegexBuilder;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use sysinfo::System;

pub struct ProcessInfo {
    cmd: String,
    cpu: u64,
    rss: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CgroupLimit {
    Bytes(u64),
    Unlimited,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CgroupMemory {
    pub used: u64,
    pub limit: CgroupLimit,
}

pub struct ProcessMap {
    roots: Vec<u32>,
    parents: HashMap<u32, u32>,
    children: HashMap<u32, Vec<u32>>,
    info: HashMap<u32, ProcessInfo>,
}

impl ProcessMap {
    pub fn new(sys: &System) -> ProcessMap {
        let mut map = ProcessMap {
            roots: vec![],
            parents: HashMap::new(),
            children: HashMap::new(),
            info: HashMap::new(),
        };
        for (pid, proc) in sys.processes() {
            if proc.thread_kind().is_none() {
                let cmd = proc.cmd().join(OsStr::new(" ")).to_string_lossy().into_owned();
                let rss = proc.memory();
                let cpu = proc.accumulated_cpu_time() / 1000;
                map.insert(pid.as_u32(), proc.parent().map(|parent| parent.as_u32()), cmd, cpu, rss);
            }
        }
        map
    }

    fn insert(&mut self, pid: u32, parent: Option<u32>, cmd: String, cpu: u64, rss: u64) {
        self.children.entry(pid).or_default();
        self.info.insert(pid, ProcessInfo { cmd, cpu, rss });
        if let Some(parent) = parent {
            self.parents.insert(pid, parent);
            self.children.entry(parent).or_default().push(pid);
        } else {
            self.roots.push(pid);
        }
    }

    #[cfg(test)]
    pub(crate) fn from_test_records(records: &[(u32, Option<u32>, &str, u64, u64)]) -> ProcessMap {
        let mut map = ProcessMap {
            roots: vec![],
            parents: HashMap::new(),
            children: HashMap::new(),
            info: HashMap::new(),
        };
        for (pid, parent, cmd, cpu, rss) in records {
            map.insert(*pid, *parent, (*cmd).to_string(), *cpu, *rss);
        }
        map
    }

    fn is_service(&self, pid: &u32) -> bool {
        self.parents.get(pid).is_none_or(|ppid| self.roots.contains(ppid))
    }

    fn as_service(&self, pid: &u32) -> u32 {
        if self.is_service(pid) {
            return *pid;
        }
        if let Some(ppid) = self.parents.get(pid)
            && self.is_service(ppid)
        {
            return *ppid;
        }
        *pid
    }

    pub fn services(&self) -> Vec<u32> {
        let mut pids = vec![];
        for pid in &self.roots {
            if let Some(children) = self.children.get(pid) {
                pids.extend(children);
            }
        }
        pids
    }

    pub fn service_by_pid(&self, pid: &u32) -> Option<u32> {
        self.info.contains_key(pid).then(|| self.as_service(pid))
    }

    pub fn raw_service_name(&self, pid: u32, fallback: &str) -> String {
        self.service_name_with(pid, fallback, read_cgroup)
    }

    pub fn cgroup_memory(&self, pid: u32) -> Option<CgroupMemory> {
        let path = self.service_cgroup_with(pid, read_cgroup)?;
        read_cgroup_memory(Path::new("/sys/fs/cgroup"), &path)
    }

    fn service_cgroup_with(&self, pid: u32, mut resolve: impl FnMut(u32) -> Option<String>) -> Option<PathBuf> {
        let own = resolve(pid)?;
        if let Some(name) = container_name(&own) {
            if !name.starts_with("docker/") && !name.starts_with("podman/") {
                return None;
            }
            if let Some(path) = cgroup_unit_path(&own) {
                return Some(path);
            }
            // Podman's conmon scope can contain the actual container as its child.
            if let [child] = self.children.get(&pid).map(Vec::as_slice).unwrap_or_default()
                && let Some(child_path) = resolve(*child)
                && container_name(&child_path).as_deref() == Some(&name)
            {
                return cgroup_unit_path(&child_path);
            }
            return None;
        }
        if machine_name(&own).is_some() {
            return None;
        }
        if let [child] = self.children.get(&pid).map(Vec::as_slice).unwrap_or_default()
            && let Some(child_path) = resolve(*child)
            && child_path != own
            && let Some(name) = container_name(&child_path)
        {
            return (name.starts_with("docker/") || name.starts_with("podman/"))
                .then(|| cgroup_unit_path(&child_path))
                .flatten();
        }
        cgroup_unit_path(&own)
    }

    fn service_name_with(&self, pid: u32, fallback: &str, mut resolve: impl FnMut(u32) -> Option<String>) -> String {
        let own = resolve(pid);
        if let Some(name) = own.as_deref().and_then(container_name) {
            return name;
        }
        if let Some(name) = own.as_deref().and_then(machine_name) {
            return name;
        }
        if let (Some(parent), [child]) =
            (own.as_deref(), self.children.get(&pid).map(Vec::as_slice).unwrap_or_default())
            && let Some(child_path) = resolve(*child)
            && child_path != parent
            && let Some(name) = container_name(&child_path)
        {
            return name;
        }
        own.as_deref()
            .and_then(service_scope_name)
            .map(|name| format!("systemd/{name}"))
            .unwrap_or_else(|| fallback.to_string())
    }

    pub fn services_by_cmd(&self, cmd: &str) -> Vec<u32> {
        let re = RegexBuilder::new(cmd).case_insensitive(true).build();
        let is_match = |s: &String| s.contains(cmd) || re.as_ref().is_ok_and(|r| r.is_match(s));
        self.info
            .iter()
            .filter(|(_, v)| is_match(&v.cmd))
            .map(|(k, _)| self.as_service(k))
            .collect()
    }

    pub fn stat(&self, pid: &u32) -> (u64, u64) {
        let mut cpu = 0;
        let mut rss = 0;
        if let Some(info) = self.info.get(pid) {
            cpu += info.cpu;
            rss += info.rss;
            if let Some(child_pids) = self.children.get(pid) {
                for cid in child_pids {
                    let (c, r) = self.stat(cid);
                    cpu += c;
                    rss += r;
                }
            }
        }
        (cpu, rss)
    }
}

fn read_cgroup(pid: u32) -> Option<String> {
    let contents = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    parse_cgroup(&contents)
}

fn parse_cgroup(contents: &str) -> Option<String> {
    contents.lines().find_map(|line| {
        let (hierarchy, path) = line.split_once("::")?;
        (hierarchy == "0" && !path.is_empty()).then(|| path.to_string())
    })
}

// Select the unit itself, not a descendant subgroup or a shared parent slice.
fn cgroup_unit_path(path: &str) -> Option<PathBuf> {
    let path = Path::new(path);
    if !path.is_absolute() || path.components().any(|part| matches!(part, Component::ParentDir)) {
        return None;
    }
    let mut result = PathBuf::new();
    let mut unit = None;
    for component in path.components() {
        result.push(component);
        let Component::Normal(name) = component else { continue };
        let name = name.to_str()?;
        if name.ends_with(".service") && name.len() > ".service".len() {
            unit = Some(result.clone());
        } else if name.ends_with(".scope") {
            // Conmon and unsupported container scopes aren't the container's cgroup.
            let supported_container = ["docker-", "libpod-"].iter().any(|prefix| name.starts_with(prefix))
                && !name.starts_with("libpod-conmon-")
                && container_name(name).is_some();
            if supported_container {
                return Some(result);
            } else if name != "init.scope" {
                unit = None;
            }
        } else if name.ends_with(".slice") {
            unit = None;
        }
    }
    unit
}

fn read_cgroup_memory(root: &Path, unit: &Path) -> Option<CgroupMemory> {
    let directory = root.join(unit.strip_prefix("/").ok()?);
    let used = std::fs::read_to_string(directory.join("memory.current"))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    let limit = match std::fs::read_to_string(directory.join("memory.max")) {
        Ok(value) if value.trim() == "max" => CgroupLimit::Unlimited,
        Ok(value) => value.trim().parse().map(CgroupLimit::Bytes).unwrap_or(CgroupLimit::Unknown),
        Err(_) => CgroupLimit::Unknown,
    };
    Some(CgroupMemory { used, limit })
}

fn container_name(path: &str) -> Option<String> {
    path.split('/').rev().find_map(|scope| {
        let (prefix, label) = [
            ("docker-", "docker"),
            ("libpod-conmon-", "podman"),
            ("libpod-", "podman"),
            ("cri-containerd-", "k8s"),
            ("crio-", "k8s"),
            ("nerdctl-", "ctr"),
        ]
        .into_iter()
        .find(|(prefix, _)| scope.starts_with(prefix))?;
        let id = scope.strip_prefix(prefix)?.strip_suffix(".scope")?;
        (id.len() >= 64 && id.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("{label}/{}", &id[..12]))
    })
}

pub fn resolve_service_name(label: &str, replacements: &HashMap<String, String>) -> String {
    replacements.get(label).cloned().unwrap_or_else(|| label.to_string())
}

pub fn runtime_names(runtime: &str) -> Option<HashMap<String, String>> {
    let mut child = match Command::new(runtime)
        .args(["ps", "--no-trunc", "--format", "{{.ID}}\t{{.Names}}"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return None,
    };
    let stdout = child.stdout.take();
    let (sender, receiver) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut output = Vec::new();
        if let Some(mut stdout) = stdout {
            let _ = stdout.read_to_end(&mut output);
        }
        let _ = sender.send(output);
    });
    let deadline = Instant::now() + Duration::from_millis(700);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    drop(reader);
                    return None;
                }
                break;
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                drop(reader); // Detach if a child process still holds stdout open.
                return None;
            }
        }
    }
    let Ok(output) = receiver.recv_timeout(Duration::from_millis(100)) else {
        drop(reader);
        return None;
    };
    let _ = reader.join();
    Some(parse_runtime_names(runtime, &String::from_utf8_lossy(&output)))
}

fn parse_runtime_names(runtime: &str, output: &str) -> HashMap<String, String> {
    output
        .lines()
        .filter_map(|line| {
            let (id, name) = line.split_once('\t')?;
            (id.len() >= 64 && id.bytes().all(|b| b.is_ascii_hexdigit()) && !name.is_empty())
                .then(|| (format!("{runtime}/{}", &id[..12]), format!("{runtime}/{name}")))
        })
        .collect()
}

fn machine_name(path: &str) -> Option<String> {
    let mut components = path.split('/').skip_while(|component| *component != "machine.slice");
    components.next()?;
    for component in components {
        let Some(encoded) = component.strip_prefix("machine-").and_then(|name| name.strip_suffix(".scope")) else {
            continue;
        };
        return decode_machine_name(encoded).map(|name| format!("machine/{name}"));
    }
    None
}

fn decode_machine_name(encoded: &str) -> Option<String> {
    let mut bytes = encoded.bytes();
    let mut name = String::new();
    while let Some(byte) = bytes.next() {
        let byte = if byte == b'\\' {
            if bytes.next()? != b'x' {
                return None;
            }
            let high = (bytes.next()? as char).to_digit(16)?;
            let low = (bytes.next()? as char).to_digit(16)?;
            ((high << 4) | low) as u8
        } else {
            byte
        };
        // Machine names use hostname characters; reject unsafe or invalid escapes.
        if !byte.is_ascii_alphanumeric() && !matches!(byte, b'-' | b'_' | b'.') {
            return None;
        }
        name.push(byte as char);
    }
    (!name.is_empty()).then_some(name)
}

fn service_scope_name(path: &str) -> Option<String> {
    for component in path.split('/').rev() {
        if let Some(name) = component.strip_suffix(".service") {
            return (!name.is_empty()).then(|| name.to_string());
        }
        if (component.ends_with(".scope") && component != "init.scope") || component.ends_with(".slice") {
            return None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::ProcessMap;

    fn processes() -> ProcessMap {
        ProcessMap::from_test_records(&[
            (1, None, "init", 1, 10),
            (2, Some(1), "ApiServer [blue] --port 8000", 2, 20),
            (3, Some(2), "worker", 3, 30),
            (4, Some(3), "worker-child", 4, 40),
            (5, Some(1), "CacheServer", 5, 50),
            (6, None, "orphan-root", 6, 60),
        ])
    }

    #[test]
    fn services_are_root_children_and_pids_promote_to_service() {
        let processes = processes();
        let mut services = processes.services();
        services.sort();
        assert_eq!(services, vec![2, 5]);
        assert_eq!(processes.service_by_pid(&1), Some(1));
        assert_eq!(processes.service_by_pid(&3), Some(2));
        assert_eq!(processes.service_by_pid(&4), Some(4));
        assert_eq!(processes.service_by_pid(&99), None);
    }

    #[test]
    fn command_matching_supports_case_insensitive_regex_and_literal_fallback() {
        let processes = processes();
        let mut regex_matches = processes.services_by_cmd("APISERVER.*8000");
        regex_matches.sort();
        assert_eq!(regex_matches, vec![2]);

        // An invalid regex falls back to a case-sensitive literal substring.
        let mut literal_matches = processes.services_by_cmd("[Server");
        literal_matches.sort();
        assert!(literal_matches.is_empty());
        literal_matches = processes.services_by_cmd("[");
        literal_matches.sort();
        assert_eq!(literal_matches, vec![2]);
        literal_matches = processes.services_by_cmd("ApiServer");
        literal_matches.sort();
        assert_eq!(literal_matches, vec![2]);
    }

    #[test]
    fn command_matching_supports_unicode_case_and_character_classes() {
        let processes = ProcessMap::from_test_records(&[(1, None, "init", 0, 0), (2, Some(1), "CAFÉ １２", 0, 0)]);
        assert_eq!(processes.services_by_cmd(r"café\s+\d+"), vec![2]);
    }

    #[test]
    fn stat_aggregates_descendants_and_returns_zero_for_missing_pid() {
        let processes = processes();
        assert_eq!(processes.stat(&2), (9, 90));
        assert_eq!(processes.stat(&99), (0, 0));
    }

    #[test]
    fn parses_unified_cgroup_and_ignores_other_hierarchies() {
        assert_eq!(
            super::parse_cgroup(
                "2:cpu:/old\n0::/system.slice/docker-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.scope\n"
            ),
            Some("/system.slice/docker-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.scope".into())
        );
        assert_eq!(super::parse_cgroup("2:cpu:/old\n"), None);
    }

    #[test]
    fn memory_uses_selected_unit_and_preserves_usage_without_a_finite_limit() {
        let root = std::env::temp_dir().join(format!("upstate-cgroup-test-{}", std::process::id()));
        let unit = root.join("system.slice/worker.service");
        std::fs::create_dir_all(&unit).unwrap();
        let path = super::cgroup_unit_path("/system.slice/worker.service/nested").unwrap();
        let read = || super::read_cgroup_memory(&root, &path);
        std::fs::write(unit.join("memory.current"), "4096\n").unwrap();
        for (value, limit) in [
            ("10485760\n", super::CgroupLimit::Bytes(10485760)),
            ("max\n", super::CgroupLimit::Unlimited),
            ("invalid\n", super::CgroupLimit::Unknown),
        ] {
            std::fs::write(unit.join("memory.max"), value).unwrap();
            assert_eq!(read(), Some(super::CgroupMemory { used: 4096, limit }));
        }
        std::fs::remove_file(unit.join("memory.max")).unwrap();
        assert_eq!(
            read(),
            Some(super::CgroupMemory { used: 4096, limit: super::CgroupLimit::Unknown })
        );
        std::fs::write(unit.join("memory.max"), "10\n").unwrap();
        std::fs::write(unit.join("memory.current"), "invalid\n").unwrap();
        assert_eq!(read(), None);
        assert_eq!(super::cgroup_unit_path("/system.slice/../worker.service"), None);
        assert_eq!(super::cgroup_unit_path("/system.slice/worker.service/user.slice"), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn memory_selects_container_child_scope_instead_of_shim() {
        let map = ProcessMap::from_test_records(&[
            (1, None, "init", 0, 0),
            (2, Some(1), "shim", 0, 0),
            (3, Some(2), "container", 0, 0),
        ]);
        let container = format!("/system.slice/docker-{}.scope", "a".repeat(64));
        let path = map.service_cgroup_with(2, |pid| match pid {
            2 => Some("/system.slice/containerd.service".into()),
            3 => Some(format!("{container}/nested")),
            _ => None,
        });
        assert_eq!(path, Some(container.into()));
        assert_eq!(
            super::cgroup_unit_path(&format!("/system.slice/libpod-conmon-{}.scope", "a".repeat(64))),
            None
        );
        let id = "a".repeat(64);
        let path = map.service_cgroup_with(2, |pid| match pid {
            2 => Some(format!("/system.slice/libpod-conmon-{id}.scope")),
            3 => Some(format!("/system.slice/libpod-{id}.scope")),
            _ => None,
        });
        assert_eq!(path, Some(format!("/system.slice/libpod-{id}.scope").into()));
    }

    #[test]
    fn service_names_do_not_cross_nested_unit_boundaries() {
        assert_eq!(
            super::service_scope_name("/system.slice/sshd.service/worker"),
            Some("sshd".into())
        );
        assert_eq!(
            super::service_scope_name("/user.slice/user@501.service/init.scope"),
            Some("user@501".into())
        );
        assert_eq!(
            super::service_scope_name("/user.slice/user@501.service/user.slice/podman.scope"),
            None
        );
    }

    #[test]
    fn machine_scopes_use_decoded_names_only_inside_machine_slice() {
        assert_eq!(
            super::machine_name("/machine.slice/machine-ubuntu.scope"),
            Some("machine/ubuntu".into())
        );
        assert_eq!(
            super::machine_name(r"/machine.slice/machine-dev\x2dsandbox.scope/container"),
            Some("machine/dev-sandbox".into())
        );
        assert_eq!(super::machine_name("/system.slice/machine-ubuntu.scope"), None);
        assert_eq!(super::machine_name(r"/machine.slice/machine-dev\x2.scope"), None);
        assert_eq!(super::machine_name(r"/machine.slice/machine-dev\x2fsandbox.scope"), None);
    }

    #[test]
    fn recognizes_only_supported_container_scope_names() {
        for (prefix, label) in [
            ("docker-", "docker"),
            ("libpod-", "podman"),
            ("libpod-conmon-", "podman"),
            ("cri-containerd-", "k8s"),
            ("crio-", "k8s"),
            ("nerdctl-", "ctr"),
        ] {
            let id = "abcdef0123456789".repeat(4);
            assert_eq!(
                super::container_name(&format!("/system.slice/{prefix}{id}.scope")),
                Some(format!("{label}/abcdef012345"))
            );
        }
        assert_eq!(super::container_name("/system.slice/docker-short.scope"), None);
        assert_eq!(super::container_name("/system.slice/machine.slice"), None);
        assert_eq!(
            super::container_name(&format!("/system.slice/docker-{}.scope", "a".repeat(65))),
            Some("docker/aaaaaaaaaaaa".into())
        );
        assert_eq!(
            super::container_name(&format!("/system.slice/docker-{}z.scope", "a".repeat(64))),
            None
        );
        assert_eq!(
            super::container_name(
                "/system.slice/docker-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.scope/container"
            ),
            Some("docker/aaaaaaaaaaaa".into())
        );
        assert_eq!(
            super::service_scope_name("/system.slice/foo.service/subgroup/bar.service/task"),
            Some("bar".into())
        );
    }

    #[test]
    fn parses_only_full_docker_ps_ids_and_names() {
        let output = format!("{}\tweb_1\nshort\tbad\n", "a".repeat(64));
        let names = super::parse_runtime_names("docker", &output);
        assert_eq!(names.len(), 1);
        assert_eq!(names.get("docker/aaaaaaaaaaaa").map(String::as_str), Some("docker/web_1"));
    }

    #[test]
    fn service_names_follow_container_then_child_then_service_precedence() {
        let map = ProcessMap::from_test_records(&[
            (1, None, "init", 0, 0),
            (2, Some(1), "comm-parent", 0, 0),
            (3, Some(2), "comm-child", 0, 0),
            (4, Some(1), "fallback", 0, 0),
        ]);
        let id1 = "a".repeat(64);
        let id2 = "b".repeat(64);
        let mut calls = Vec::new();
        let own_container = format!("/system.slice/docker-{id1}.scope");
        let name = map.service_name_with(2, "comm-parent", |pid| {
            calls.push(pid);
            (pid == 2).then(|| own_container.clone())
        });
        assert_eq!(name, "docker/aaaaaaaaaaaa");
        assert_eq!(calls, vec![2]); // own scope wins without reading children

        let name = map.service_name_with(2, "comm-parent", |pid| match pid {
            2 => Some(r"/machine.slice/machine-dev\x2dsandbox.scope".into()),
            3 => Some(format!("/system.slice/docker-{id2}.scope")),
            _ => None,
        });
        assert_eq!(name, "machine/dev-sandbox");

        let mut calls = Vec::new();
        let child_container = format!("/system.slice/crio-{id2}.scope/container");
        let name = map.service_name_with(2, "comm-parent", |pid| {
            calls.push(pid);
            match pid {
                2 => Some("/system.slice/parent.service".into()),
                3 => Some(child_container.clone()),
                _ => None,
            }
        });
        assert_eq!(name, "k8s/bbbbbbbbbbbb");
        assert_eq!(calls, vec![2, 3]);

        let name = map.service_name_with(2, "comm-parent", |pid| match pid {
            2 => Some("/system.slice/parent.service/subgroup/worker.service/task".into()),
            3 => Some("/system.slice/parent.service/subgroup/worker.service/task".into()),
            _ => None,
        });
        assert_eq!(name, "systemd/worker"); // same-cgroup child is not a container identity

        let multiple_children = ProcessMap::from_test_records(&[
            (1, None, "init", 0, 0),
            (2, Some(1), "parent", 0, 0),
            (3, Some(2), "child-a", 0, 0),
            (4, Some(2), "child-b", 0, 0),
        ]);
        let mut calls = Vec::new();
        let name = multiple_children.service_name_with(2, "fallback", |pid| {
            calls.push(pid);
            if pid == 2 {
                Some("/system.slice/parent.service".into())
            } else {
                Some(format!("/system.slice/docker-{}.scope", "c".repeat(64)))
            }
        });
        assert_eq!(name, "systemd/parent");
        assert_eq!(calls, vec![2]); // multiple direct children must not be probed

        let missing = map.service_name_with(4, "fallback", |_| None);
        assert_eq!(missing, "fallback");
    }
}
