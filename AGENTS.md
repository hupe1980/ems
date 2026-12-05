# AGENTS.md

These are instructions for every coding agent, and every person, working in this repository. `README.md` says what ems is, and `site/content/docs/` is the guide. Neither is repeated here.

## Ground rules

- **The house is never worse off when the cloud is gone.** Authority is fixed in this order:
  1. the guard (`ems-realtime`): hard limits under § 14a EnWG and § 9 EEG, fuses and device envelopes;
  2. the arbiter;
  3. the planner.

  Nothing a plan, forecast, fleet service or agent says can widen what the guard allows.
- **No AI on the control path.** A model may read, explain and propose. It never sets a device, a limit or a schedule. Advice is a type nothing on the control path consumes. Schedules and setpoints are computed deterministically, and an agent's proposal is recomputed and checked by the core before anything takes effect.
- **Domain crates do no I/O.** Time, sockets and files are inputs. `just purity` enforces this.
- **Numbers that become money or a Nachweis are exact** (`rust_decimal`). `cargo xtask check-wire` checks how they travel.
- **Every regulatory rule cites its primary source** in the document's own numbering, for example `[BK6-22-300 A1 4.5.2]`. Never cite from memory.
- **Hard cuts are fine.** ems is unreleased: no compatibility shims, and SQL schemas are edited in place.
- **A defect class becomes a guard.** A recurring mistake gets a `cargo xtask` check that fails on it.
- **Never discard work you did not make.** Do not run `git checkout`, `restore`, `reset --hard`, `stash` or `clean` over changes you have not read.

## Never touch without a person's explicit request

- The guard and the § 14a/§ 9 limit handling: `crates/ems-realtime`, `crates/ems-grid`.
- The failsafe: the LPC state machine, the heartbeat, the failsafe value and its duration in `crates/ems-drv/src/eebus*` and `services/hemsd/src/runtime/`.
- Release signing, the signed configuration and the update verification in `crates/ems-service`.
- Secrets, keys and committed demo credentials.

## Stack rules

ems is the energy-manager platform of the open utility stack, and the stack's conventions apply:

- **G1–G9.** Contracts are published as data; events are routed by `dataschema`; the classification is broadcast; calls are authenticated; dependencies point down.
- **CE-1–CE-12** for every CloudEvent. The catalogue `ems-events` and its envelope (feature `envelope`) set the attributes.
- **AUT-1–AUT-6.** Every MCP tool declares its autonomy level, and a tool without one is not exposed. Under AUT-2 class D3, anything that affects a device, a limit or the grid is at most `read` and `propose`.
- **Contracts travel with their code.** The event catalogue publishes each type with its envelope, so a receiver parses with what the sender built. The daemon shell `ems-service` knows no catalogue. A stack role contract is declared by the service that sends it, and `cargo xtask check-manifests` fails on a stack URN or a private key in any published crate.

## Build and test

```bash
just ci          # fmt, lint, purity, tests, guards, publishable, deny, doc
just test        # the whole suite (needs EMS_TEST_POSTGRES or a container runtime)
just purity      # no clock, I/O or unsafe in the domain crates
just guards      # contracts, manifests, citations, events, API
cargo xtask check-api --write                     # after changing a route or an event payload
python3 tools/conformance/contracts.py --write    # then regenerate schemas/events
```

Run the focused tests for what you changed, then run `just ci` before proposing a merge. Do not create commits or branches unless asked.

## Comments and docs

- Comment the reason the code cannot state itself: a constraint, a regulation or a workaround.
- Docs state the current truth. No history, no backlog, no TODO lists.
- A tracked file stands on its own. `concepts/` and `specs/` are local and gitignored, so never link into them.
- Prefer updating an existing Markdown file to creating a new one.
