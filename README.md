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
      --no-summary  Exclude machine status from output.
      --no-services Exclude services list from output.
      --limited     Show configured services only.
      --complete    Show all services (default).
      --sort=<key>  Sort services by cpu, rss, or uptime.
      --limit=<n>   Limit the number of services shown.
      --json        Print the report in JSON output format.

    Returns:
      Non-zero if a required service is missing or a machine check fails.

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

In JSON output, a recognized systemd service or Docker/Podman container with a
readable, finite cgroup memory hard limit includes `cgroup`:

```json
{
  "name": "docker/web",
  "rss": 12582912,
  "cgroup": { "used": 16777216, "limit": 67108864 }
}
```

The `used` and `limit` values are in bytes. Usage is cgroup-accounted memory,
distinct from process RSS. The limit is the cgroup's own limit; ancestor limits
and shared headroom are not reported. The field is omitted if the cgroup or its
values cannot be determined, or its own limit is unlimited.

## Installation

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

## Configuration Files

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

### Configuration Format

The TOML configuration files support a `[global]` section for default settings,
a `[limits]` section for machine checks and a `[[services]]` array of tables for
service definitions.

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

#### Machine checks

Use `[limits]` to check the machine against your own thresholds. All checks are
optional. Upstate reports failures without enforcing resource limits.

```toml
[limits]
memory.avail.min = "1.5G"
loadavg.5m.max = 6

[[limits.storage]]
mount = "/"
free.min = "10%"

[[limits.storage]]
mount = "/backup"
```

Memory and free space accept a single binary size (`K`, `M`, `G` or `T`) or a
percentage of total memory or volume capacity. For example, `"1.5G"` means 1.5
GiB. Load maxima are raw averages over `1m`, `5m` or `15m`. Equality passes.
Later files replace earlier thresholds for the same metric or mount.

Each storage check requires an exact mount point. Omit `free.min` to check only
that the mount appears in the disk inventory. Upstate cannot verify filesystems
excluded by the disk collector, including NFS and tmpfs on Linux.

Failed checks appear at the end of the text report. JSON includes a `violations`
array only on failure. Each entry identifies the metric and, for storage, the
mount. It gives the actual value and minimum or maximum in the same unit, or an
error if the measurement or mount is unavailable.

Each failed machine check and each missing required service adds one to the exit
status, up to 255. `--no-summary` skips machine checks. Service display options
have no effect on them.

#### Services

Each service can specify a `name`, `pidfile`, `command`, or `service` selector,
as well as `required` and `multiple` options:

```toml
[[services]]
name = "sys/cron"              # display name
service = "systemd/cron"       # whole service identity, as a regex

[[services]]
service = "docker/postfix-.*"  # match multiple container names
multiple = true                # suppress warning for multiple matches (default: false)

[[services]]
name = "my-service"
pidfile = "/var/run/my-service.pid"
command = "my-daemon --flag"   # match by command regex (optional)
required = false               # service is optional (default: true)
```

Upstate uses the first configured matching field in this order:

- `pidfile`: Match a running process by PID. If this fails, try the next field.
- `command`: Match the process command line using a regular expression.
- `service`: Match the full service name using a regular expression.
- `name`: Match exactly after removing paths, namespaces, and arguments.

Regex matching supports Unicode Perl character classes such as `\w`, `\d`, and
`\s`. Some Unicode property escapes, such as `\p{Greek}`, are not supported.
Command matching is case-insensitive and uses Unicode case folding; service
matching is case-sensitive by default.

A configured `name` is also used as the display label.

### Legacy Format

The legacy configuration files should contain one line per process. Comment or
blank lines are ignored. Each line contains the process or service name, pid
file and an optional command-line argument to match:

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
