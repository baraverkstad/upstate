# TODO

Keep Upstate small: collect an accurate, useful report quickly.

- [x] Update outdated dependencies and verify with `make build test`.
- [x] Add a small report test harness: text/JSON fixtures, escaping, service
      matching and aggregation, CLI flags and exit codes; Linux smoke checks in
      Orb.
- [x] Fix report output: escape JSON strings, keep JSON delimiters out of text,
      and avoid partial JSON when collection fails.
- [x] Extend `--json` with hostname, OS name/version, kernel version,
      architecture, and collection timestamp.
- [x] Report available and used machine memory with accurate field names in text
      and JSON output.
- [x] Name unconfigured Linux services from their systemd cgroups, falling back
      to process names.
- [x] Identify containers in unconfigured service names using cgroup metadata
      and short IDs.
- [ ] Look up container names via Docker and Podman CLIs in a separate change.
- [ ] Configure expected services by type and identity, including systemd units
      and Docker/Podman containers, after container name lookup is available.
- [x] Identify machines in unconfigured service names using cgroup metadata.
- [ ] Report cgroup memory budgets and headroom. First define whose cgroup is
      reported, inherited limits, and output semantics; keep host memory totals
      distinct.

Docker container state, image details, and image/volume storage accounting are
out of scope; defer to dedicated tools.

The [service-name plan](PLAN-auto-service-names.md) is archived and may not
reflect the implementation. Delete it when the remaining work is done.
