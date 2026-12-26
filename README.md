# PCAN-USB Pro FD Analysis Tool

An in-house, CANoe-style dual-channel CAN / CAN FD / LIN analysis and test automation desktop application built in Rust (`eframe` / `egui` + `tokio`) for **PEAK-System PCAN-USB Pro FD** hardware.

---

## Key Features

- **Independent Channel Trace Windows:**
  - Configure each connector (Ch A / Ch B) independently for CAN / CAN FD or LIN.
  - LIN capture uses monitor-only mode, with an independently selectable baud rate (default `19,200 bit/s`).
  - Separate native OS popup windows show the selected protocol, including LIN frame IDs and payloads; DBC decoding applies to CAN only.
  - Load an independent Vector `.dbc` database per CAN channel to resolve symbolic message names.
  - Add multiple signal graph popup windows, select DBC signals from either CAN channel, and rename each graph window; enumerated DBC values appear as labels, with decoded numeric values used when no label exists. Pan and zoom the shared time axis, then place two time markers to measure Δt.
  - Real-time **Analysis Filter Tree** per channel (`Pass` / `Stop` filter groups, live keyword/ID/data search, chronological and grouped-by-message display modes).
  - **Expandable `CAN Error` Rows (`TxErr` / `RxErr`):** Inline error frames with expandable sub-rows (`ECC`, `Code`, `Bit Position`, `ID`, `DLC`, and `Data 00-07`).
- **CDD / UDS Diagnostics:**
  - Load one `.cdd` per CAN channel, choose physical or functional addressing with separate request IDs, and enter hex bytes with optional `0x` prefixes (normalized when leaving the field or sending).
  - Add reusable **Custom Datasets** alongside `.cdd`-defined services (always listed at the end of the tree and preserved across `.cdd` reload/unload and sessions) with automatic Single/Multi-frame ISO-TP support.
  - Visual UDS feedback in the service tree and console: positive responses (`SID + 0x40`) highlight **green**, `NRC 0x78` stays **pending/amber**, and other negative responses (`0x7F`) highlight **red**.
  - Optionally enable periodic Tester Present (`3E 00` or `3E 80`) while measuring, with a configurable interval in milliseconds (default `2,000 ms`). These settings are saved with the session.
- **Interactive Generator (`📡 TX Generator (IG)`):**
  - Configure independent transmit lists for **CAN 1** and **CAN 2**.
  - Supports **Classic CAN** and **CAN FD** frames, custom hex payloads (up to 64 bytes), **one-shot event triggers (`⚡ Send`)**, and **cyclic timers** (`1 ms` – `60,000 ms`).
- **Embedded Python Test Sequencer (`🐍 Python Script`):**
  - Zero-install embedded Python VM (`rustpython-vm`) with stdlib (`json`, `struct`, `time`, `math`, etc.), `can_utils` (CRC-8/16/32 and u16/u32 packing), and multi-script tab/list management (`New`, multi-file `Load .py`, `Save .py`).
  - Automate sweeps, rolling counters, CRC checks, ISO-TP transfers, and multi-channel sequences using built-in functions:
    - `send_can1(id, [b0, b1, ...])` / `send_can2(id, [b0, b1, ...])` — Classic CAN TX
    - `send_fd1(id, [b0, b1, ...])` / `send_fd2(id, [b0, b1, ...])` — CAN FD TX
    - `send_isotp1` / `send_isotp2` / `send_isotp_fd1` / `send_isotp_fd2` — ISO-TP TX (up to 4095 B)
    - `request_isotp1` / `request_isotp2` / `request_isotp_fd1` / `request_isotp_fd2` — ISO-TP TX + reassembled RX
    - `sleep_ms(ms)` — Interruptible delay in milliseconds
    - `@bus.on_message(id, channel=None)` / `@bus.on_message("*")` — Async RX handler
    - `@bus.wait_for_message(messageID, time, channel=None)` — Synchronous wait returning `1` when received or `-1` on timeout/error.
  - Scripts with `@bus.on_message` handlers remain active until stopped (transmit functions are disabled inside `on_message` callbacks).
- **Loopback HTTP Control API (`--control-port` / `--headless`):**
  - Automate virtual CAN/ISO-TP TX/RX, message waiting (`/can/wait`), and Python script execution over HTTP+JSON with Bearer token authentication. See [CONTROL_API.md](CONTROL_API.md) for the full endpoint reference.
- **Session Save/Load & Trace Export:**
  - Save and restore channel protocols, bitrates, `.dbc` and per-channel `.cdd` paths, custom CDD datasets, external `.py` script paths, graph window titles and selected signals, filter trees, and TX Generator lists via `.json` session files.
  - Export per-channel or combined gateway traces to **Vector `.asc`** or **`.csv`**; LIN traces export to CSV.

---

## Quick Start (Windows 11)

1. **Install PEAK Driver:** Ensure the official **PEAK-System Device Driver** (`PCAN_USB.sys`) is installed on your Windows 11 PC.
2. **Unzip & Run:** Extract the release `.zip` (ensuring `PCANBasic.dll` is either in the same folder as `pcan_pro_fd_analysis.exe` or in `C:\Windows\System32`) and double-click **`pcan_pro_fd_analysis.exe`**.
   - LIN also requires the PEAK LIN driver and `PLinApi.dll`; the packaging script includes it when `lib/x64/PLinApi.dll` is present.
3. **Connect & Measure:**
   - Enable Ch A and/or Ch B, choose CAN / CAN FD or LIN, and click **`⚡ Start`**.
   - LIN channels capture only; TX Generator and UDS transmission remain CAN-only.
   - Use **`Popup Windows`** to open channel traces, add signal graph windows, or open the **TX Generator (IG)** and **Python Script**.

*(Troubleshooting tip: If a red LED flickers on your PCAN-USB Pro FD and `CAN Error` rows appear in the trace, verify 120 Ω bus termination, `CAN_H`/`CAN_L` wiring, and whether your target ECU expects Classic CAN (`FD` unchecked) or CAN FD.)*

---

## Building from Source

### Prerequisites
- Rust toolchain (`rustup` / `cargo`)
- **For Windows cross-compilation from macOS/Linux:**
  - `cargo-xwin` (`cargo install cargo-xwin`)
  - Windows target (`rustup target add x86_64-pc-windows-msvc`)
  - PEAK's 64-bit `PCANBasic.lib` placed in `lib/x64/PCANBasic.lib` (and `lib/x64/PCANBasic.dll` for release packaging)
  - `lib/x64/PLinApi.dll` for LIN support in Windows release packages

### Run Locally (macOS / Linux)
```bash
cargo run
```

### Build & Package Windows Release (`.zip`)
```bash
chmod +x package_windows.sh
./package_windows.sh v0.1.0
```
The packaged release archive is written to `dist/pcan_pro_fd_analysis-v0.1.0-windows-x64.zip`.

---

## Project Structure

```text
├── build.rs                 # Cross-platform linker setup for PCANBasic.lib on Windows
├── package_windows.sh       # Cross-compile & zip packaging script for Windows x64
├── lib/x64/                 # PEAK PCANBasic.lib (build) & PCANBasic.dll (release bundle)
└── src/
    ├── main.rs              # Entry point, CLI flags & Tokio worker bootstrap
    ├── pcan_basic.rs        # PEAK PCAN-Basic FFI bindings (Windows)
    ├── state.rs             # Thread-safe shared counters, trace buffer & diagnostics state
    ├── worker.rs            # Background CAN/CAN-FD RX/TX and LIN monitor worker
    ├── plin.rs              # Windows PLIN-API dynamic bindings for LIN capture
    ├── cdd.rs               # Vector .cdd (CANdelaStudio) XML parser
    ├── dbc.rs               # Vector .dbc parser & ID/name lookup
    ├── filter.rs            # Trace frame model, inline CAN Error details & filter engine
    ├── replay.rs            # Offline .asc / .csv trace loader
    ├── tx_generator.rs      # Interactive Generator (IG) cyclic & event TX model
    ├── isotp/               # ISO 15765-2 Single/Multi-frame reassembly & TX framing
    ├── control_api/         # Loopback HTTP+JSON Control API (system, scripts, can, isotp, backend)
    ├── script_engine/       # Embedded RustPython multi-script sequencer & bus/ISO-TP bindings
    ├── session/             # JSON workspace session save/load
    ├── export/              # Vector .asc & .csv trace exporter
    └── ui/
        ├── mod.rs           # Main eframe app state & viewport orchestration
        ├── theme.rs         # Dark/Light theme & color palette
        ├── toolbar.rs       # Hardware controls, channel toggles & session actions
        ├── statusbar.rs     # Live RX/TX counters, bus load & hardware status
        ├── workspace.rs     # Central workspace layout
        ├── trace/           # Dual popup Trace windows, filter tree, table & signal graphs
        ├── cdd_panel/       # CDD / UDS Diagnostics console, service tree & custom datasets
        ├── tx_panel.rs      # Interactive Generator (IG) popup window
        └── script_panel/    # Multi-script Python editor, sidebar, toolbar & help popup
```

---

## Feature Comparison & Roadmap

A feature-by-feature comparison between **PCAN-USB Pro FD Analysis Tool** and **Vector CANalyzer Pro**, highlighting current capabilities and planned improvements.

| Feature Area | PCAN-USB Pro FD Tool (Current) | Vector CANalyzer Pro | Planned Improvements (Roadmap) |
| :--- | :--- | :--- | :--- |
| **Hardware & Channels** | Dual-channel (Ch A / Ch B) via PEAK PCAN-USB Pro FD (`PCANBasic` & `PLinApi`). | Multi-vendor & multi-channel (Vector VN series, XL API; 32+ channels). | Multi-device support (simultaneous connection of multiple PCAN-USB Pro FD adapters). |
| **Bus Protocols** | Classic CAN, CAN FD, **ISO-TP (multi-frame)**, and LIN (Monitor-only). | CAN, CAN FD, CAN XL, LIN (Master/Slave), FlexRay, Automotive Ethernet, J1939. | **LIN Master Scheduler** (frame header TX & schedule tables via `PLinApi`). |
| **Database Support** | `.dbc` (CAN signal decoding) and `.cdd` (UDS configuration). | `.dbc`, `.ldf`, `.arxml`, `.cdd`, `.odx`/`.pdx`, `.fibex`. | **`.ldf` parser** for LIN signal decoding/encoding and **`.arxml`** support. |
| **Workspace & Session** | Full JSON workspace save/restore (channels, bitrates, `.dbc`/`.cdd` paths, graph windows, filters, TX lists, and UDS settings). | Binary/XML configuration files (`.cfg`) saving full measurement setup, window layouts, and panels. | Keep session schema synchronized with new features (e.g., LIN schedules, QoL settings). |
| **Trace Window** | Native popups, Pass/Stop filter trees, live search, chronological/grouped modes, and inline CAN Error rows. | Trace with customizable columns, per-ID cycle time (Δt) stats, color rules, and error triggers. | Per-ID cycle time tracking (`Δt` min/max/avg) and custom conditional row color highlighting. |
| **Graphics & Data Analysis** | Multi-window signal plotter, DBC enum labels, shared time axis pan/zoom, and 2-marker `Δt` measurement. | Graphics, State Tracker, XY-plots, math/FFT channels, Statistics window, and Data numeric window. | General UX and quality-of-life (QoL) improvements for smoother graphing workflows. |
| **Interactive Generator (IG)** | Independent CAN 1 & 2 TX lists, Classic/FD (up to 64B), cyclic (`1–60,000 ms`) & one-shot triggers, and **editable decoded DBC signals**. | CAN & LIN IG with Signal Generators (sine, ramp, toggle) and auto CRC / Alive Counter calculation. | **LIN Interactive Generator** (Master frame/signal TX alongside CAN IG). |
| **Diagnostics (CDD / UDS)** | Per-channel `.cdd`, physical/functional IDs, **multi-frame ISO-TP**, periodic Tester Present (`3E 00`/`3E 80`), **CDD tree UI**, and **auto-decoded responses**. | Full Diagnostic Console (service/DID browser, auto-decoded responses, DTC viewer, multi-frame ISO-TP). | **Security Access (`0x27`) DLL importer** for automated seed-and-key calculation. |
| **Scripting & Automation** | Zero-install embedded Python (`rustpython-vm`), `send_can/fd`, `sleep_ms`, `@bus.on_message` RX callbacks, and a **Host-Client architecture** for external Python control (replacing `win32com`). | CAPL (event-driven C-like scripting with timers, signals, diagnostics, file I/O) & .NET/COM API. | Sample test automation templates and example workspaces. |
| **Logging & Replay** | Export to Vector `.asc` and `.csv` (LIN to `.csv`). Offline mode and replay on trace and graph | Live background logging (`.blf`, `.asc`, `.mf4`), Offline Mode, and Replay Block. | Support more log file's formats. |
