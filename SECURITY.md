# Security policy

This page explains how to report a vulnerability in ems, what happens next, and where to send a report about a running installation. The design and its threat model are described in [THREAT_MODEL.md](THREAT_MODEL.md) and in the [security guide](https://hupe1980.github.io/ems/docs/security/).

## Report privately

Use GitHub's private vulnerability reporting: <https://github.com/hupe1980/ems/security/advisories/new>. Do not open a public issue, pull request or discussion for a vulnerability.

A useful report contains:

- the commit or version;
- the component: a daemon, a crate, a driver, the portal or the image;
- the steps that reproduce it;
- what an attacker gains.

Reports can be in English or German.

## In scope

- The code in this repository: the daemons under `services/`, the crates, the drivers and their protocol handling (EEBUS/SHIP, Modbus, OCPP, OPC UA, M-Bus, Matter), the portals, the container images and the files under `deploy/`.
- Anything that lets a party other than the network operator change what the guard allows. That includes widening a § 14a or § 9 EEG limit, suppressing the failsafe, and forging a control-box limit.
- The published site, where it misstates a security property of the code.

## Not in scope

- **A running installation.** ems is software that installers, households and operators run, and this project runs none. Send a vulnerability in an installation (its network, configuration or devices) to its operator. If the cause is in this code, report it here as well.
- The demo and rehearsal commands as shipped. They use committed, demo-only credentials on loopback on purpose.
- Findings that need a compromised host, physical access to the box, or a malicious operator. Also out of scope: volumetric denial of service, and missing hardening headers on the documentation site.
- Vulnerabilities in a device's own firmware. Report those to its manufacturer.

## What happens next

| Step | Within |
|---|---|
| The report is acknowledged | 5 working days |
| A first assessment: in scope or not, and how severe | 14 days |
| A fix is published, or a reason why not and a date | 90 days |

The reporter is kept informed at each step and may ask for a status at any time.

## Advisories

A confirmed vulnerability is fixed on `main` and published as a GitHub Security Advisory. The advisory lists the affected versions, the fix and a CVE where one is assigned. The reporter is credited unless they ask not to be.

Disclosure is coordinated. The advisory is published when the fix is available or at the end of the 90 days, whichever comes first, unless both sides agree otherwise. Only the latest release and `main` receive fixes.

## Good faith

Research that follows this policy, avoids harm to people's data, devices and the grid, and allows a reasonable time to fix before disclosure is welcome. The project will not take legal action against it.

Test against your own installation and devices. Never test against a household's, a building's or a network operator's equipment without its owner's permission.
