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
- **CDD / UDS Diagnostics:** Load one CDD per CAN channel, choose physical or functional addressing with separate request IDs, and enter hex bytes with optional `0x` prefixes (normalized when leaving the field or sending). Optionally enable periodic Tester Present (`3E 00` or `3E 80`) while measuring, with a configurable interval in milliseconds (default `2,000 ms`). These settings are saved with the session.
- **Interactive Generator (`📡 TX Generator (IG)`):**
  - Configure independent transmit lists for **CAN 1** and **CAN 2**.
  - Supports **Classic CAN** and **CAN FD** frames, custom hex payloads (up to 64 bytes), **one-shot event triggers (`⚡ Send`)**, and **cyclic timers** (`1 ms` – `60,000 ms`).
- **Embedded Python Test Sequencer (`🐍 Python Script`):**
  - Zero-install embedded Python VM (`rustpython-vm`)—no external Python installation required on test benches.
  - Automate sweeps, rolling counters, CRC checks, and multi-channel sequences using built-in functions:
    - `send_can1(id, [b0, b1, ...])` — Send Classic CAN frame on CAN 1
    - `send_can2(id, [b0, b1, ...])` — Send Classic CAN frame on CAN 2
    - `send_fd1(id, [b0, b1, ...])` — Send CAN FD frame on CAN 1
    - `send_fd2(id, [b0, b1, ...])` — Send CAN FD frame on CAN 2
    - `sleep_ms(ms)` — Interruptible delay in milliseconds
    - `@bus.on_message(id)` / `@bus.on_message("*")` — Handle a matching CAN frame or all CAN IDs
      (`bus` is preloaded; `import bus` also works).
      Callbacks receive `message.id`, `message.dlc`, `message.data`, and `message.channel`.
  - Scripts with message handlers remain active until stopped. Handlers are receive-only; CAN transmit functions are disabled inside callbacks.
  - Common Python built-ins and control flow are available, but the Python standard library is not loaded.
  - Load and save reusable `.py` test scripts directly from the editor.
- **Session Save/Load & Trace Export:**
  - Save and restore channel protocols, bitrates, `.dbc` and per-channel `.cdd` paths, graph window titles and selected signals, filter trees, and TX Generator lists via `.json` session files.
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
    ├── main.rs              # Entry point & Tokio worker bootstrap
    ├── PCANBasic.rs         # PEAK PCAN-Basic FFI bindings (Windows)
    ├── state.rs             # Thread-safe shared counters, trace buffer & commands
    ├── worker.rs            # Background CAN/CAN-FD RX/TX and LIN monitor worker
    ├── plin.rs              # Windows PLIN-API dynamic bindings for LIN capture
    ├── dbc.rs               # Vector .dbc parser & ID/name lookup
    ├── filter.rs            # Trace frame model, inline CAN Error details & filter engine
    ├── tx_generator.rs      # Interactive Generator (IG) cyclic & event TX model
    ├── script_engine.rs     # Embedded RustPython test sequencer
    ├── session.rs           # JSON workspace session save/load
    ├── export.rs            # Vector .asc & .csv trace exporter
    └── ui/
        ├── mod.rs           # Main eframe app state & viewport orchestration
        ├── theme.rs         # Dark/Light theme & color palette
        ├── toolbar.rs       # Hardware controls, channel toggles & session actions
        ├── statusbar.rs     # Live RX/TX counters, bus load & hardware status
        ├── workspace.rs     # Central workspace layout
        ├── trace.rs         # Dual popup Trace windows & expandable error rows
        ├── tx_panel.rs      # Interactive Generator (IG) popup window
        └── script_panel.rs  # Embedded Python script editor & runner popup window
```
