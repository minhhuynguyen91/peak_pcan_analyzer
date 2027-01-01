# Hardware Bus Interference & Error Injection Guide (STM32 NUCLEO-H723ZG)

This document describes how to pair an **STM32 NUCLEO-H723ZG** (550 MHz ARM Cortex-M7) with an external high-speed CAN FD transceiver to perform physical-layer bit corruption, mid-frame interruption, and Bus-Off testing alongside the **PCAN-USB Pro FD Analysis Tool**.

---

## 1. Why Use an External STM32 Jammer?
- **`PCANBasic.dll` Limitation:** The free PEAK `PCANBasic` API can receive and log CAN error frames (`PCAN_ALLOW_ERROR_FRAMES`), but cannot generate physical-layer bit errors on the wire (which PEAK restricts to the commercial `CanApi4.dll`).
- **Mid-Frame Bit Overwrite:** Because CAN is a wired-AND (*dominant-wins*) bus, an external microcontroller wired to the same `CAN_H`/`CAN_L` pair can decode a target CAN ID in real time and drive `CAN_TX` **dominant (`0`)** for 6 consecutive bit times—forcing the transmitting ECU to detect a **Bit Error**, abort its frame, emit an active **Error Flag**, and increment its `TxErr` counter.
- **Why NUCLEO-H723ZG:** At **550 MHz** (~1.8 ns per clock cycle) with zero-wait-state **ITCM RAM**, the STM32H723ZG has enough deterministic timing headroom to sample Classic CAN (`500 kbit/s` – `1 Mbit/s`) and CAN FD data phases (`2 Mbit/s` – `5 Mbit/s`).

---

## 2. Bill of Materials & Hardware Wiring

### Required Hardware
1. **Dev Board:** STM32 **NUCLEO-H723ZG** (onboard ST-LINK/V3 provides USB Virtual COM Port over `CN1`).
2. **High-Speed CAN FD Transceiver Breakout:**
   - **Recommended (5–8 Mbit/s):** `TCAN1042` / `TCAN1044`, `MCP2562FD`, or `TJA1044` (3.3 V logic I/O compatible).
   - **Avoid for CAN FD:** `SN65HVD230` (limited to 1 Mbit/s Classic CAN; will distort 2–5 Mbit/s FD data phases).

### Pinout Connections (`NUCLEO-H723ZG` → CAN FD Transceiver)

| STM32H723ZG Pin | Function | Nucleo ST Zio Header Location | Transceiver Pin |
| :--- | :--- | :--- | :--- |
| **`PD0`** | `FDCAN1_RX` (GPIO / EXTI) | **`D67` (`CAN`) — CN9 Pin 25** | `RXD` / `CRX` |
| **`PD1`** | `FDCAN1_TX` (GPIO Push-Pull) | **`D66` (`CAN`) — CN9 Pin 27** | `TXD` / `CTX` |
| **`3V3`** | 3.3 V Logic Supply | **CN8 Pin 7** | `VIO` / `VCC` (3.3 V) |
| **`5V`** *(if needed)* | 5 V Transceiver Core Supply | **CN8 Pin 9** | `VCC` (on dual-supply chips like `MCP2562FD`) |
| **`GND`** | Common Ground | **CN8 Pin 11** or **CN8 Pin 13** | `GND` |

### Bus Topology & Termination Rules
```text
[ Sender ECU ] ═══════════════╤══════════════════════════════ [ PCAN-USB Pro FD (Ch A) ]
 (120 Ω term)                 │                                     (120 Ω term)
                    ┌─────────┴─────────┐
                    │  TCAN1042 / 1044  │  <-- Do NOT enable a 3rd 120 Ω resistor!
                    │   RXD       TXD   │
                    └────┬─────────▲────┘
                         │         │  (PD0 = Input/EXTI, PD1 = Push-Pull Output)
                    ┌────▼─────────┴────┐
                    │ NUCLEO-H723ZG     │
                    │  550 MHz Cortex-M7│ ◄═══ USB (CN1 ST-LINK VCP) ═══► [ PC / Rust App ]
                    └───────────────────┘
```
- **60 Ω Total Bus Resistance:** Ensure only the two physical ends of the CAN trunk have `120 Ω` resistors (`60 Ω` measured between `CAN_H` and `CAN_L`). Remove or desolder any onboard `120 Ω` termination jumper on the transceiver breakout board.
- **Common Ground:** Always connect `GND` between the Nucleo board, transceiver, ECU, and PCAN adapter.

---

## 3. STM32 Firmware Architecture (Future Implementation)

### 3.1 GPIO & Timer Setup
- **`PD0` (`CAN_RX`):** Configured as Digital Input with **Falling-Edge `EXTI0` Interrupt** to detect the Start-of-Frame (`SOF`) dominant edge.
- **`PD1` (`CAN_TX`):** Configured as High-Speed Push-Pull Output, initialized to **`GPIO_PIN_SET` (`1` / Recessive)** on boot.
- **`TIM2` (32-bit Timer @ 275 MHz timer clock):** Triggers bit-sampling interrupts at the configured nominal sample point (e.g., `75%`–`80%` of bit time), switching to the data-phase bit period when `BRS = 1` is detected in a CAN FD frame.
- **ITCM Placement (`__attribute__((section(".itcmram")))`):** Place `EXTI0_IRQHandler`, `TIM2_IRQHandler`, and the bit-destuffing state machine in ITCM RAM for zero-wait-state execution at 2–5 Mbit/s.

### 3.2 Real-Time Frame Interception State Machine
1. **Idle:** Wait for falling edge on `PD0` (`SOF`).
2. **Arbitration & ID Decode:** Sample each bit, track consecutive identical bits to skip CAN stuff bits (every 5 identical bits), and shift in the 11-bit or 29-bit CAN ID + `FDF` / `BRS` control bits.
3. **Target Match & Bit Offset:** Once the CAN ID matches the armed rule:
   - Continue counting bits up to `target_bit_offset`.
   - Drive `PD1` **LOW (`0` / Dominant)** for `jam_bits` (default: `6` bit times to guarantee a Bit/Stuff Error).
   - Immediately release `PD1` back to **HIGH (`1` / Recessive)**.
4. **Hardware Watchdog Guard:** Configure an independent hardware timer or SysTick guard that forces `PD1 = HIGH` if `PD1` is ever held dominant for `> 100 µs`, preventing accidental permanent bus lockup.

---

## 4. USB-Serial Control Protocol (ST-LINK VCP @ `115200` or `921600` baud)

The NUCLEO-H723ZG exposes `USART3` (`PD8`/`PD9`) directly over the onboard ST-LINK USB cable (`CN1`).

### PC → STM32 Commands (Newline-Terminated ASCII)

| Command | Example | Description |
| :--- | :--- | :--- |
| `PING` | `PING\n` | Health check; responds with `PONG H723-JAMMER v1\n` |
| `CFG` | `CFG NOM=500000 DATA=2000000\n` | Set nominal and CAN FD data-phase bitrates (bit/s) |
| `ARM` | `ARM ID=0x599 EXT=0 BIT=32 COUNT=5\n` | Corrupt the next `5` frames matching `0x599` at bit offset `32` |
| `RATIO` | `RATIO ID=0x599 EXT=0 BIT=32 PASS=10 DROP=2\n` | Allow `10` frames, corrupt `2` frames cyclically (prevents permanent Bus-Off) |
| `STOP` | `STOP\n` | Disarm immediately and force `PD1 = HIGH` (Recessive) |
| `STAT` | `STAT\n` | Query armed state, matched frame count, and injected error count |

### STM32 → PC Responses
- `OK\n` — Command accepted.
- `HIT ID=0x599 SHOT=1/5\n` — Asynchronous telemetry emitted each time a frame is interrupted.
- `DONE ID=0x599\n` — Emitted when `COUNT` shots complete and the jammer auto-disarms.
- `ERR <reason>\n` — Invalid syntax or out-of-range bitrate/bit offset.

---

## 5. Integration Plan with PCAN-USB Pro FD Analysis Tool

### Phase A: Rust Serial Bridge (`src/hardware_jammer.rs`)
1. Add the `serialport` crate to `Cargo.toml`.
2. Create a lightweight background serial manager in `src/hardware_jammer.rs` that:
   - Lists available COM/tty ports (`COMx` on Windows, `/dev/tty.usbmodem*` on macOS, `/dev/ttyACM*` on Linux).
   - Sends `PING`, `CFG`, `ARM`, `RATIO`, and `STOP` commands.
   - Logs `HIT` and `DONE` telemetry lines into the shared **Console Panel** (`[JAMMER]`).
   - Automatically sends `STOP\n` on disconnect or application exit.

### Phase B: Fault Injector UI Card (`src/ui/fault_panel/`)
Add an **"External Hardware Jammer (STM32)"** collapsible section inside the **Fault & Error Injection** popup:
- **Connection Bar:** Serial Port dropdown + `Connect / Disconnect` button + `Ping` status badge.
- **Bitrate Sync:** Auto-fill `NOM` and `DATA` bitrates from the active Channel A / Channel B configuration.
- **Target & Bit Position:** Reuse the existing channel-scoped **Target** selector (`0x599 CHM_Status`, etc.), plus sliders/inputs for:
  - **Bit Offset** (with quick presets: `SOF/ID`, `Control/DLC`, `Data Byte 0`, `Data Byte 4`, `CRC Field`).
  - **Mode:** `Shot Count (1..50)` (e.g., `35` shots to force ECU Bus-Off) or `Ignore:Destroy Ratio` (e.g., `10:2` for intermittent error testing).
- **Emergency Stop:** Wire the existing **Emergency Stop All Faults** button to also broadcast `STOP\n` to the STM32 over serial.

### Phase C: Embedded RustPython & Control API Hooks
Expose native functions in `src/script_engine/mod.rs` so automated test scripts can orchestrate Bus-Off recovery and UDS DTC verification end-to-end:
- `jammer_connect(port)` / `jammer_disconnect()`
- `jammer_arm(can_id, bit_offset, count=1, extended=False)`
- `jammer_ratio(can_id, bit_offset, pass_count, destroy_count, extended=False)`
- `jammer_stop()`

#### Example Automated Bus-Off Test Script (`docs/scripts/test_bus_off_recovery.py`)
```python
# 1. Connect to NUCLEO-H723ZG jammer and sync 500k / 2M CAN FD bitrates
jammer_connect("COM5")

# 2. Destroy 35 consecutive transmissions of ECU message 0x599 to force TEC >= 256 (Bus-Off)
jammer_arm(can_id=0x599, bit_offset=28, count=35)

# 3. Wait for jammer completion + ECU Bus-Off recovery window
sleep_ms(600)

# 4. Confirm ECU recovers normal transmission and read UDS 0x19 Fault Memory
frame = bus.wait_for_message(0x599, timeout_ms=250)
assert frame is not None, "ECU failed to recover from Bus-Off"

dtc_resp = request_isotp1(0x7E0, 0x7E8, [0x19, 0x02, 0x09])
print("UDS 0x19 DTCs:", [hex(b) for b in dtc_resp])
```
