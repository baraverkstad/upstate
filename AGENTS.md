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

## Releases

### Prepare

1. [USER] Confirm the version and tag (e.g. `2.3.0` and `v2.3`).
2. Check changes since the previous tag for missing changelog items.
3. Check `README.md` and `man/man1/upstate.1` against the CLI.
4. Bump the package version in `Cargo.toml`.
5. Run `make build test` and verify the Upstate version in `Cargo.lock`.
6. Run `orb make clean build test` on Linux.
7. Finalize `CHANGELOG.md` under `## vX.Y - YYYY-MM-DD`. Leave an empty
   `## Unreleased` section above it.

### Commit and tag

8. [USER] Review the release diff and approve the commit.
9. Commit the release changes.
10. [USER] Push `main`.
11. [WAIT] Run `make build-watch` and verify the `latest` image was published.
12. [USER] Tag the verified commit with `git tag vX.Y`.
13. [USER] Push only the release tag with `git push origin vX.Y`.

### Publish

14. [WAIT] Verify the tag's Actions run succeeded, including the draft release.
15. Check the versioned GHCR image for all four platforms.
16. Check the draft for the amd64, arm64, armv6 and armv7 ZIPs.
17. [USER] Review and edit the generated release notes.
18. [USER] Publish the draft on GitHub.
