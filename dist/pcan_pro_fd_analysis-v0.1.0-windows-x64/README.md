# PCAN-USB Pro FD Analysis Tool

An in-house, cross-platform CAN & CAN FD bus analysis and gateway validation desktop application written in Rust. Designed as a lightweight, zero-license-fee alternative to Vector CANoe/CANalyzer for dual-bus ECU and gateway testing using the **PEAK-System PCAN-USB Pro FD** (`IPEH-004061`).

---

## Key Features

* **Dual-Channel Architecture (`CAN 1` & `CAN 2`):** Independent configuration, bitrates, and real-time RX/TX frame counters for both channels on the PCAN-USB Pro FD.
* **Native OS Popup Trace Windows:** Separate multi-viewport windows (`Trace — CAN 1 (Ch A)` and `Trace — CAN 2 (Ch B)`) that can be dragged across multiple monitors to inspect gateway traffic without message ID collisions.
* **Per-Channel `.dbc` Database Support:** Load distinct Vector `.dbc` files onto `CAN 1` and `CAN 2` (via `can-dbc`) to resolve human-readable message names across gateway translations.
* **CANoe-Style Analysis Filter Tree:**
  * Multiple collapsible **Filter Groups** (`Filter Group 0`, `Filter Group 1`, etc.) per channel.
  * **Stop Filter (`⛔`)** and **Pass Filter (`✅`)** supporting both `.dbc` Message Names (e.g., `EngineStatus`) and Hex CAN IDs (`0x404`).
  * Live `<Search>` bar and **Show changed events only** toggle.
* **Reusable Session Configurations (`.json`):** Save and reload channel settings, bitrates, window states, filter groups, and linked `.dbc` paths (`💾 Save Config` / `📂 Load Config`).
* **Trace Log Export (`.asc` & `.csv`):** Export individual channel traces or a time-synchronized combined gateway trace (`CAN 1 + CAN 2`) to **Vector ASCII (`.asc`)** or **CSV (`.csv`)**.
* **Ergonomic Dark & Light Theme:** Built-in low-glare dark mode with semantic color coding (`Rx`, `Tx`, CAN ID, and DBC Message Names) plus a one-click Light Mode toggle.

---

## Project Structure

```text
pcan_pro_fd_analysis/
├── Cargo.toml
├── README.md
└── src/
    ├── main.rs          # Application entry point & Tokio runtime initialization
    ├── state.rs         # Thread-safe shared telemetry, error banners, and trace buffer
    ├── worker.rs        # Background async PEAK CAN hardware I/O worker
    ├── dbc.rs           # Vector .dbc file parser & ID/name resolver
    ├── filter.rs        # Multi-group Pass/Stop filter & payload deduplication engine
    ├── session.rs       # JSON workspace configuration serialization
    ├── export.rs        # Vector .asc and .csv trace exporters
    └── ui/
        ├── mod.rs       # Main eframe app & multi-viewport state coordinator
        ├── theme.rs     # Dark/Light color palette & egui visuals
        ├── toolbar.rs   # Top ribbon (Start/Stop, TX triggers, Config Save/Load, Theme)
        ├── statusbar.rs # Bottom status bar (channel RX/TX counters & elapsed time)
        ├── workspace.rs # Central workspace & error banner renderer
        └── trace.rs     # Native OS popup Trace windows & Analysis Filter sidebars
```

---

## Prerequisites & Hardware Drivers

### Hardware
* **PEAK-System PCAN-USB Pro FD** (`IPEH-004061`) or **PCAN-USB FD** (`IPEH-004022` / `IPEH-004023`).

### OS Drivers & Libraries
* **Windows:** Install the official PEAK-System Windows Device Drivers (`PCAN-USB` / `PCAN-Basic`).
* **macOS:** Install `libusb` via Homebrew:
  ```bash
  brew install libusb
  ```
* **Linux:** Uses the mainline `peak_usb` kernel driver or `libusb-1.0-0-dev`.

---

## Building & Running

### Run Locally (Development / Release)
```bash
cargo run --release
```

### Build Native Windows Executable (`.exe`)
On a Windows machine with the Rust MSVC toolchain installed:
```bash
cargo build --release
# Output: target/release/pcan_pro_fd_analysis.exe
```

### Cross-Compile for Windows from macOS
1. Install the Windows GNU target and MinGW linker:
   ```bash
   rustup target add x86_64-pc-windows-gnu
   brew install mingw-w64
   ```
2. Ensure `.cargo/config.toml` specifies the MinGW linker:
   ```toml
   [target.x86_64-pc-windows-gnu]
   linker = "x86_64-w64-mingw32-gcc"
   ar = "x86_64-w64-mingw32-ar"
   ```
3. Compile the release binary:
   ```bash
   cargo build --release --target x86_64-pc-windows-gnu
   # Output: target/x86_64-pc-windows-gnu/release/pcan_pro_fd_analysis.exe
   ```

---

## Quick Start Guide

1. **Connect Hardware:** Plug in your **PCAN-USB Pro FD** and connect `CAN 1 (Ch A)` and `CAN 2 (Ch B)` to your ECU/gateway test bench.
2. **Configure Channels:** Select active channels and bitrates in the top ribbon.
3. **Load Databases:** Inside each popup Trace window (`Trace — CAN 1` and `Trace — CAN 2`), click **`📂 Load CAN 1 DBC`** and **`📂 Load CAN 2 DBC`** to attach each bus's `.dbc` file.
4. **Start Measurement:** Click **`⚡ Start`** in the top toolbar to begin live capture. Use **`📤 TX CAN 1 (0x101)`** or **`📤 TX CAN 2 (0x102)`** to inject test frames.
5. **Filter & Export:** Use the **`⧩ Filter`** sidebar in each window to isolate target messages, then click **`💾 Export`** (per channel) or **`💾 Export Combined`** to save `.asc` / `.csv` logs, and **`💾 Save Config`** to preserve your workspace for future test runs.
