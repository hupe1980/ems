# ems-flex

Translate household assets into S2 resource descriptions and a manager’s instructions back into device commands. S2 lets a Customer Energy Manager schedule a resource using its operating limits, stored energy or available programmes. The wire types come from [s2-kit](https://github.com/hupe1980/s2-kit).

| Control type | Resource represented |
|---|---|
| Fill Rate Based Control (FRBC) | A battery, hot-water tank or EV with a known storage session. Charge and discharge rates account for efficiency. |
| Power Envelope Based Control (PEBC) | A bounded charge point, curtailable PV inverter or heat pump with a power ceiling. |
| Operation Mode Based Control (OMBC) | A device with discrete operating states, such as an SG Ready heat pump. |
| Power Profile Based Control (PPBC) | An appliance with a fixed programme and a permitted start window. |

Use `describe_site` to enumerate the supported descriptions and the assets it could not describe. Resource and operating-mode IDs derive from the asset identity so a reconnect preserves the references a manager has cached.

`Session` runs on s2-kit's `RmSession`, which handles the handshake (`v1.0.0` and `0.0.2-beta`), acknowledgements and their timeouts, the execution-time schedule, and validates every message both ways. `Session` adds the household's part: the offer, instructions in ems units (refusing on the wire what it cannot express) and status reporting. `envelope_steps` returns each step of a PEBC envelope with its interval. Wake it at `poll_timeout` so a scheduled instruction starts on time. The gateway owns the transport and checks whether an accepted instruction can reach an actuator. [S2 standard](https://s2standard.org)

[API reference](https://docs.rs/ems-flex) · [Guide](https://hupe1980.github.io/ems/docs/flexibility/)

## License

MIT OR Apache-2.0
