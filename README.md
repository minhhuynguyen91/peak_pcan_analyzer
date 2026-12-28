# PCAN-USB Pro FD Analysis Tool

A Rust desktop application for dual-channel CAN, CAN FD, and LIN analysis using the PEAK-System PCAN-USB Pro FD. It combines live hardware capture, offline trace replay, DBC/ARXML/LDF decoding, CDD/UDS diagnostics, transmit tools, embedded Python automation, and a loopback virtual-bus HTTP API.

Built with `eframe`/`egui`, `tokio`, and RustPython.

## Features

### Live capture and analysis

- Independently configure Channel A and Channel B for CAN/CAN FD or LIN.
- CAN bit-rate presets for Classic CAN and CAN FD.
- LIN bit-rate presets from 1,000 to 20,000 bit/s.
- Separate native trace popup windows for each channel.
- Trace pause/resume and chronological or message-grouped display modes.
- Live pass/stop analysis filter trees with ID, keyword, and payload search.
- Trace toolbar controls for Inspector/Filter sidebar switching, independent filter enable/disable, search, export, clear, and live Δt.
- Ctrl-click a trace row (Cmd-click on macOS) to inspect a stable frame snapshot; selecting two frames measures the time between them, and later selections advance the comparison.
- Result Inspector shows message metadata, payload bytes in grouped hex/ASCII rows, decoded physical and raw signal values, and CAN error details.
- Filter settings remain configured when filtering is disabled; disabled filters pass all channel frames through, and filter controls are visibly disabled in the Filter sidebar.
- Expandable CAN error rows with `TxErr`/`RxErr` details.
- Console window for Python output and CAN transmit/receive errors.
- Live counters, bus status, elapsed time, and hardware error reporting.

### Trace window workflow

- The sidebar opens to the Result Inspector by default and can be collapsed or switched to the Filter configuration panel.
- Use Ctrl-click on Windows/Linux or Cmd-click on macOS anywhere in a message row to inspect that frame. The Inspector keeps a cloned snapshot while live traffic continues.
- The first selected frame sets Δt1; the second sets Δt2. Further selections advance the two-frame comparison. The toolbar badge scales the elapsed time to µs, ms, or s, shows exact timestamps on hover, and clears both cursors when clicked.
- Selected and Δt-anchored rows are highlighted in the trace table.
- The Inspector includes CAN/LIN message name, ID, protocol/channel, direction, DLC, and timestamp. Payloads are grouped into rows of eight bytes with an ASCII preview. Decoded signals show full names, values, units where available, and raw values; CAN error frames show their available error-detail fields.
- The Filter sidebar provides the same enable/disable toggle as the toolbar. Turning filtering off bypasses configured ID and search filters without deleting their settings.

### Offline trace replay

- Open `.asc` or `.csv` traces from the toolbar.
- Classic CAN and CAN FD replay for ASC/CSV input.
- CSV replay and export include protocol, channel, direction, ID, message name, DLC, and payload.
- Hardware transmit controls are disabled while offline inspection is active.

### Database decoding

- Load multiple DBC files and ARXML databases independently per CAN channel.
- Resolve CAN message names and decode DBC signals.
- Load one or more LDF files per LIN channel.
- Inspect LIN frames and decoded LDF signals.
- LDF signal encoding and raw byte editing are available in the LIN tools.

### Signal graphs

- Open multiple native signal graph windows.
- Add signals from either CAN channel's loaded DBC databases.
- Rename graph windows and add/remove plotted signals.
- DBC enumerated values are displayed as labels.
- Shared time-axis pan/zoom and keyboard navigation.
- Place two time markers to measure the elapsed interval.

### CAN Interactive Generator

- Independent transmit lists for Channel A and Channel B.
- Classic CAN and CAN FD support.
- One-shot transmission and cyclic timers from 1 ms to 60,000 ms.
- Raw hex payload editing for up to 64 bytes.
- DBC signal lookup and editable physical values when a DBC message is loaded.

### LIN support

- LIN monitor capture for one or both channels.
- LIN transmit lists with protected ID, DLC, payload, comment, checksum type, one-shot TX, and cyclic TX.
- Classic or enhanced LIN checksum selection.
- LDF schedule-table loading and master-scheduler execution.
- Raw-byte and LDF-signal inspection in the LIN Generator window.
- Master TX overrides and one-shot scheduler frames.

### CDD / UDS diagnostics

- Load a CDD independently for Channel A or Channel B.
- Physical or functional addressing with separate request and response behavior.
- Custom UDS datasets that remain available across CDD reload/unload and session changes.
- Custom hex PDU entry with ISO-TP support.
- Single-frame and multi-frame ISO-TP transmission/reassembly.
- Periodic UDS Tester Present on `3E 00` or `3E 80`.
- Positive, negative, and pending-response status feedback in the service tree and console.
- Configurable ISO-TP and Tester Present behavior per channel.
- UDS Test Suite available in the Diagnostics popup and as a main-window tab (`🧪 UDS Test Suite`) with channel selection, queue editing, runs, and report/CSV/ASC export.

### Embedded Python automation

- Embedded RustPython VM; no separate Python installation is required by the application.
- Multiple script tabs with load, save, new, run, stop, and status handling.
- Standard-library modules such as `json`, `struct`, `time`, and `math`.
- Local helper import support beside a script or in `./scripts/libs`.

Built-in CAN and ISO-TP functions include:

- `send_can1(id, data)` / `send_can2(id, data)`
- `send_fd1(id, data)` / `send_fd2(id, data)`
- `send_isotp1(tx_id, rx_id, data)` / `send_isotp2(tx_id, rx_id, data)`
- `send_isotp_fd1(tx_id, rx_id, data)` / `send_isotp_fd2(tx_id, rx_id, data)`
- `request_isotp1(tx_id, rx_id, data, timeout_ms=1000)` and matching channel/FD variants
- `sleep_ms(ms)`
- `@bus.on_message(id, channel=None)` and `@bus.on_message("*")`
- `@bus.wait_for_message(id, timeout_ms, channel=None)`

The `can_utils` native module provides byte packing, CRC, AES-128/256 CBC and ECB, AES-CMAC, SHA-256, and HMAC-SHA256 helpers.

### Control API

An optional loopback HTTP+JSON API is available for virtual-bus automation.

- Headless virtual CAN mode or GUI mode plus a background API server.
- Bearer-token authentication.
- Virtual Classic CAN and CAN FD transmission/capture.
- ISO-TP send, receive, request, and `wait` operations.
- Python script run/stop operations.
- Simulation start/stop and status endpoints.

The API is isolated to `127.0.0.1` and does not route commands to physical hardware in the virtual backend. See [CONTROL_API.md](docs/CONTROL_API.md) for endpoints and examples.

### Sessions and export

- Save and restore JSON workspace configurations.
- Sessions can preserve channel enablement and protocol, bit rates, DBC/ARXML/LDF/CDD paths, filters, graph windows, TX and LIN lists, custom UDS datasets, script paths, and Tester Present settings.
- Export selected channel traces or combined traces to `.csv`.
- Export CAN-only traces to Vector `.asc`.
- LIN frames are included in CSV exports; ASC export rejects traces containing LIN frames.

## Quick Start

### Windows release

1. Install the PEAK-System device and LIN drivers for your hardware.
2. Ensure `PCANBasic.dll` is beside the executable or in `C:\Windows\System32`.
3. For LIN, bundle or install `PLinApi.dll` and the PEAK LIN driver.
4. Run `pcan_pro_fd_analysis.exe`.
5. Enable Channel A and/or Channel B, select CAN/CAN FD or LIN, then click **Start**.
6. Open a channel trace or tool from the **Trace channels** and **Tools** popup launcher.

The Windows release packaging script adds `PCANBasic.dll` and `PLinApi.dll` from `lib/x64/` when present.

### Control API

Headless virtual mode:

```bash
pcan_pro_fd_analysis.exe --headless --control-port 8080 --control-token my-secret-token
```

GUI mode with the virtual API server:

```bash
pcan_pro_fd_analysis.exe --control-port 8080
```

If `--control-token` is omitted, a random token is printed at startup.

## Building from Source

### Windows cross-build from macOS or Linux

Prerequisites:

- Rust toolchain and Cargo
- `cargo-xwin`
- The `x86_64-pc-windows-msvc` Rust target
- PEAK 64-bit `lib/x64/PCANBasic.lib`
- Optional `lib/x64/PCANBasic.dll`
- Optional `lib/x64/PLinApi.dll` for LIN packages

Install the Windows target and cross-build tool:

```bash
rustup target add x86_64-pc-windows-msvc
cargo install cargo-xwin
```

Build and package:

```bash
chmod +x package_windows.sh
./package_windows.sh v0.1.0
```

The package script creates:

- `dist/pcan_pro_fd_analysis-v0.1.0-windows-x64/`
- `dist/pcan_pro_fd_analysis-v0.1.0-windows-x64.zip`

### Native development

Physical Windows PEAK APIs are compiled behind Windows-specific modules. Run a native build only where the required PEAK drivers and backend support are available:

```bash
cargo run
```

## Tests

Run the Rust test suite:

```bash
cargo test
```

Run the control API smoke test with a headless application:

```bash
python -m unittest tests.test_smoke_control
```

To test a packaged binary:

```bash
CAN_APP_BINARY=/absolute/path/to/pcan_pro_fd_analysis \
CAN_APP_CONTROL_PORT=9876 \
CAN_APP_CONTROL_TOKEN=smoke-test-local-token \
python -m unittest tests.test_smoke_control
```

## Project Structure

```text
.
├── build.rs                     # Windows PEAK linker setup
├── Cargo.toml                   # Rust dependencies and package metadata
├── package_windows.sh           # Windows x64 cross-build and zip packaging
├── lib/x64/                     # PEAK .lib/.dll inputs
├── docs/
│   └── CONTROL_API.md           # HTTP control API reference
├── tests/
│   ├── can_app_client.py        # Python Control API client
│   └── test_smoke_control.py    # Headless API smoke test
└── src/
    ├── main.rs                  # CLI, GUI startup, and headless server startup
    ├── worker.rs                # Live CAN/CAN-FD/LIN worker and TX commands
    ├── state.rs                 # Shared statistics and diagnostic state
    ├── replay.rs                # ASC/CSV offline trace parsing
    ├── pcan_basic/              # PEAK PCAN-Basic FFI bindings
    ├── plin/                    # PEAK PLIN-API dynamic bindings
    ├── filter/                  # Trace frame model and analysis filters
    ├── dbc/                     # DBC parser and symbol lookup
    ├── arxml/                   # ARXML database support
    ├── ldf/                     # LDF parser and signal encoding
    ├── lin/                     # LIN scheduler state and execution
    ├── lin_generator/           # LIN transmit-list model
    ├── cdd/                     # CDD/UDS XML parser
    ├── isotp/                   # ISO-TP segmentation and reassembly
    ├── tx_generator/            # CAN/CAN-FD transmit-list model
    ├── export/                  # CSV and ASC trace exporters
    ├── session/                 # JSON configuration save/load
    ├── script_engine/           # RustPython VM and CAN/ISO-TP bindings
    ├── control_api/             # Loopback HTTP virtual-bus backend
    └── ui/
        ├── mod.rs               # Main application state and popup orchestration
        ├── toolbar.rs           # Hardware controls and session/theme actions
        ├── workspace.rs         # Central workspace and error banner
        ├── statusbar/mod.rs     # Live counters and hardware status
        ├── trace/               # Channel traces, filters, tables, export, and graphs
        ├── tx_panel/            # CAN Interactive Generator
        ├── lin_panel/           # LIN Generator and LDF inspector
        ├── cdd_panel/           # CDD/UDS diagnostics console
        ├── script_panel/        # Python editor and script controls
        ├── console_panel.rs     # Python and bus console
        └── theme.rs             # Light/dark UI theme
```

## Comparison with Vector CANalyzer Pro

| Feature | PCAN-USB Pro FD Analysis Tool | Vector CANalyzer Pro |
| :--- | :--- | :--- |
| **Licensing & Cost** | **Free / Open-Source** (Rust native) | Commercial (High per-seat & option license cost) |
| **Hardware Support** | PEAK PCAN-USB Pro FD (Dual-channel) | Vector VN-series interfaces (up to 32+ channels) |
| **Supported Protocols** | Classic CAN, CAN FD, LIN, ISO-TP, UDS | CAN, CAN FD, LIN, FlexRay, Automotive Ethernet, J1939 |
| **Database Formats** | **DBC, ARXML, LDF, CDD** | DBC, ARXML, LDF, CDD, ODX/PDX, FIBEX, A2L |
| **Trace & Filtering** | Chronological/Grouped views, Pass/Stop filter trees, ID/Payload search, Error details | Visual Measurement Setup, complex stateful triggers, hardware-level filters |
| **Signal Graphing** | Multi-window plots, DBC enum labels, shared zoom, dual time markers | XY plots, state trackers, histograms, GPS/video sync |
| **Interactive Generators** | CAN/FD & LIN TX lists, cyclic timers, physical DBC/LDF signal editing | CAN/LIN IG, visual sequence builders, protocol fault injection |
| **UDS Diagnostics** | CDD parser, ISO-TP, Physical/Functional addressing, Tester Present (`3E`), Custom PDUs | Full UDS/OBD/KWP2000, Seed & Key (`0x27`) DLLs, DTC fault memory UI, Flash loaders |
| **Scripting & Automation** | **Embedded RustPython** (`can_utils` crypto/CRC) + **HTTP/JSON Control API** | CAPL (C-like compiled language) + Windows COM automation |
| **Trace File Formats** | `.asc` (Vector ASCII), `.csv` | `.blf` (Binary), `.mf4` (MDF4), `.asc`, `.csv`, `.mat` |
| **Platform & Footprint** | Lightweight standalone binary (`eframe`/`egui`), virtual headless mode | Heavy Windows-only desktop suite |

## Roadmap

### Phase 1: Industry File Formats & High-Load Performance
- [ ] **Vector `.blf` Support:** Read and write Binary Logging Format traces for compact storage and seamless exchange with Vector tools.
- [ ] **ASAM `.mf4` Export:** Export decoded signals to MDF4 for post-processing in MATLAB, `asammdf`, or Vector vSignalyzer.
- [ ] **Disk-Streaming Trace Buffer:** Offload long-duration, high-load CAN FD captures to disk to maintain low memory usage.

### Phase 2: UDS Diagnostics & E2E Simulation
- [x] **Security Access (`0x27`) Seed & Key:** Support Python callbacks and external Windows SeedKey `.dll` execution directly in the CDD console.
- [x] **DTC Fault Memory Viewer:** Dedicated UI for `0x19` (ReadDTCInformation) decoding status masks and CDD snapshot records.
- [ ] **Automated CRC & Alive Counters:** Built-in rolling counter and CRC-8/16 calculation options per signal in the CAN Interactive Generator.

### Phase 3: Bus Statistics & Protocol Extensions
- [ ] **Bus Load & Jitter Metrics:** Real-time bus load percentage, peak load, frame rate, and min/max/average cycle-time jitter per message ID.
- [ ] **J1939 Transport Protocol:** Multi-packet `TP.CM` / `TP.DT` reassembly and PGN decoding.
- [ ] **Custom Virtual Panels:** Configurable UI widgets (buttons, sliders, indicators) bound to DBC/LDF signals.

### Phase 4: Hardware & CI/CD Expansion
- [ ] **Physical Hardware Mode for Control API:** Optional CLI flag to bridge the loopback HTTP API to physical PCAN/PLIN channels for HIL CI/CD pipelines.
- [ ] **Multi-Adapter & SocketCAN Backend:** Support multiple simultaneous PCAN devices and native Linux SocketCAN interfaces.

### Phase 5: Trace Inspector Improvements
- [x] **Frame-to-Frame Signal Comparison:** Show per-signal value changes between the two Δt-anchored frames.
- [ ] **Trace Selection Actions:** Copy or export the inspected frame, payload, and decoded signals without exporting the full trace.
- [ ] **Keyboard Navigation:** Navigate trace rows and set or clear Δt cursors without requiring a mouse modifier.
- [ ] **Trace UI Regression Tests:** Add automated interaction coverage for row inspection, sidebar switching, and filter enable/disable behavior.

## License

See [LICENSE](LICENSE).
