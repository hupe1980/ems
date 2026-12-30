+++
title = "Gateway and fleet security"
description = "Secure an ems installation: pair the § 14a control box by SKI, scope fleet credentials, sign webhooks, pin TLS roots, verify releases and erase a gateway."
weight = 17

[extra]
group = "Integration and operations"
+++

An ems installation has three identities to check: the gateway serving the household's browser, the grid operator's control box, and any external energy manager allowed to request device schedules. Each has its own credential and its own way to be revoked. This page covers how to verify each one, how fleet services scope access, how secrets and TLS are configured, how to verify a release and how to erase a gateway before it changes hands.

## Gateway trust and pairing

Sign in to **Setup** with the household credential. Before trusting the gateway's HTTPS certificate, compare its fingerprint with the installer's handover record.

The control box reaches the gateway over SHIP, the EEBUS transport in which each side is identified by the subject key identifier (SKI) of its certificate. Before approving a waiting control box, compare its SKI with the one the metering operator provided. An unknown peer waits for approval and exchanges no control data until then. A waiting peer never holds up an approved control box.

The gateway keeps its SHIP key and trusted peers across restarts. On Unix it restricts its ledger to the account that runs it; protect backups the same way, because whoever holds the private key can impersonate the gateway. Keep Modbus equipment on a restricted network: Modbus TCP reads and writes carry no caller identity. [Device guide](@/docs/devices.md).

External energy managers receive individually revocable bearer credentials, and their S2 instructions are attributed to the authenticated subject. Only the household can approve peers, edit goals and add webhook subscribers. A signed-in wall display holds a household session, so place it where only authorised people can use it, and treat the printed sign-in code as a credential. [Household access and handover](@/docs/household.md).

## Fleet access

Fleet services check three things on every call: the caller's capabilities, its tenant and the site. A site credential reads and writes its own records. An operator credential inspects evidence within its assigned tenant. The household's detailed export and erasure are separate capabilities that a record grant never includes.

| Capability | Grants |
|---|---|
| `hems.record.read` | Reading one site's § 14a compliance evidence |
| `hems.record.write` | Submitting one site's records |
| `hems.export.read` | The household's Data Act Article 4 export |
| `hems.fleet.read` | Fleet summaries, the roster and advice within scope |
| `hems.erasure.write` | Erasing a household's record (Art. 17 GDPR) |

Health probes and metrics are meant for the deployment network only; restrict them at the network boundary or move them to the `[service].operations` listener. HTTP metrics are labelled with matched route patterns, so they aggregate without household IDs in labels. [Fleet services](@/docs/services.md).

## Secrets and transport

Configure every deployed credential as a reference: `env:NAME` reads an environment variable and `file:/path` reads a mounted file. A reference that cannot be resolved stops the service at start-up. This example points `obsd` at a key mounted by its deployment:

```toml
[webhook_secrets]
haus-1 = ["file:/run/secrets/haus-1"]
```

### Webhook signing keys

Gateways sign their day reports to the fleet with Standard Webhooks, an HMAC signature over the message ID, the timestamp and the body. Generate one signing key per household. In a trusted shell, this generates the gateway's value:

```sh
export EMS_OBSD_SECRET="whsec_$(openssl rand -base64 32)"
```

Provision the same value in that site's secret list on the collector. Both ends require `whsec_` followed by standard Base64 encoding 24–64 random bytes. The collector accepts a signing timestamp within five minutes of its own clock.

To rotate a key, add the new secret reference to the site's list on the collector, restart the collector, then switch the gateway to the new key. Remove the old key once queued deliveries have resumed.

A signature binds a day report to the sending site, the payload and its delivery time. It proves where the report came from, not that the meter measured correctly.

### TLS

Use the platform's TLS roots for public data providers. A private fleet can restrict a service's outbound trust to its own certificate authority with a pinned bundle, which replaces the platform root store for that client:

```toml
[service.http.tls_roots]
from = "pinned"
bundle = "/etc/hems/fleet-ca.pem"
```

Fleet PostgreSQL connections use TLS by default. Encryption at rest, backup protection and access to restores are the deployment's responsibility. Keep the historian's erasure journal on a different volume from the database, and retain it at least as long as the oldest backup: on start, the historian erases a restored household again.

## Release verification

Each release packages `hemsd`, `bemsd` and `cemsd` separately for x86-64 and ARM64 Linux, with a CycloneDX software bill of materials for each daemon, a `SHA256SUMS` file and build provenance attestations. The attestations are SLSA provenance signed by GitHub Actions: they record which workflow, commit and repository built each archive. From the directory holding a downloaded gateway archive, verify its origin:

```sh
gh attestation verify hemsd-*.tar.gz --repo hupe1980/ems
```

The binaries are built with `cargo auditable`, so `cargo audit bin hemsd` on an extracted binary checks its embedded dependency list against the RustSec advisories.

Install gateway software and configuration through the installer or the operating system. Fleet services can distribute signed manifests, but the gateway has no automatic installer for them.

## Decommissioning

Erase the household before a gateway changes hands. Stop the gateway, then list what it holds:

```sh
hemsd erase --config house.toml
```

Without `--yes` the command removes nothing. Add `--yes` to erase. It removes the records, credentials, trusted peers, goals and subscriptions, every measurement series in both resolutions, the installation journal and the previous configuration, and prints a receipt that counts what it removed and names no one. Keep the receipt with the handover papers.

- **Evidence not yet forwarded to the fleet stops the erasure**, because it exists nowhere else. Start the gateway and let it forward. `--discard-owed-evidence` destroys it instead, and the receipt says how much.
- **A running gateway is refused**, because erasing under it would drop the network operator's § 14a session.
- **An interrupted erasure continues** when you run the command again.
- **The configuration file stays.** It still describes the household, so replace it before the next start.

The command deletes the data and returns the space to the file system. It cannot reach blocks that flash storage has retired, so for a disk that leaves your control, also use the device's own secure erase.

Records already forwarded to the fleet remain subject to the fleet's own retention policy. [Security controls and residual risks](https://github.com/hupe1980/ems/blob/main/THREAT_MODEL.md).
