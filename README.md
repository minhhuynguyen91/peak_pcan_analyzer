# PCAN-USB Pro FD Analysis Tool

A Rust desktop application for dual-channel CAN, CAN FD, and LIN analysis using PEAK-System PCAN-USB Pro FD hardware. It combines live hardware capture, offline trace replay, DBC/ARXML/LDF decoding, CDD/UDS diagnostics, transmit tools, embedded Python automation, and a loopback virtual-bus HTTP API.

Built with `eframe`/`egui`, `tokio`, `RustPython`, and `autors-blf`.

## Quick Start

### LIN hardware setup

* **Windows:** Install the PEAK-System driver package, which includes the LIN driver. If the application reports that `PLinApi.dll` is missing, place that DLL beside the application executable.
* **Linux:** Install PEAK's [PLIN-Linux driver package](https://www.peak-system.com/fileadmin/media/linux/lin.php) for your running kernel; follow its [Quick Start Guide](https://www.peak-system.com/fileadmin/media/linux/files/lin/PLIN-Linux-Driver_QuickStart_eng.pdf). PEAK recommends DKMS so the driver is rebuilt for kernel updates. After installation, connect the interface and confirm `/dev/plin0` or `/dev/plin1` exists and `libplin.so` is installed in a standard library location or beside the application. Ensure your user has permission to access the device nodes.
* **macOS:** Live LIN hardware capture is not supported by this application on macOS. MacCAN provides CAN/CAN FD only; installing the Linux PLIN driver does not enable LIN on macOS. Use Windows or Linux for live LIN. On macOS, LIN trace replay and offline LDF decoding are available.

On a supported platform, start the application, enable the channel connected to the LIN bus, select **LIN**, set the bus baud rate, then click **Start**.

### Windows release

1. Install the PEAK-System device and LIN drivers.
2. Ensure `PCANBasic.dll` is beside the executable or in `C:\Windows\System32`.
3. If `PLinApi.dll` is not available from the PEAK driver installation, place it beside the executable.
4. Run `pcan_pro_fd_analysis.exe`.
5. Enable Channel A and/or Channel B, select CAN/CAN FD or LIN, then click **Start**.
6. Open channel traces, views, HMI panels, and tools from the card-based launcher rows.

The Windows packaging script includes `PCANBasic.dll` and `PLinApi.dll` from `lib/x64/` when present.

### Control API

**Headless virtual mode:**

```bash
pcan_pro_fd_analysis.exe --headless --control-port 8080 --control-token my-secret-token
```

**GUI mode with the virtual API server:**

```bash
pcan_pro_fd_analysis.exe --control-port 8080
```

> **Note:** If `--control-token` is omitted, a random token is printed at startup.

## Building from Source

PCAN-Basic is loaded dynamically at runtime with `libloading`, so no compile-time
linker dependency on `PCANBasic.lib` is required on any platform. The application
still builds and runs offline (trace replay, DBC/ARXML/LDF decoding, Python
automation, and the virtual Control API) when no PEAK driver is installed.

Runtime PCAN-Basic lookup order:
* **Windows:** `PCANBasic.dll` beside the executable, then the system search path (`C:\Windows\System32`).
* **Linux:** `libpcanbasic.so` beside the executable or `./`, `/usr/lib`, `/usr/local/lib`, architecture library directories, then the dynamic loader path.
* **macOS:** `libPCBUSB.dylib` beside the executable (or `.app/Contents/Frameworks`), `/usr/local/lib`, `/opt/homebrew/lib`, then the dynamic loader path.

### Linux native build and packaging

**Prerequisites:**
* Rust toolchain and Cargo
* Linux desktop build dependencies for `eframe`/`egui` (X11/Wayland development libraries)
* `xdg-desktop-portal` at runtime for native file dialogs (`rfd` uses the `xdg-portal` backend)
* PEAK PCAN-Linux driver and `libpcanbasic.so` for live hardware capture (not bundled with the package)
* PEAK PLIN-Linux (`/dev/plin0`, `/dev/plin1`, and `libplin.so`) for live LIN hardware capture
* For cross-compiling from macOS: Docker and [`cross`](https://github.com/cross-rs/cross) (`cargo install cross --locked`); this builds the x86_64 Linux target

```bash
chmod +x package_linux.sh
./package_linux.sh v0.1.0
```

The package script creates:
* `dist/pcan_pro_fd_analysis-v0.1.0-linux-<arch>/` containing the stripped executable, `install_desktop.sh`, `pcan_pro_fd_analysis.desktop`, `README.md`, and `docs/`
* `dist/pcan_pro_fd_analysis-v0.1.0-linux-<arch>.tar.gz`

The binary does not link against or bundle `libpcanbasic.so`; install the PEAK driver and shared library separately, then run `./install_desktop.sh` to install the binary and desktop entry under `~/.local`.

### macOS native build and packaging

**Prerequisites:**
* Rust toolchain and Cargo with `aarch64-apple-darwin` and/or `x86_64-apple-darwin` targets
* PEAK MacCAN `libPCBUSB.dylib` for live CAN/CAN FD capture (not bundled with the package)

```bash
chmod +x package_macos.sh
./package_macos.sh v0.1.0
```

The package script builds the installed macOS target(s), uses `lipo` to create a
universal binary when both targets are installed, generates `AppIcon.icns` with
`iconutil`, ad-hoc signs the bundle, and zips it with `ditto`. It creates:
* `dist/PCAN-USB Pro FD Analysis.app` (with `NSHighResolutionCapable=true` and bundled docs)
* `dist/pcan_pro_fd_analysis-v0.1.0-macos-universal.zip` when both architectures are available, otherwise `...-macos-arm64.zip` (or the host architecture)

On macOS, MacCAN `libPCBUSB` supports CAN/CAN FD only. Live LIN hardware are not supported; offline LDF decoding, LIN trace replay, and offline CAN/CAN FD analysis remain available.

### Windows cross-build from macOS or Linux

**Prerequisites:**
* Rust toolchain and Cargo
* `cargo-xwin`
* The `x86_64-pc-windows-msvc` Rust target
* Optional `lib/x64/PCANBasic.dll`
* Optional `lib/x64/PLinApi.dll`

```bash
rustup target add x86_64-pc-windows-msvc
cargo install cargo-xwin
chmod +x package_windows.sh
./package_windows.sh v0.1.0
```

The package script creates:
* `dist/pcan_pro_fd_analysis-v0.1.0-windows-x64/`
* `dist/pcan_pro_fd_analysis-v0.1.0-windows-x64.zip`

### Native development

Run the native build in an environment with the required PEAK drivers and hardware support for live capture:

```bash
cargo run
```

### Platform Notes & Known Deviations

- **Dynamic PCAN-Basic loading:** PEAK PCAN-Basic is loaded at runtime via `libloading` on all platforms, so no compile-time `PCANBasic.lib` link is required. When the shared library is missing, Startup/Start reports a clear hardware error in the status banner and Console, while offline trace replay, decoding, Python automation, and the virtual Control API remain functional.
- **macOS live capture is Channel A only:** MacCAN `libPCBUSB` supports Channel A CAN/CAN FD only. Channel B is not supported for live capture, and live LIN hardware capture is not supported. The UI does not display a persistent platform note; the limitation is documented here. Selecting Channel B for live capture reports an error at Start. Offline CAN/CAN FD trace replay, DBC/ARXML decoding, offline LDF decoding, LIN trace replay, and virtual bus workflows remain available.
- **Linux live capture requires external PEAK components:** The Linux package does not bundle `libpcanbasic.so`; install PEAK PCAN-Linux separately (the binary also fails its packaging check if linked against `libpcanbasic.so`). Live LIN requires the PEAK PLIN-Linux devices (`/dev/plin0`, `/dev/plin1`) and `libplin.so`; otherwise live LIN reports a clear unsupported/missing-driver error while offline LDF/replay remains available.
- **Linux file dialogs:** `rfd` uses the `xdg-portal` + `async-std` backend on Linux, so an `xdg-desktop-portal` service is required at runtime for native open/save dialogs.
- **macOS packaging arch selection:** `package_macos.sh` creates a universal binary with `lipo` when both `aarch64-apple-darwin` and `x86_64-apple-darwin` targets are installed; otherwise it emits an architecture-specific zip (`-macos-arm64.zip` on Apple Silicon).
- **Cross-platform packaging:** `package_all.sh` packages platforms buildable on the current host (`macos` + `windows` by default on macOS, `linux` + `windows` on Linux, `windows` on Windows). On macOS, explicitly request Linux with `./package_all.sh v0.1.0 linux` or `all`; this requires [`cross`](https://github.com/cross-rs/cross) and Docker and produces an x86_64 Linux package. The Linux package script writes the tarball directly to `dist/`, regardless of the directory from which it is invoked.

## Features

### Main dashboard and workspace

* Responsive card-based top toolbar grouped into **Mode**, **Trace File**, **Session & View**, **Measurement**, **Channel A**, and **Channel B** cards.
* Channel cards show an active-channel border highlight and expose enablement, protocol, and bit-rate controls in one place.
* Two centered launcher rows organize tools into **Channels**, **Views**, and **HMI Panels** on the first row, then **Tools**, **Diagnostics**, and **Actions** on the second.
* The **HMI Panels** card provides panel selection, an explicit **Open** action, and access to the shared **Env Vars** editor.
* **Views** groups the **+ Graph**, **Bus Stats**, and **Console** actions, while **Actions** groups combined trace export and guarded clear-all.
* Quick `TX 1 (0x101)` / `TX 2 (0x102)` test-frame triggers live in the **Measurement** card, and offline mode clearly disables hardware TX.
* Scrollable central workspace with a unified light/dark theme and shared card styling.
* Status bar uses a color-coded `Running` / `Offline Log` / `Stopped` pill, live RX/TX channel counters, elapsed timer, and streaming status.
* Default window size is `1280×820` with a minimum of `1040×640`.

### Live capture and analysis

* Independently configure Channel A and Channel B for CAN/CAN FD or LIN.
* CAN bit-rate presets for Classic CAN and CAN FD.
* LIN bit-rate presets from `1,000` to `20,000` bit/s.
* Separate native trace popup windows for each channel.
* Trace pause/resume and chronological or message-grouped display modes.
* Pass/stop analysis filter trees with ID, keyword, and payload search.
* Independent filter enable/disable controls that preserve filter configuration when bypassed.
* Expanded CAN error rows with `TxErr`/`RxErr` details.
* Console window with severity filtering for Python output, script error tracebacks, and CAN transmit/receive errors.
* Live RX/TX counters, bus status, elapsed time, and hardware error reporting.

### Trace Inspector and frame measurement

* The trace sidebar defaults to the **Result Inspector** and can switch to **Filter** configuration or collapse.
* `Ctrl+click` on Windows/Linux or `Cmd+click` on macOS to clone a stable frame snapshot for inspection.
* Select frames in sequence to set `Δt1` and `Δt2`; the toolbar displays the elapsed time and exact timestamps on hover.
* Selected frames and both `Δt` anchors are highlighted in the trace table.
* The Inspector shows protocol, channel, direction, ID, DLC, timestamp, payload hex/ASCII data, DBC/ARXML/LDF decoded signals, raw values, units, and available CAN error fields.
* Click the `Δt` toolbar badge to clear both cursors.

### Offline trace replay

* Open `.asc`, `.csv`, or `.blf` traces from the toolbar.
* Replay Classic CAN, CAN FD, CAN error frames, and LIN frames where supported by the selected format.
* Normalize loaded timestamps to a relative trace origin.
* Disable hardware transmit controls while offline inspection is active.
* Load `.blf` captures using the `autors-blf` reader and export them back to Vector BLF.

### Database decoding

* Load multiple DBC files and ARXML databases independently per CAN channel.
* Resolve CAN message names and decode DBC/ARXML signals.
* Load multiple LDF files per LIN channel.
* Inspect LIN frames and decoded LDF signals.
* Edit raw LIN bytes or encode and inspect selected LDF signals.

### Signal graphing

* Open multiple native signal graph windows and assign custom titles.
* Add signals from either CAN channel's loaded DBC databases.
* Choose **Linear**, **Step**, **Points**, or **Step + Points** rendering per signal.
* Normalize each signal to its own time origin and custom Y axis.
* Enumerated DBC/ARXML values are displayed as labels.
* Cached graph series decimation supports up to `100,000` displayed points.
* Pause graph updates independently of live measurement.
* Pan, zoom, hover, and use mouse/keyboard controls for time-axis navigation.
* Place and drag `T1`/`T2` markers in the plot or marker bar to measure `Δt`.
* Keyboard controls include `Space` for pause/resume, `F` for measure mode, `M` for markers, and `Escape` to clear markers.

### Panel Designer (HMI)

* Build operator panels in a separate popup window per panel, with **Preview Mode** for live use and **Design Mode** for editing.
* Drag, resize, snap-to-grid, duplicate, and delete widgets on a scrollable canvas.
* **16 widget types:** LED, Switch, Odometer, Numeric Display, Numeric Input, Slider, Button, Text Label, Text Input, Text Output, Gauge, Progress Bar, Enum ComboBox, Hex Display, Multi-State LED, and Group Box.
* Bind widgets to DBC signals from CAN 1/CAN 2 (with searchable signal picker) or to workspace environment variables (`Float`, `Int`, `Bool`, `String`).
* Interactive DBC-bound widgets encode physical values into a shadow payload seeded from live frames and transmit single-shot Classic CAN or CAN FD frames sized to the DBC message while preserving sibling signals.
* Environment Variables editor shared across panels and saved with sessions.
* Export and import panels as `.panel.json` files, with referenced environment variables embedded and ID/title collision handling on import.
* A fresh workspace includes a demo panel, and a ready-to-import example is provided in [`docs/examples/demo_panel.panel.json`](docs/examples/demo_panel.panel.json).

See [`docs/PANEL_DESIGNER.md`](docs/PANEL_DESIGNER.md) for the full guide, widget properties, keyboard shortcuts, bindings, and the export format.

### CAN Interactive Generator

* Independent transmit lists for Channel A and Channel B.
* Classic CAN and CAN FD frames with raw payload editing up to 64 bytes.
* One-shot transmission and cyclic timers from `1 ms` to `60,000 ms`.
* DBC signal lookup and editable physical values.
* Raw-byte and decoded-signal inspectors.

### CAN Fault & Error Injection

* Dedicated **Fault Injector** popup launched from the **Tools** card (with an active-fault badge) or from the CAN Interactive Generator toolbar.
* Non-destructive rules applied to the outbound clone right before transmission — configured TX messages are never overwritten.
* Channel-scoped target picker: lists TX Generator frames and loaded DBC/ARXML messages for the active channel only, with a search box filtering by message name or hex/decimal CAN ID (e.g. `CHM`, `0x599`, `599`). Switching channels clears the search and resets a target from the other channel to `Manual`.
* Protocol/E2E faults: CRC corruption (`XOR` presets or custom mask), frozen/skipped alive counter (nibble or full byte), DLC mismatch, custom bit-flip masks, and frame drop / mute (simulated timeout).
* Physical-layer disturbance: dual-channel bit collision using Channel B with an inverted payload and a safety-capped burst (`1..=10` shots). Rules are auto-disarmed with a console warning if the disturb channel is not initialized in CAN mode.
* Per-rule arm/disarm toggles, `Continuous` / `Next N Frames` / `Timed Burst` durations, burst/shot and hit counters, `Trigger Now`, duplicate and delete actions, plus a live clean-vs-corrupted hex diff preview with clickable byte selection.
* Master arm/bypass switch and **Emergency Stop All Faults**; injected TX frames are tagged `[FAULT]` in the trace table and console log.
* Fault rules are saved with sessions (restored disarmed for safety) and can be programmed through the Control API (`GET/POST /faults`, `POST /faults/clear`).

### LIN support

* LIN monitor capture for one or both channels.
* LIN transmit lists with protected ID, DLC, payload, comment, checksum type, one-shot TX, and cyclic TX.
* Classic or enhanced LIN checksum selection.
* LDF schedule-table loading and master-scheduler execution.
* Raw-byte and LDF-signal inspection in the LIN Generator window.
* Master TX overrides and one-shot scheduler frames.

### CDD / UDS diagnostics

* Load a CDD independently for Channel A or Channel B.
* Physical or functional addressing with channel-specific request/response IDs.
* Custom UDS datasets that remain available across CDD reload/unload and session changes.
* Custom hex PDU entry with ISO-TP support.
* Single-frame and multi-frame ISO-TP transmission and reassembly.
* Periodic UDS Tester Present on `3E 00` or `3E 80`.
* Positive, negative, and pending-response feedback in the service tree and console.
* ISO-TP transport settings for CAN FD, BRS, block size, STmin, padding, and filler byte.
* Fault Memory view for UDS `0x19` DTC reads and `0x14` clearing.
* DTC parsing with J2012 powertrain/chassis/body/network formatting, status masks, supported-DTC records, snapshot data, and extended records.

### Security Access and UDS Test Suite

* UDS `0x27` RequestSeed/SendKey state machine.
* Odd security-level validation and handling for NRC `0x35`, `0x36`, `0x37`, and `0x78`.
* Seed/Key provider support for:
  * Python-generated keys.
  * Vector-style Windows SeedKey DLLs.
* CANdelaStudio Lite-style UDS Test Suite in the Diagnostics popup and main-window tab.
* Channel selection, CDD service queue editing, custom sequences, and precondition support.
* Live pass/fail/timeout/error results.
* Export test reports as HTML and CSV.
* Export the test trace as ASC or BLF.

### Embedded Python automation

* Embedded `RustPython` VM; no separate Python installation is required.
* Multiple script tabs with new, load, save, run, stop, and status badges (`Running`, `Stopped`, `⚠ Error`).
* Synchronized line-number gutter with translucent red error-line highlighting.
* Synchronous pre-flight syntax checking before spawning a VM thread, plus `catch_unwind` VM panic recovery to keep the desktop UI and bus workers isolated from script failures.
* Dismissible diagnostic error card below the editor with clickable `Line X, Col Y` jump-to-source badges, one-click traceback copy, automatic mapping of helper-library exceptions back to the calling script line, and red `[ERROR]` logging in the Console panel.
* Standard-library modules such as `json`, `struct`, `time`, and `math`.
* Local helper imports beside a script or in `./scripts/libs`.
* Listener scripts can use `main_loop()` for queued RX processing and top-level TX.

Built-in CAN and ISO-TP functions include:
* `send_can1(id, data)` / `send_can2(id, data)`
* `send_fd1(id, data)` / `send_fd2(id, data)`
* `send_isotp1(tx_id, rx_id, data)` / `send_isotp2(tx_id, rx_id, data)`
* `send_isotp_fd1(tx_id, rx_id, data)` / `send_isotp_fd2(tx_id, rx_id, data)`
* `request_isotp1(tx_id, rx_id, data, timeout_ms=1000)` and matching channel/FD variants
* `sleep_ms(ms)`
* `@bus.on_message(id, channel=None)` and `@bus.on_message("*")`
* `@bus.wait_for_message(id, timeout_ms, channel=None)`

UDS Security Access globals include `uds_security_unlock1`, `uds_security_unlock2`, `unlock_security`, and `compute_seed_key_dll`.

The `can_utils` native module provides byte packing, CRC, AES-128/256 CBC/ECB, AES-CMAC, SHA-256, and HMAC-SHA256 helpers.

### Virtual ECU and Control API

* Optional loopback HTTP+JSON API with Bearer-token authentication.
* Headless virtual CAN mode or GUI mode plus a background API server.
* Virtual Classic CAN and CAN FD transmission/capture.
* ISO-TP send, receive, request, and wait operations.
* UDS sequence execution and report generation.
* Python script run/stop operations with structured `script_id`, `status`, and `error` (`kind`, `exc_type`, `message`, `line`, `column`, `traceback`) reporting.
* Trace export through the API.
* Software ECU responder with configurable request/response rules, delays, NRC `0x78` pending responses, multi-frame responses, and XOR seed/key behavior.
* The virtual backend is isolated to `127.0.0.1`; it does not route commands to physical hardware.

See [`docs/CONTROL_API.md`](docs/CONTROL_API.md) for endpoints and examples.

### Sessions and trace export

* Save and restore JSON workspace configurations.
* Sessions preserve channel enablement/protocol/bit rates, DBC/ARXML/LDF/CDD paths, filters, graph windows and plot styles, TX/LIN lists, custom UDS datasets, script paths, Tester Present settings, Security Access settings, UDS test queues, panels and their window states, and environment variables.
* Export channel or combined traces to CSV or Vector BLF.
* Export CAN-only traces to Vector ASC.
* LIN traces are included in CSV and BLF exports; ASC export rejects traces containing LIN frames.
* Export UDS test results as HTML or CSV.


## Tests

Run the Rust test suite:

```bash
cargo test
```

Run the repository smoke test:

```bash
python -m unittest tests.test_smoke_control
```

Run the documented headless virtual ECU and UDS end-to-end suite:

```bash
python docs/tests/test_e2e_headless.py
```

To test a packaged binary:

```bash
CAN_APP_BINARY=/absolute/path/to/pcan_pro_fd_analysis \
CAN_APP_CONTROL_PORT=9876 \
CAN_APP_CONTROL_TOKEN=smoke-test-local-token \
python docs/tests/test_e2e_headless.py
```

## Project Structure

```text
.
├── build.rs                     # Build script (PCAN-Basic is loaded dynamically at runtime)
├── Cargo.toml                   # Rust dependencies and package metadata
├── package_windows.sh           # Windows x64 cross-build and zip packaging
├── package_linux.sh             # Linux release package and desktop installer
├── package_macos.sh             # macOS .app bundle, icon, ad-hoc signing, and zip
├── assets/                      # Bundled fonts and AppIcon.png
├── lib/x64/                     # PEAK .lib/.dll inputs
├── docs/
│   ├── CONTROL_API.md           # HTTP control API reference
│   ├── PANEL_DESIGNER.md        # Panel Designer (HMI) user guide
│   ├── examples/                # Importable example panel (.panel.json)
│   ├── scripts/                 # Runnable Python automation examples
│   │   └── libs/                # Security and UDS helper modules
│   └── tests/                   # Headless API client and end-to-end suite
├── tests/
│   ├── can_app_client.py        # Python Control API client
│   └── test_smoke_control.py    # Virtual-bus smoke and script error tests
└── src/
    ├── main.rs                  # CLI, GUI startup, and headless server startup
    ├── worker.rs                # Live CAN/CAN-FD/LIN worker and TX commands
    ├── state.rs                 # Shared statistics, console logs, and diagnostic state
    ├── replay.rs                # ASC/CSV/BLF offline trace parsing
    ├── ecu_responder.rs         # Software ECU responder for virtual/hardware tests
    ├── pcan_basic/              # Runtime-loaded PEAK PCAN-Basic FFI bindings
    ├── plin/                    # Platform-aware PEAK PLIN-API dynamic bindings
    ├── filter/                  # Trace frame model and analysis filters
    ├── dbc/                     # DBC parser and symbol lookup
    ├── arxml/                   # ARXML database support
    ├── ldf/                     # LDF parser and signal encoding
    ├── lin/                     # LIN scheduler state and execution
    ├── lin_generator/           # LIN transmit-list model
    ├── cdd/
    │   ├── mod.rs               # CDD/UDS XML parser
    │   └── uds_test.rs          # UDS test queue and asynchronous runner
    ├── isotp/                   # ISO-TP segmentation and reassembly
    ├── panel/                   # Panel definitions, export envelope, runtime bindings
    ├── tx_generator/            # CAN/CAN-FD transmit-list model and fault-injection engine
    ├── export/
    │   ├── mod.rs               # ASC/CSV/BLF trace exporters
    │   ├── blf.rs               # Vector BLF writer
    │   └── uds_report.rs        # HTML UDS test report generator
    ├── uds_dtc/
    │   ├── mod.rs               # DTC exports
    │   ├── j2012.rs             # J2012 DTC formatting
    │   ├── parser_19.rs         # UDS 0x19 response parser
    │   └── status_mask.rs       # DTC status-mask helpers
    ├── uds_security/
    │   ├── mod.rs               # Seed/Key state machine and provider trait
    │   ├── python_provider.rs   # Python Seed/Key provider
    │   └── vector_dll.rs        # Windows Vector DLL provider
    ├── session/                 # JSON configuration save/load
    ├── script_engine/
    │   ├── mod.rs               # RustPython VM, pre-flight compile, and CAN/ISO-TP bindings
    │   └── error.rs             # Structured ScriptError extraction and panic guard
    ├── control_api/
    │   ├── mod.rs               # Loopback router and bearer authentication
    │   ├── backend.rs           # Virtual simulation backend
    │   ├── can.rs               # CAN capture and transmission endpoints
    │   ├── faults.rs            # CAN fault-injection rule endpoints
    │   ├── isotp.rs             # ISO-TP endpoints
    │   ├── scripts.rs           # Python script execution and error status endpoints
    │   ├── uds.rs               # UDS sequence, report, and trace endpoints
    │   └── system.rs            # Health, status, and simulation endpoints
    └── ui/
        ├── mod.rs               # Main application state and popup orchestration
        ├── toolbar.rs           # Hardware controls and session/theme actions
        ├── workspace.rs         # Central workspace and error banner
        ├── statusbar/mod.rs     # Live counters and hardware status
        ├── trace/               # Traces, filters, Inspector, export, and signal graphs
        ├── tx_panel/            # CAN Interactive Generator
        ├── fault_panel/         # Fault & Error Injection popup (builder, rules table, hex diff)
        ├── lin_panel/           # LIN Generator and LDF inspector
        ├── panel_panel/         # Panel Designer canvas, widgets, and inspector
        ├── cdd_panel/
        │   ├── mod.rs           # CDD/UDS diagnostics popup
        │   ├── security.rs      # Security Access provider UI
        │   ├── dtc_view.rs      # UDS 0x19 fault-memory UI
        │   ├── test_suite/      # UDS queue, runner, results, and report UI
        │   ├── console.rs       # UDS PDU console
        │   └── service_tree.rs  # CDD/custom-service browser
        ├── script_panel/
        │   ├── mod.rs           # Python script window orchestration
        │   ├── sidebar.rs       # Script tabs and status/error badges
        │   ├── editor.rs        # Line-number gutter and red error-line highlighting
        │   └── error_banner.rs  # Dismissible traceback card and jump-to-line badge
        ├── console_panel.rs     # Python, script error, and bus console
        └── theme.rs             # Light/dark UI theme
```

## License

See [LICENSE](LICENSE).
