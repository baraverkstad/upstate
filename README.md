# Upstate

Prints a report containing machine and process metrics on Linux. Also checks for
the existence of a number of configured processes. A short output example:

```
    loadavg:  0.06 0.04 0.00             up 264 days ∙ 192 processes ∙ 1 cores
    memory:   64.0 MiB (6.6%) avail      917.0 MiB used ∙ 981.0 MiB total
    storage:  16.0 GiB (66.6%) free      8.1 GiB used ∙ 24.1 GiB total ∙ on /
    ● systemd/cron [297]                 cpu 00:01:38 ∙ up 264 days ∙ 1.0 MiB rss
    ● ntp [1402230]                      cpu 00:34:48 ∙ up 159 days ∙ 2.0 MiB rss
    ● sshd [1975344]                     cpu 00:00:00 ∙ up 108 days ∙ 23.0 MiB rss
```

## Usage

```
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
```

## Output

On Linux, the complete report uses cgroup (v2) metadata to name unconfigured
systemd services, machines and recognized containers. If identification fails,
Upstate uses the process name:

```text
■ systemd/cron [217]       cpu 00:00:02 ∙ up 8 days ∙ 1.4 MiB rss
■ machine/ubuntu [312]     cpu 00:00:03 ∙ up 8 days ∙ 20.0 MiB rss
■ my-process [390]         cpu 00:00:00 ∙ up 1 day  ∙ 4.0 MiB rss
```

For Docker and Podman containers, Upstate tries to look up a name using the
corresponding CLI. If lookup fails, it uses a short ID:

```text
■ docker/web [428]           cpu 00:00:01 ∙ up 2 days ∙ 12.0 MiB rss
■ docker/1b424a5235fc [512]  cpu 00:00:01 ∙ up 2 days ∙ 12.0 MiB rss
```

### JSON Output

All memory values in JSON are in bytes. Process and cgroup memory are accounted
for differently.

```json
{
  "name": "docker/web",
  "rss": 12582912,
  "cgroup": { "used": 16777216, "limit": 67108864 }
}
```

- `rss` — summed process-tree RSS, which may count shared pages more than once.
- `cgroup.used` — total memory charged to the cgroup, including file cache.
- `cgroup.limit` — the cgroup's own hard memory limit, or `null` if none is set.

If the limit is unavailable, only `cgroup.used` is reported. If usage is
unavailable, `cgroup` is omitted. Ancestor limits and shared headroom are
excluded.

## Installation

Upstate is available as a static Linux binary for amd64, arm64, armv6 and armv7.
The easiest installation is to use the installer script, which requires root
privileges:

```
    curl -L https://raw.githubusercontent.com/baraverkstad/upstate/main/install.sh | sudo bash
```

The script can also be run as `sudo ./install.sh` from an unpacked download
directory.

The installer does not set up a configuration. Create one for your system, or
copy and edit the partial configuration from
`/usr/local/share/upstate/upstate.toml.d/` to `/etc/upstate.toml.d/`.

For a manual installation, copy the `upstate` binary, `man/man1/upstate.1` and
`etc/upstate.toml.d/` to their desired locations on the server.

Upstate can also run as a Docker container with access to host processes and PID
files:

```
    docker run --rm --tty --pid host \
        -v /etc/upstate.toml.d:/etc/upstate.toml.d:ro \
        -v /var/run:/var/run:ro \
        ghcr.io/baraverkstad/upstate:latest
```

## Configuration

Upstate searches for its configuration from the binary location and current
working directory. Both searches continue up to the filesystem root.

At each location, the following paths are checked in order. The first match is
used:

1. `upstate.toml`
2. `etc/upstate.toml`
3. `etc/upstate.toml.d/` (lexical order)
4. `upstate.conf` (legacy format)
5. `etc/upstate.conf` (legacy format)
6. `etc/upstate.conf.d/` (legacy format, lexical order)

In a configuration directory, files are read in lexical order. If the directory
contains TOML files, legacy files are ignored.

The `UPSTATE_CONF` environment variable overrides the search with an explicit
configuration file or directory.

### TOML Format

TOML configuration files can contain global settings, service definitions and
resource limits. Upstate validates each file before generating a report.

The `[global]` section configures default behavior. Later files override earlier
settings, and command-line options take precedence. All fields are optional:

```toml
[global]
format = "text"                # output format: text or json (default: text)
display_summary = "all"        # show machine status: none or all (default: all)
display_services = "all"       # show services: none, required, or all (default: all)
sort = "cpu"                   # sort services by: cpu, rss, or uptime (default: none)
limit = 20                     # max number of services shown (default: unlimited)
```

### Services

Service configuration is optional. The complete report includes all detected
services. Unconfigured services don't affect the exit status.

Add a `[[services]]` entry for each service you want to check. By default, a
missing service triggers an error and multiple matches trigger a warning. Use
the optional `name` field to set a custom display name.

```toml
[[services]]
name = "sys/cron"              # display name
service = "systemd/cron"       # match the full service name

[[services]]
service = "docker/postfix-.*"  # match multiple Docker containers
multiple = true                # allow multiple matches (default: false)

[[services]]
name = "my-service"
pidfile = "/var/run/my-service.pid"
command = "my-daemon --flag"   # fallback command match
required = false               # optional service (default: true)
```

Selectors are listed in order of precedence.

1. `pidfile` matches the running process identified by the PID file.
2. `command` matches anywhere in the command line.
3. `service` matches the entire service name.
4. `name` matches the exact name without paths, prefixes or arguments.

Only the first configured selector applies, except for `pidfile` that falls back
to the next one.

As a selector, `name` is case-sensitive and ignores prefixes on both sides. For
example, `name = "cron"` matches both `systemd/cron` and `docker/cron`. Use
`service = "systemd/cron"` to match the full name, including the prefix.

Both `command` and `service` match literal text or a Rust [regex]. For example,
`worker[1]` matches both `worker[1]` and `worker1`. Invalid expressions match
only as literal text. Matching is case-sensitive by default. Prefix a regex with
`(?i)` to ignore case.

Unicode classes such as `\w`, `\d` and `\s` are supported, but some properties
such as `\p{Greek}` are unavailable.

On Linux, service name prefixes come from cgroup (v2) metadata.

- `systemd/` — systemd unit name without the `.service` suffix.
- `machine/` — machine name from a scope under `machine.slice`.
- `docker/` — Docker container name or short ID.
- `podman/` — Podman container name or short ID.
- `k8s/` — short container ID from a `cri-containerd-` or `crio-` scope.
- `ctr/` — short container ID from a `nerdctl-` scope.

Docker and Podman names come from the corresponding CLI. If lookup fails, the
short ID (12 chars) takes the place of the name. Services that cannot be
identified by cgroup use the process name without a prefix.

### Limits

Limits are optional and affect only the report and exit status. They do not
restrict resource use.

```toml
[limits]
memory.avail.min = "1.5G"      # minimum available memory in GiB
loadavg.5m.max = 6             # maximum five-minute load average

[[limits.storage]]
mount = "/"
free.min = "10%"               # minimum free space on /

[[limits.storage]]
mount = "/backup"              # check only that /backup is mounted

[[services]]
service = "systemd/nginx"
limits.rss.max = "512M"        # maximum RSS for the process tree
```

Set each limit in the TOML section shown in parentheses.

- `memory.avail.min` — minimum available memory (`[limits]`).
- `loadavg.1m.max` — maximum one-minute load average (`[limits]`).
- `loadavg.5m.max` — maximum five-minute load average (`[limits]`).
- `loadavg.15m.max` — maximum fifteen-minute load average (`[limits]`).
- `mount` — required mount point (`[[limits.storage]]`).
- `free.min` — minimum free space on the volume (`[[limits.storage]]`).
- `limits.rss.max` — maximum process-tree RSS (`[[services]]`).

Available memory and free space accept either a binary size or a percentage of
total memory or volume capacity, respectively. RSS accepts only a binary size.
Use `K`, `M`, `G` or `T` for binary sizes, e.g. `"1.5G"` for 1.5 GiB. Load
averages are raw values. A value exactly at the limit passes.

Each mount point must match an entry in the disk inventory exactly. Omit
`free.min` to check only that the mount is present. Filesystems excluded from
the inventory, including NFS and tmpfs on Linux, fail this check.

Resource checks apply only to mounts and services that are present. A missing
mount or required service counts as one failure, regardless of its configured
limits. Missing optional services are ignored.

Later files replace earlier machine limits for the same metric or mount. Service
definitions from all files apply in order. If several definitions match the same
PID, the report shows one row, but each RSS limit applies independently.

Use `--no-summary` to skip machine checks or `--no-services` to skip service
checks. Sorting and `--limit` affect only the displayed rows. A service hidden
by `--limit` can still trigger a violation.

Failures appear at the end of the text report. JSON includes a `violations`
array only on failure. Each entry identifies the metric and, where applicable,
the mount or the service name and PID. It gives the actual value and threshold
in the same unit, or an error if the measurement or mount is unavailable.

Each failed resource check and each missing required service adds one to the
exit status, up to 255.

### Legacy Format

The legacy configuration files should contain one line per process. Comment or
blank lines are ignored. Each line contains the process or service name, pid
file and an optional command pattern. The same matching rules apply as for
`command` in TOML.

```
    cron            /var/run/crond.pid
    sshd            /var/run/sshd.pid
    local           - local-command-match
    -rsyslog        /var/run/rsyslogd.pid
```

Processes with a leading `-` character in the name are optional and ignored if
missing.

Processes with a leading `+` character in the name may match multiple processes
(at least one).

Processes with a leading `*` character in the name are optional, but may match
multiple processes.

A PID file specified as `-` matches on the command if present, or a normalized
name match otherwise. The same fallback is used if the PID file is missing or
does not identify a running process.

## See Also

- [df](http://manpages.ubuntu.com/manpages/man1/df.1.html)
- [pgrep](http://manpages.ubuntu.com/manpages/man1/pgrep.1.html)
- [ps](http://manpages.ubuntu.com/manpages/man1/ps.1.html)
- [pstree](http://manpages.ubuntu.com/manpages/man1/pstree.1.html)
- [proc](http://manpages.ubuntu.com/manpages/man5/proc.5.html)
- [regex](https://docs.rs/regex/latest/regex/#syntax)
