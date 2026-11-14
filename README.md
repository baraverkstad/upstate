# Upstate

Prints a report containing machine and process metrics on Linux. Also checks for
the existence of a number of configured processes. A short output example:

```
    loadavg:  0.06 0.04 0.00             up 264 days ∙ 192 processes ∙ 1 cores
    memory:   64 MB (6.6%) avail         917 MB used ∙ 981 MB total
    storage:  16.0 GB (66.6%) free       8.1 GB used ∙ 24.1 GB total ∙ on /
    ● system/cron [297]                  1 MB rss ∙ up 264 days ∙ cpu 00:01:38
    ● ntp [1402230]                      2 MB rss ∙ up 159 days ∙ cpu 00:34:48
    ● sshd [1975344]                     23 MB rss ∙ up 108 days ∙ cpu 00:00:00
```

On Linux, the complete report uses cgroup v2 metadata to name unconfigured
systemd services, machines and recognized containers. For Docker and Podman
containers, Upstate tries to look up a name using the corresponding CLI. If the
lookup fails, it uses a short ID. If identification fails, Upstate uses the
process name.

## Usage

```
    Syntax: upstate [options]

    Options:
      --no-summary  Exclude machine status from output.
      --no-services Exclude services list from output.
      --limited     Include machine status and configured services.
      --complete    Include machine status and all services (default).
      --sort=<key>  Sort services by cpu, rss, or uptime.
      --limit=<n>   Limit the number of services shown.
      --json        Print the report in JSON output format.

    Returns:
      Non-zero if one or more required services weren't found.

    Files:
      etc/upstate.toml
      etc/upstate.conf (legacy)
      etc/upstate.toml.d/
      etc/upstate.conf.d/ (legacy)
```

## Installation

The easiest installation is to use the installer script:

```
    curl -L https://raw.githubusercontent.com/baraverkstad/upstate/main/install.sh | bash
```

As an alternative, the `./install.sh` script can also be run directly from an
unpacked download directory.

The installer does not set up a configuration. Create one for your system, or
copy and edit the partial configuration from
`/usr/local/share/upstate/upstate.toml.d/` to `/etc/upstate.toml.d/`.

A third option is to manually copy the `upstate` binary, `man/man1/upstate.1`
and `etc/upstate.toml.d/` to their desired locations on the server.

Finally, it is also possible to run as a Docker container with access to the
host machine processes and PID files:

```
    docker run --rm --tty --pid host \
        -v /etc/upstate.toml.d:/etc/upstate.toml.d:ro \
        -v /var/run:/var/run:ro \
        ghcr.io/baraverkstad/upstate:latest
```

## Configuration Files

The processes to check are configured in a single `upstate.toml` file or an
`upstate.toml.d` directory with partial config files. These files are located
based on the binary location or the current working dir. As an alternative the
`UPSTATE_CONF` environment variable may point to either a file or directory with
configuration.

The configuration search order is:

1. `upstate.toml` or `etc/upstate.toml`
2. `etc/upstate.toml.d/` (lexical order)
3. `upstate.conf` or `etc/upstate.conf` (legacy format)
4. `etc/upstate.conf.d/` (legacy format, lexical order)

At each search location, the first match is used. TOML takes precedence over
legacy configuration; in a mixed directory, only TOML files are read. An
explicit file selected with `UPSTATE_CONF` is used as given.

### Configuration Format

The TOML configuration files support a `[global]` section for default settings
and a `[[services]]` array of tables for service definitions.

The `[global]` section configures default behavior and can be overridden via
command-line options. All fields are optional:

```toml
[global]
format = "text"                # output format: text or json (default: text)
display_summary = "all"        # show machine status: none or all (default: all)
display_services = "all"       # show services: none, required, or all (default: all)
sort = "cpu"                   # sort services by: cpu, rss, or uptime (default: none)
limit = 20                     # max number of services shown (default: unlimited)
```

Each service can specify a `name`, `pidfile`, `command`, or `service` selector,
as well as `required` and `multiple` options:

```toml
[[services]]
name = "sys/cron"              # display name
service = "systemd/cron"       # whole service identity, as a regex

[[services]]
service = "docker/postfix-.*"  # match multiple container names
multiple = true                # allow multiple matches (default: false)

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
