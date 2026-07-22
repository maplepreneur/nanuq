# Patches vs upstream ksni 0.3.6

Upstream: https://github.com/iovxw/ksni (0.3.6)

## XAyatanaLabel support

GNOME / Zorin AppIndicator only shows **panel text** from the
Ayatana extensions (`XAyatanaLabel` / `XAyatanaLabelGuide`), not from
the SNI `Title` property (which is tooltips / a11y).

Added:

- `Tray::x_ayatana_label()` / `Tray::x_ayatana_label_guide()`
- D-Bus properties + `XAyatanaNewLabel` signal
- Change detection in the properties monitor

Remove this tree and switch `Cargo.toml` back to crates.io when upstream
gains equivalent API.
