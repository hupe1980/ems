# fleetd

Fleet enrolment, configuration and release manifests, and the operator desk. An installer provisions a single-use enrolment secret; a gateway exchanges it for a site credential and reports the configuration version it runs.

fleetd distributes Ed25519 signatures made by an external signer and never holds the signing key. `hemsd` does not fetch releases or configurations from it. [Configuration example](fleetd.example.toml)

| Route | Result |
|---|---|
| `POST /v1/enrol` | single-use enrolment |
| `GET /v1/config` | the signed configuration for this box |
| `POST /v1/config/running` | which version it is actually running |
| `GET /v1/releases/{component}` | a signed release manifest |
| `GET /v1/fleet` | every enrolled gateway, its version and when it was last heard from |
| `/mcp` | the fleet roster for an agent, when `[mcp]` is enabled |

## Operator desk

Open `/desk` through the [OIDC ingress](../../deploy/oidc/README.md). Filter to **Needs attention** or search by site. The desk shows 15 sites per page, prioritised by condition. Expand a site to plot up to 32 check-ins against their UTC send times, as feeder reading age, report age or delivery delay. **Receipt timestamps** lists the source readings.

Open **Metered energy** and choose 1, 7, 30 or 90 days ending on a Berlin date. **Open meter day** shows the underlying quarter-hour table. The energy view reads from `histd`.

<img src="../../site/static/screens/operator-desk.png" width="800" alt="Operator desk showing a feeder reading growing stale across successive gateway check-ins">

The desk ships inside `fleetd`. After editing the chart or its Tailwind styles in `web/portal/desk`, run `just portal-build` and rebuild the binary.

Gateways post to `/v1/checkins` with their site bearer. Send `sent_at` every 30 seconds, with optional `feeder_at` and `report_at` in Unix seconds. Synchronise the gateway clock. The fleet accepts sends up to 90 seconds old and ignores duplicates or out-of-order sends. Omit an observation when its time is unknown. A closure is reported by the gateway.

To rehearse a stalled feeder, set `FLEET_SITE_TOKEN` to an enrolled simulator's credential and run:

```sh
python3 xtask/fleet_checkin.py http://127.0.0.1:7180 --stalled-feeder --count 3
```

Refresh the desk during the rehearsal. Gateway contact stays current while the feeder reading ages. After the simulator stops, the gateway becomes silent once receipt age exceeds 90 seconds. Feeder readings age out after 120 seconds and report closures after 36 hours. `GET /v1/desk` returns `rows`, `page` (zero-based), `page_size`, `total`, `attention` and `matched`. Search with `q` and select `filter=all|attention|current`. Counts cover authorised names matching the search. `matched` also applies the status filter. For a rehearsal, pass `filter=cohort&run=ID`. Add `?site=SITE` for one site’s receipt history.

## Rehearse a gateway update

Run `just canary-trial` to freeze 100 simulated sites, verify a signed candidate and restart a disposable gateway. The desk distinguishes a rejected signature or digest, wrong target, rollback, stale readiness and a qualified build. Select **Rehearsal cohort** to search the original membership after new sites enrol. Open **Build and readiness evidence** to see the candidate and reported running digests. Read one run with `GET /v1/desk/canary?run=ID` using the operator grant.

## Licence

MIT OR Apache-2.0
