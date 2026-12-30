# Contributing to ems

By opening a pull request, you license your contribution under the [Platform Contributor License Agreement](CLA.md).

## Before you open a pull request

```sh
just ci      # portal build, format, lint, purity, tests, guards, packaging, deny, docs (needs Node)
```

`just test` needs `EMS_TEST_POSTGRES` or a container runtime. Run the focused tests for what you changed first, then `just ci`.

A change to a page or stylesheet also runs `just gallery`: axe over every daemon page and the portal in light, dark and more contrast, with screenshots in `target/gallery/index.html` to put in the pull request. Pages use the stack's tokens (`crates/ems-service/assets/stack.css`, copied unchanged from the umbrella) and ems's own in `ems.css`; `cargo xtask check-design` fails on a raw or palette colour.

## Rules the checks cannot see

[AGENTS.md](AGENTS.md) holds the ground rules for people and coding agents alike. The ones reviews come back to most:

- The guard (`ems-realtime`) has the last word. Nothing a plan, forecast or agent says widens what it allows.
- Domain crates do no I/O: time, sockets and files are inputs.
- Every regulatory rule cites its primary source in the document's own numbering, such as `[BK6-22-300 A1 4.5.2]`.
- Docs state the current truth: no history, no backlog.

Report a vulnerability as [SECURITY.md](SECURITY.md) describes, not in an issue.
