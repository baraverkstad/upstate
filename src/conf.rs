use std::collections::{HashMap, HashSet};
use std::env;
use std::fs::read_to_string;
use std::io::{Error, ErrorKind};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::proc::ProcessMap;

mod limits;
pub use limits::{Limits, Threshold};

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortBy {
    Cpu,
    Rss,
    Uptime,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SummaryDisplay {
    None,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServiceDisplay {
    None,
    Required,
    All,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Service {
    name: Option<String>,
    #[serde(default = "default_true")]
    required: bool,
    #[serde(default)]
    multiple: bool,
    pidfile: Option<String>,
    command: Option<String>,
    service: Option<String>,
    #[serde(default)]
    limits: limits::ServiceLimits,
}

impl Service {
    pub fn rss_max(&self) -> Option<u64> {
        self.limits.rss.max
    }

    fn pid_match(&self, procs: &ProcessMap) -> Option<u32> {
        self.pidfile
            .as_ref()
            .and_then(|f| read_to_string(f).ok())
            .and_then(|s| s.trim().parse::<u32>().ok())
            .and_then(|p| procs.service_by_pid(&p))
    }

    fn selects_runtime(&self, runtime: &str, procs: &ProcessMap) -> bool {
        if self.command.is_some() || self.pid_match(procs).is_some() {
            return false;
        }
        self.service.as_ref().is_some_and(|name| {
            let insensitive = name.strip_prefix("(?i)");
            let name = insensitive.unwrap_or(name);
            let name = name.strip_prefix('^').or_else(|| name.strip_prefix(r"\A")).unwrap_or(name);
            name.split_once('/').is_some_and(|(prefix, _)| {
                prefix == runtime || (insensitive.is_some() && prefix.eq_ignore_ascii_case(runtime))
            })
        })
    }

    pub fn matches(
        &self,
        procs: &ProcessMap,
        names: &HashMap<u32, String>,
        unavailable: &HashSet<&str>,
    ) -> Vec<(String, u32, String)> {
        let pid_match = self.pid_match(procs);
        let display = || {
            self.name
                .as_ref()
                .or(self.command.as_ref())
                .or(self.service.as_ref())
                .or(self.pidfile.as_ref())
                .cloned()
                .unwrap_or_default()
        };
        if let Some(pid) = pid_match {
            return vec![(
                self.name.clone().or_else(|| names.get(&pid).cloned()).unwrap_or_else(display),
                pid,
                String::new(),
            )];
        }
        let mut matches = if let Some(cmd) = &self.command {
            procs.services_by_cmd(cmd)
        } else if let Some(pattern) = &self.service {
            let re = service_regex(pattern);
            names
                .iter()
                .filter(|(_, name)| *name == pattern || re.as_ref().is_some_and(|r| r.is_match(name)))
                .map(|(pid, _)| *pid)
                .collect()
        } else if let Some(name) = &self.name {
            names
                .iter()
                .filter(|(_, candidate)| match_name(candidate) == match_name(name))
                .map(|(pid, _)| *pid)
                .collect()
        } else {
            vec![]
        };
        matches.sort_unstable();
        matches.dedup();
        if matches.is_empty() {
            let message = unavailable
                .iter()
                .find(|runtime| self.selects_runtime(runtime, procs))
                .map(|runtime| format!("{runtime} lookup failed"))
                .unwrap_or_else(|| "service not running".into());
            return if self.required { vec![(display(), 0, message)] } else { vec![] };
        }
        let warning = if let Some(pidfile) = &self.pidfile {
            format!("invalid PID file {pidfile}")
        } else if matches.len() > 1 && !self.multiple {
            "multiple matching processes".into()
        } else {
            String::new()
        };
        matches
            .into_iter()
            .map(|pid| {
                (
                    self.name.clone().or_else(|| names.get(&pid).cloned()).unwrap_or_else(display),
                    pid,
                    warning.clone(),
                )
            })
            .collect()
    }
}

fn service_regex(pattern: &str) -> Option<regex::Regex> {
    if !pattern.contains(regex_syntax::is_meta_character) {
        return None;
    }
    // Parse before wrapping so an unmatched parenthesis cannot escape the anchors.
    let ast = regex_syntax::ast::parse::Parser::new().parse(pattern).ok()?;
    regex::Regex::new(&format!(r"\A(?:{ast})\z")).ok()
}

fn match_name(name: &str) -> &str {
    name.split_whitespace().next().unwrap_or("").rsplit('/').next().unwrap_or("")
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    Text,
    Json,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct GlobalSettings {
    format: Option<OutputFormat>,
    display_summary: Option<SummaryDisplay>,
    display_services: Option<ServiceDisplay>,
    sort: Option<SortBy>,
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigFragment {
    #[serde(default)]
    global: GlobalSettings,
    #[serde(default)]
    services: Vec<Service>,
    #[serde(default)]
    limits: limits::LimitsFragment,
}

#[derive(Debug)]
pub struct Config {
    pub format: OutputFormat,
    pub display_summary: SummaryDisplay,
    pub display_services: ServiceDisplay,
    pub sort: Option<SortBy>,
    pub limit: Option<usize>,
    pub services: Vec<Service>,
    pub limits: Limits,
}

impl Config {
    pub fn new() -> Result<Config, Error> {
        Self::load(locate()?)
    }

    fn load(paths: Vec<PathBuf>) -> Result<Config, Error> {
        let mut merged = Config::empty();
        for path in paths {
            if path.extension().and_then(|e| e.to_str()) == Some("toml") {
                let mut fragment = parse_toml(&path)?;
                let global = fragment.global;
                if let Some(value) = global.format {
                    merged.format = value;
                }
                if let Some(value) = global.display_summary {
                    merged.display_summary = value;
                }
                if let Some(value) = global.display_services {
                    merged.display_services = value;
                }
                if let Some(value) = global.sort {
                    merged.sort = Some(value);
                }
                if let Some(value) = global.limit {
                    merged.limit = Some(value);
                }
                merged.services.append(&mut fragment.services);
                merged.limits.merge(fragment.limits);
            } else {
                merged.services.extend(parse_legacy(&path)?);
            }
        }
        Ok(merged)
    }

    pub fn empty() -> Config {
        Config {
            format: OutputFormat::Text,
            display_summary: SummaryDisplay::All,
            display_services: ServiceDisplay::All,
            sort: None,
            limit: None,
            services: vec![],
            limits: Limits::default(),
        }
    }

    pub fn needs_runtime(&self, runtime: &str, procs: &ProcessMap) -> bool {
        self.services.iter().any(|item| item.selects_runtime(runtime, procs))
    }

    pub fn needs_service_names(&self, procs: &ProcessMap) -> bool {
        self.services
            .iter()
            .any(|item| item.name.is_none() || (item.pid_match(procs).is_none() && item.command.is_none()))
    }

    pub fn service_matches(
        &self,
        procs: &ProcessMap,
        names: &HashMap<u32, String>,
        unavailable: &HashSet<&str>,
    ) -> Vec<(String, u32, String, Option<u64>)> {
        self.services
            .iter()
            .flat_map(|item| {
                item.matches(procs, names, unavailable)
                    .into_iter()
                    .map(|(name, pid, warning)| (name, pid, warning, item.rss_max()))
            })
            .collect()
    }
}

fn default_true() -> bool {
    true
}

fn parse_legacy(path: &Path) -> Result<Vec<Service>, Error> {
    let mut items = vec![];
    for line in read_to_string(path)?.lines() {
        let mut parts = line.split_whitespace();
        let title = parts.next().unwrap_or("");
        let pidfile = parts.next().map(|s| s.to_string()).filter(|s| s != "-");
        let cmd = parts.collect::<Vec<&str>>().join(" ");
        if !title.is_empty() && !title.starts_with("#") {
            let name = title.trim_start_matches(['-', '+', '*']).to_string();
            let required = !title.starts_with(['-', '*']);
            let multiple = title.starts_with(['+', '*']);
            let command = (!cmd.is_empty()).then_some(cmd);
            items.push(Service {
                name: Some(name),
                required,
                multiple,
                pidfile,
                command,
                service: None,
                limits: Default::default(),
            });
        }
    }
    Ok(items)
}

fn parse_toml(path: &Path) -> Result<ConfigFragment, Error> {
    let invalid = |message: &str| Error::new(ErrorKind::InvalidData, format!("{}: {message}", path.display()));
    let data = read_to_string(path)?;
    let config: ConfigFragment = toml::from_str(&data).map_err(|e| invalid(&e.to_string()))?;
    for service in &config.services {
        if service.name.is_none() && service.pidfile.is_none() && service.command.is_none() && service.service.is_none()
        {
            return Err(invalid("service needs a name, pidfile, command, or service selector"));
        }
    }
    Ok(config)
}

fn missing(msg: &str) -> Error {
    Error::new(ErrorKind::NotFound, msg)
}

fn locate() -> Result<Vec<PathBuf>, Error> {
    if let Ok(str) = env::var("UPSTATE_CONF") {
        let path = Path::new(&str).to_path_buf();
        if path.is_file() {
            return Ok(vec![path]);
        } else if path.is_dir() {
            return locate_files(path);
        } else {
            return Err(missing(&format!("config file not found: {}", str)));
        }
    }
    let alt1 = env::current_exe()?;
    let alt2 = env::current_dir()?;
    for dir in alt1.ancestors().skip(1).chain(alt2.ancestors()) {
        if let Some(paths) = locate_in(dir)? {
            return Ok(paths);
        }
    }
    Err(missing("no upstate config found"))
}

fn locate_in(dir: &Path) -> Result<Option<Vec<PathBuf>>, Error> {
    for relative in [
        "upstate.toml",
        "etc/upstate.toml",
        "etc/upstate.toml.d",
        "upstate.conf",
        "etc/upstate.conf",
        "etc/upstate.conf.d",
    ] {
        let path = dir.join(relative);
        if path.is_file() {
            return Ok(Some(vec![path]));
        }
        if path.is_dir() && relative.ends_with(".d") {
            return locate_files(path).map(Some);
        }
    }
    Ok(None)
}

fn locate_files(path: PathBuf) -> Result<Vec<PathBuf>, Error> {
    let paths = path.read_dir()?.filter_map(|e| e.ok()).map(|e| e.path());
    let mut files: Vec<_> = paths.filter(|p| p.is_file()).collect();
    if files.iter().any(|p| p.extension().is_some_and(|extension| extension == "toml")) {
        files.retain(|p| p.extension().is_some_and(|extension| extension == "toml"));
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proc::ProcessMap;
    use std::fs::{OpenOptions, remove_file};
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            loop {
                let id = TEMP_ID.fetch_add(1, Ordering::Relaxed);
                let path = env::temp_dir().join(format!("upstate-conf-test-{}-{id}", std::process::id()));
                match std::fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("failed to create test directory: {error}"),
                }
            }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct TempFile(PathBuf);

    impl TempFile {
        fn new(contents: &str) -> TempFile {
            loop {
                let id = TEMP_ID.fetch_add(1, Ordering::Relaxed);
                let path = env::temp_dir().join(format!("upstate-conf-test-{}-{id}.pid", std::process::id()));
                match OpenOptions::new().write(true).create_new(true).open(&path) {
                    Ok(mut file) => {
                        file.write_all(contents.as_bytes()).unwrap();
                        return TempFile(path);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("failed to create test PID file: {error}"),
                }
            }
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = remove_file(&self.0);
        }
    }

    fn process_fixture() -> ProcessMap {
        ProcessMap::from_test_records(&[
            (1, None, "init", 1, 10),
            (2, Some(1), "worker primary", 2, 20),
            (3, Some(2), "helper child", 3, 30),
            (4, Some(1), "worker secondary", 4, 40),
        ])
    }

    #[test]
    fn service_rss_limits_are_validated_and_follow_matches() {
        let service: Service =
            toml::from_str("name = 'worker'\ncommand = 'worker'\nmultiple = true\nlimits.rss.max = '512M'").unwrap();
        let mut config = Config::empty();
        config.services.push(service);
        let matches = config.service_matches(&process_fixture(), &HashMap::new(), &HashSet::new());
        assert_eq!(
            matches.iter().map(|m| (m.1, m.3)).collect::<Vec<_>>(),
            vec![(2, Some(512 * 1024 * 1024)), (4, Some(512 * 1024 * 1024))]
        );
        let fractional: Service = toml::from_str("name = 'worker'\nlimits.rss.max = '0.1K'").unwrap();
        assert_eq!(fractional.rss_max(), Some(102));
        for limit in ["rss.max = '10%'", "rss.min = '1G'", "cpu.max = '1G'", "rss.max = 512"] {
            assert!(
                toml::from_str::<Service>(&format!("name = 'worker'\nlimits.{limit}")).is_err(),
                "{limit}"
            );
        }
    }

    #[test]
    fn toml_takes_precedence_over_legacy_configuration() {
        let temp = TempDir::new();
        let etc = temp.0.join("etc");
        std::fs::create_dir(&etc).unwrap();
        let legacy = etc.join("upstate.conf");
        std::fs::write(&legacy, "legacy -\n").unwrap();
        let toml_dir = etc.join("upstate.toml.d");
        std::fs::create_dir(&toml_dir).unwrap();
        let toml = toml_dir.join("service.toml");
        std::fs::write(&toml, "[[services]]\nname = 'toml'\n").unwrap();
        assert_eq!(locate_in(&temp.0).unwrap(), Some(vec![toml.clone()]));

        let toml_file = etc.join("upstate.toml");
        std::fs::write(&toml_file, "[[services]]\nname = 'file'\n").unwrap();
        assert_eq!(locate_in(&temp.0).unwrap(), Some(vec![toml_file]));

        std::fs::write(toml_dir.join("legacy.conf"), "legacy -\n").unwrap();
        assert_eq!(locate_files(toml_dir).unwrap(), vec![toml]);
    }

    #[test]
    fn global_settings_merge_in_file_order_without_losing_services() {
        let temp = TempDir::new();
        std::fs::write(temp.0.join("10-first.toml"), "[global]\nformat = 'json'\ndisplay_summary = 'none'\ndisplay_services = 'required'\nsort = 'cpu'\nlimit = 5\n[[services]]\nname = 'first'\n").unwrap();
        std::fs::write(
            temp.0.join("20-next.toml"),
            "[global]\nsort = 'rss'\nlimit = 0\n[[services]]\nname = 'second'\n",
        )
        .unwrap();
        std::fs::write(temp.0.join("30-empty.toml"), "[[services]]\nname = 'third'\n").unwrap();
        let config = Config::load(locate_files(temp.0.clone()).unwrap()).unwrap();
        assert_eq!(config.format, OutputFormat::Json);
        assert_eq!(config.display_summary, SummaryDisplay::None);
        assert_eq!(config.display_services, ServiceDisplay::Required);
        assert_eq!(config.sort, Some(SortBy::Rss));
        assert_eq!(config.limit, Some(0));
        assert_eq!(
            config.services.iter().map(|s| s.name.as_deref().unwrap()).collect::<Vec<_>>(),
            vec!["first", "second", "third"]
        );
    }

    #[test]
    fn defaults_and_invalid_global_values_are_handled_by_loader() {
        let temp = TempDir::new();
        let path = temp.0.join("config.toml");
        std::fs::write(&path, "").unwrap();
        let config = Config::load(vec![path.clone()]).unwrap();
        assert_eq!(config.format, OutputFormat::Text);
        assert_eq!(config.display_summary, SummaryDisplay::All);
        assert_eq!(config.display_services, ServiceDisplay::All);
        assert_eq!(config.sort, None);
        assert_eq!(config.limit, None);
        for setting in [
            "format = 'xml'",
            "display_summary = 'required'",
            "display_services = 'invalid'",
            "sort = 'invalid'",
            "limit = -1",
            "limit = '1'",
        ] {
            std::fs::write(&path, format!("[global]\n{setting}\n")).unwrap();
            assert_eq!(
                Config::load(vec![path.clone()]).unwrap_err().kind(),
                ErrorKind::InvalidData,
                "{setting}"
            );
        }
    }

    #[test]
    fn legacy_options_and_selectors_are_preserved() {
        let file = TempFile::new("# comment\n-worker /run/worker.pid worker --serve\n*cache - cache\n");
        let services = parse_legacy(file.path()).unwrap();
        assert_eq!(services.len(), 2);
        assert_eq!(services[0].name.as_deref(), Some("worker"));
        assert!(!services[0].required && !services[0].multiple);
        assert_eq!(services[0].pidfile.as_deref(), Some("/run/worker.pid"));
        assert_eq!(services[0].command.as_deref(), Some("worker --serve"));
        assert!(!services[1].required && services[1].multiple);
        assert!(services[1].pidfile.is_none());
        assert_eq!(services[1].command.as_deref(), Some("cache"));
    }

    #[test]
    fn required_missing_service_is_reported_and_optional_missing_service_is_omitted() {
        let processes = process_fixture();
        let required: Service = toml::from_str("name = 'required'").unwrap();
        let optional: Service = toml::from_str("name = 'optional'\nrequired = false").unwrap();

        let required_matches = required.matches(&processes, &HashMap::new(), &HashSet::new());
        assert_eq!(required_matches.len(), 1);
        assert_eq!(required_matches[0].1, 0);
        assert_eq!(required_matches[0].2, "service not running");
        assert!(optional.matches(&processes, &HashMap::new(), &HashSet::new()).is_empty());
    }

    #[test]
    fn multiple_command_matches_warn_unless_multiple_is_allowed() {
        let processes = process_fixture();
        let warning: Service = toml::from_str("name = 'worker'\ncommand = 'worker'").unwrap();
        let allowed: Service = toml::from_str("name = 'worker'\ncommand = 'worker'\nmultiple = true").unwrap();

        let warning_matches = warning.matches(&processes, &HashMap::new(), &HashSet::new());
        assert_eq!(warning_matches.iter().map(|item| item.1).collect::<Vec<_>>(), vec![2, 4]);
        assert!(warning_matches.iter().all(|item| item.2 == "multiple matching processes"));

        let allowed_matches = allowed.matches(&processes, &HashMap::new(), &HashSet::new());
        assert_eq!(allowed_matches.iter().map(|item| item.1).collect::<Vec<_>>(), vec![2, 4]);
        assert!(allowed_matches.iter().all(|item| item.2.is_empty()));
    }

    #[test]
    fn valid_pidfile_takes_precedence_and_promotes_pid_to_service() {
        let processes = process_fixture();
        let pidfile = TempFile::new("3\n");
        let service: Service =
            toml::from_str(&format!("name = 'worker'\npidfile = '{}'", pidfile.path().display())).unwrap();

        let matches = service.matches(&processes, &HashMap::new(), &HashSet::new());
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].1, 2);
        assert!(matches[0].2.is_empty());
    }

    #[test]
    fn invalid_or_missing_pidfile_falls_back_to_command_matches_with_warning() {
        let processes = process_fixture();
        let invalid_pidfile = TempFile::new("not-a-pid\n");
        let missing_pidfile = TempFile::new("");
        remove_file(missing_pidfile.path()).unwrap();

        for pidfile in [&invalid_pidfile, &missing_pidfile] {
            let service: Service = toml::from_str(&format!(
                "name = 'worker'\ncommand = 'worker'\npidfile = '{}'",
                pidfile.path().display()
            ))
            .unwrap();
            let matches = service.matches(&processes, &HashMap::new(), &HashSet::new());
            assert_eq!(matches.iter().map(|item| item.1).collect::<Vec<_>>(), vec![2, 4]);
            let expected = format!("invalid PID file {}", pidfile.path().display());
            assert!(matches.iter().all(|item| item.2 == expected));
        }
    }

    #[test]
    fn service_selector_is_exact_or_full_regex_and_case_sensitive() {
        let processes = process_fixture();
        let names = [(2, "docker/postfix-a".to_string()), (4, "docker/postfix-b".to_string())]
            .into_iter()
            .collect();
        let regex: Service = toml::from_str("service = 'docker/postfix-.*'\nmultiple = true").unwrap();
        let matches = regex.matches(&processes, &names, &HashSet::new());
        assert_eq!(
            matches.iter().map(|m| (&*m.0, m.1)).collect::<Vec<_>>(),
            vec![("docker/postfix-a", 2), ("docker/postfix-b", 4)]
        );
        for pattern in ["postfix", "docker/postfix", "DOCKER/postfix-.*", "docker/)|(?:b"] {
            let rule: Service = toml::from_str(&format!("service = '{pattern}'")).unwrap();
            assert_eq!(rule.matches(&processes, &names, &HashSet::new())[0].1, 0, "{pattern}");
        }
        let exact: Service = toml::from_str("name = 'docker/postfix-a'").unwrap();
        assert_eq!(exact.matches(&processes, &names, &HashSet::new())[0].1, 2);
        let literal: Service = toml::from_str("name = 'docker/postfix-.*'").unwrap();
        assert_eq!(literal.matches(&processes, &names, &HashSet::new())[0].1, 0);
    }

    #[test]
    fn service_matches_literal_and_regex_candidates_independently() {
        let names = [(2, "worker[1]".into()), (4, "worker1".into()), (5, "task[".into())]
            .into_iter()
            .collect();
        for (pattern, expected) in [("worker[1]", vec![2, 4]), ("(?i)WORKER[1]", vec![4]), ("task[", vec![5])] {
            let file = TempFile::new(&format!("[[services]]\nservice = '{pattern}'"));
            let rule = &parse_toml(file.path()).unwrap().services[0];
            let matches = rule.matches(&process_fixture(), &names, &HashSet::new());
            assert_eq!(matches.iter().map(|m| m.1).collect::<Vec<_>>(), expected, "{pattern}");
        }
    }

    #[test]
    fn service_regex_supports_unicode_word_classes() {
        let processes = process_fixture();
        let names = [(2, "docker/café".to_string())].into_iter().collect();
        let service: Service = toml::from_str(r"service = 'docker/\w+'").unwrap();
        assert_eq!(service.matches(&processes, &names, &HashSet::new())[0].1, 2);
    }

    #[test]
    fn name_matching_uses_exact_basename_without_arguments() {
        let processes = ProcessMap::from_test_records(&[
            (1, None, "init", 0, 0),
            (2, Some(1), "", 0, 0),
            (3, Some(1), "", 0, 0),
            (4, Some(1), "", 0, 0),
            (5, Some(1), "", 0, 0),
        ]);
        let names = [
            (2, "systemd/sshd".to_string()),
            (3, "docker/sshd".to_string()),
            (4, "/usr/sbin/sshd --foreground".to_string()),
            (5, "systemd/sshd-whatever".to_string()),
        ]
        .into_iter()
        .collect();
        for name in ["sshd", "systemd/sshd"] {
            let service: Service = toml::from_str(&format!("name = '{name}'\nmultiple = true")).unwrap();
            let pids = service.matches(&processes, &names, &HashSet::new());
            assert_eq!(pids.iter().map(|item| item.1).collect::<Vec<_>>(), vec![2, 3, 4]);
        }
    }

    #[test]
    fn selector_priority_and_pidfile_fallback_do_not_try_lower_rules() {
        let processes = process_fixture();
        let names = [(2, "systemd/worker".to_string())].into_iter().collect();
        let pidfile = TempFile::new("invalid\n");
        let service: Service = toml::from_str(&format!(
            "name = 'systemd/worker'\npidfile = '{}'\ncommand = 'not-found'\nservice = 'systemd/worker'",
            pidfile.path().display()
        ))
        .unwrap();
        assert_eq!(service.matches(&processes, &names, &HashSet::new())[0].1, 0);
        let service: Service = toml::from_str(&format!(
            "name = 'systemd/worker'\npidfile = '{}'\nservice = 'systemd/.*'",
            pidfile.path().display()
        ))
        .unwrap();
        let matches = service.matches(&processes, &names, &HashSet::new());
        assert_eq!(matches[0].1, 2);
        assert!(matches[0].2.starts_with("invalid PID file"));
        let service: Service = toml::from_str("name = 'systemd/worker'\nservice = 'missing'").unwrap();
        assert_eq!(service.matches(&processes, &names, &HashSet::new())[0].1, 0);
    }

    #[test]
    fn pidfile_only_reports_missing_without_panicking() {
        let processes = process_fixture();
        let pidfile = TempFile::new("invalid\n");
        let service: Service = toml::from_str(&format!("pidfile = '{}'", pidfile.path().display())).unwrap();
        let matches = service.matches(&processes, &HashMap::new(), &HashSet::new());
        assert_eq!(matches[0].0, pidfile.path().display().to_string());
        assert_eq!(matches[0].1, 0);
    }

    #[test]
    fn rejects_invalid_toml_configuration_with_file_path() {
        for contents in [
            "[[services]]",
            "[limts]",
            "[global]\nlimt = 5",
            "[[services]]\nname = 'worker'\nlimts.rss.max = '1G'",
        ] {
            let file = TempFile::new(contents);
            let error = parse_toml(file.path()).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidData, "{contents}");
            assert!(error.to_string().contains(&file.path().display().to_string()), "{error}");
        }
    }

    #[test]
    fn required_named_runtime_lookup_failure_is_distinct_from_absence() {
        let processes = process_fixture();
        let service: Service = toml::from_str("service = '(?i)^DOCKER/postfix-.*'").unwrap();
        let unavailable = ["docker"].into_iter().collect();
        assert!(service.selects_runtime("docker", &processes));
        let matches = service.matches(&processes, &HashMap::new(), &unavailable);
        assert_eq!(matches[0].2, "docker lookup failed");
    }
}
