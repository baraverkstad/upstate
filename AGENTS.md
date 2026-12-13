# AGENTS.md

_CLI for system metrics and service checks, with text and JSON output._

## File Reference

- [README.md] — usage, installation and service configuration
- [CHANGELOG.md] — notable user-visible changes
- [man/man1/upstate.1] — manual page with command reference

## Command Reference

```
make                         # list available make targets
make build test              # build for MacOS testing
orb make clean build test    # build for OrbStack testing on Linux
make build-watch             # watch CI for HEAD (gh, GNU timeout, 10 min)
```

## Design Notes

- Leave the code better overall. Before finishing, reconsider the complexity
  introduced and look for a simpler solution.
- Keep Upstate small: collect an accurate, useful report quickly.

## Testing

- Run `make build test` for changes.
- For CLI changes, manually exercise affected options, combinations, and
  modified global configuration defaults.
- Add automated tests for likely regressions and meaningful corner cases; avoid
  tests that merely mirror the implementation.
- Aim to keep test code no larger than application code; reconsider test
  structure and coverage when it exceeds that.
