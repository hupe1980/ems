# Recordings

A recording is what one real device answered at one moment, and what the profile read from it.

```bash
hemsd device read 192.168.1.50 --record sungrow-sh-sh10rt.toml
```

Compare the printed values with the inverter's own display or app before you hand the file in. It contains the model, the day and the registers the profile reads. It does not contain the serial number or the address.

Add the file here and to `RECORDINGS` in `src/modbus/profile.rs`. The tests replay it, and the profile's evidence changes from `manual` to `recorded`.
