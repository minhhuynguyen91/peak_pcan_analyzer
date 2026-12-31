# Control API Reference

The Control API provides a local HTTP+JSON interface for headless test automation and external Python/script clients against the software-only `VirtualCanBackend`.

---

## Starting the Server

Bind the loopback HTTP server (`127.0.0.1`) with `--control-port`:

```bash
# Headless virtual simulation mode (no GUI)
cargo run -- --headless --control-port 8080 --control-token my-secret-token

# GUI mode + background virtual Control API server (auto-generates token if omitted)
cargo run -- --control-port 8080
```

- `--control-port <PORT>`: Required to enable the HTTP server. Always binds to `127.0.0.1`.
- `--headless`: Runs without the desktop GUI (`--control-port` is required).
- `--control-token <TOKEN>`: Optional static bearer token (`--control-port` required). If omitted, a random 64-hex-character token is generated and printed at startup.

### Authentication

Every endpoint requires an `Authorization` header:

```http
Authorization: Bearer <TOKEN>
```

## Example scripts and headless tests

The runnable embedded-Python examples are in [`scripts/`](scripts/), with
reusable helpers in [`scripts/libs/`](scripts/libs/). Their imports are
available when the script is run from this workspace. Listener scripts may
queue messages in `@bus.on_message` callbacks and process/transmit them from a
top-level `main_loop()` function, which the script engine calls between
listener polls. Do not transmit from an `on_message` callback.

Run the stdlib-only Control API end-to-end suite from the repository root:

```bash
python docs/tests/test_e2e_headless.py
```

The suite launches the headless app itself. Set `CAN_APP_BINARY` to use an
already-built executable, or override `CAN_APP_CONTROL_PORT` and
`CAN_APP_CONTROL_TOKEN` when needed.

---

## Endpoints

### 1. System & Simulation (`src/control_api/system.rs`)

| Method | Path | Description |
| :--- | :--- | :--- |
| `GET` | `/health` | Health check (`{ "ok": true, "version": "..." }`). |
| `GET` | `/status` | Current simulation state, bus counters, and loaded/running script statuses. |
| `POST` | `/sim/start` | Starts the virtual CAN simulation and resets counters. |
| `POST` | `/sim/stop` | Stops all running scripts and halts the virtual CAN simulation. |

---

### 2. Script Sequencer (`src/control_api/scripts.rs`)

| Method | Path | Request Body | Description |
| :--- | :--- | :--- | :--- |
| `POST` | `/scripts/run` | `{ "name": "test.py", "code": "...", "path": "..." }` | Loads/reloads a Python script (`code` optional if `path` is readable on disk) and runs it on the virtual backend. |
| `POST` | `/scripts/stop` | `{ "name": "test.py" }` (or `"*"`) | Stops the named running script, or all running scripts with `"*"`. |

Both `POST /scripts/run` and every entry of `GET /status` return structured script
diagnostics. A syntax error is detected by the pre-flight compile check, so it is
already reported in the `/scripts/run` response; runtime exceptions and recovered
VM panics are recorded while the script runs (the process keeps running):

```json
{
  "script_id": "tab_1",
  "name": "broken.py",
  "path": null,
  "is_running": false,
  "status": "failed",
  "last_status": "Python Error:\n  File \"broken.py\", line 12, column 5\nSyntaxError: invalid syntax",
  "error": {
    "kind": "SyntaxError",
    "exc_type": "SyntaxError",
    "message": "invalid syntax",
    "line": 12,
    "column": 5,
    "traceback": "  File \"broken.py\", line 12, column 5\nSyntaxError: invalid syntax"
  }
}
```

`status` is one of `idle`, `running`, `stopped` or `failed`; `error` is `null` unless
`status == "failed"`. `kind` is one of `SyntaxError`, `ImportError`, `RuntimeError`
or `PanicRecovered`.

---

### 3. CAN & Wait (`src/control_api/can.rs`)

#### `POST /can/send`
Send a raw Classic CAN / CAN FD frame, or an ISO-TP payload when `is_isotp` is `true`.

```json
{
  "channel": 1,
  "id": 288,
  "is_fd": false,
  "data": [17, 34, 51],
  "is_isotp": false,
  "rx_id": 296
}
```
- `is_isotp` (optional, default `false`): When `true`, segments and transmits `data` via ISO-TP (up to 4095 bytes; `rx_id` defaults to `id + 8` if omitted).
- Response: `{ "accepted": true }`

#### `GET /can/messages`
Query captured virtual CAN frames.
- Query params: `?limit=100&id=0x120&channel=1` (`limit` max `10000`, `id` supports decimal or `0x`-prefixed hex, `channel` `1` or `2`).
- Response: `{ "messages": [...], "count": <usize> }`

#### `DELETE /can/messages`
Clears captured messages from the virtual buffer.
- Response: `{ "cleared": <usize> }`

#### `POST /can/wait`
Waits up to `timeout_ms` for a message matching `id` (and optional `channel` and `data`), returning its timestamp in milliseconds if found, or `0` on timeout/error.

```json
{
  "channel": 1,
  "id": "0x222",
  "data": [222, 173],
  "timeout_ms": 1000,
  "is_isotp": false,
  "tx_id": "0x7E0",
  "is_fd": false
}
```
- `id`: Decimal integer (`546`) or hex string (`"0x222"`).
- `data` (optional): Exact payload bytes to match; omit to match any payload for `id`.
- `is_isotp` (optional, default `false`): When `true`, reassembles incoming ISO-TP frames on `id` (`rx_id`) using `tx_id` for Flow Control.
- Response:
  - Found: `{ "found": true, "timestamp_ms": 42 }`
  - Timeout / Not Found: `{ "found": false, "timestamp_ms": 0 }`

---

### 4. ISO-TP (`src/control_api/isotp.rs`)

#### `POST /isotp/send`
Transmits a Single-Frame or Multi-Frame ISO-TP payload (1–4095 bytes) using the same transport layer as `send_isotp1` / `send_isotp_fd1`.

```json
{
  "channel": 1,
  "tx_id": "0x7E0",
  "rx_id": "0x7E8",
  "is_fd": false,
  "data": [34, 241, 144]
}
```
- Response: `{ "accepted": true, "bytes_sent": 3 }`

#### `POST /isotp/receive`
Listens for and reassembles an incoming ISO-TP payload on `rx_id` (automatically sending Flow Control on `tx_id` and handling UDS `0x78` Response Pending).

```json
{
  "channel": 1,
  "tx_id": "0x7E8",
  "rx_id": "0x7E0",
  "is_fd": false,
  "timeout_ms": 1000
}
```
- Response:
  - Received: `{ "received": true, "data": [34, 241, 144] }`
  - Timeout: `{ "received": false, "data": [] }`

#### `POST /isotp/request`
Sends an ISO-TP request and waits for the reassembled ISO-TP response (`request_isotp1` / `request_isotp_fd1` equivalent).

```json
{
  "channel": 1,
  "tx_id": "0x7E0",
  "rx_id": "0x7E8",
  "is_fd": false,
  "data": [34, 241, 144],
  "timeout_ms": 1500
}
```
- Response: `{ "ok": true, "data": [98, 241, 144, ...] }`

---

### 5. UDS Security Access (`0x27`) (script globals)

Scripts run via `/scripts/run` can use the following globals (all return the computed key as `bytes`, or an empty `bytes` when the ECU is already unlocked):

| Global | Signature | Description |
| :--- | :--- | :--- |
| `uds_security_unlock1` | `uds_security_unlock1(level, dll_path=None, variant="")` | Performs the full 0x27 Seed/Key exchange on channel 1. |
| `uds_security_unlock2` | `uds_security_unlock2(level, dll_path=None, variant="")` | Performs the full 0x27 Seed/Key exchange on channel 2. |
| `unlock_security` | `unlock_security(channel, level, dll_path=None, variant="")` | Performs the full 0x27 Seed/Key exchange on the given channel (1 or 2). |
| `compute_seed_key_dll` | `compute_seed_key_dll(dll_path, seed, level, variant="", options=None)` | Computes a key from a seed using a Vector SeedKey DLL (Windows only). `seed` is a list of bytes. |

- `dll_path`: optional path to a Vector SeedKey `.dll`. When omitted, the active Python script must define `generate_key(seed, level, variant) -> bytes`.
- `variant`: ECU variant name (e.g. `"CommonDiagnostics"`); defaults to `""`.
- `level`: UDS security access level (`0x01`, `0x03`, …).
- Returns `bytes` (the computed key, or empty bytes when already unlocked).
- Raises on transport error, NRC, or DLL failure.

```python
key = unlock_security(1, 0x01, "C:/path/to/SeedKey.dll", "CommonDiagnostics")
print("unlocked, key =", key.hex())
```

---

### 6. CAN Fault & Error Injection (`src/control_api/faults.rs`)

Fault rules are applied to outbound frames from the CAN Interactive Generator (and to frames sent through the virtual bus) right before transmission. Only the outbound clone is mutated — the configured TX entries are never modified. The same rule store is shared with the **Fault Injector** popup in the GUI.

#### `GET /faults`
Returns the master arm state, telemetry counters and all configured rules.

```json
{
  "master_enabled": true,
  "active_count": 1,
  "total_injected": 42,
  "rules": [
    {
      "id": 1,
      "name": "CRC invert",
      "enabled": true,
      "channel": 1,
      "target_can_id": 801,
      "is_extended": false,
      "kind": { "type": "corrupt_crc", "byte_index": 7, "xor_mask": 255 },
      "duration": { "mode": "continuous" },
      "injected_count": 42
    }
  ]
}
```

#### `POST /faults`
Creates (and optionally arms) a fault rule.

```json
{
  "name": "CRC invert",
  "channel": 1,
  "target_can_id": "0x321",
  "is_extended": false,
  "kind": { "type": "corrupt_crc", "byte_index": 7, "xor_mask": 255 },
  "duration": { "mode": "shot_count", "remaining": 5, "total": 5 },
  "enabled": true
}
```

Supported `kind.type` values:

| `type` | Fields | Effect |
| :--- | :--- | :--- |
| `corrupt_crc` | `byte_index`, `xor_mask` | XOR the target byte (e.g. `255` = invert, `1` = single-bit flip). |
| `freeze_counter` | `byte_index`, `bit_mask` | Hold the masked nibble/byte at its value when armed (`15` = low nibble, `240` = high nibble, `255` = full byte). |
| `skip_counter` | `byte_index`, `bit_mask`, `step` | Add `+step` to the masked counter field. |
| `dlc_mismatch` | `forced_dlc` | Truncate/zero-pad the payload (Classic CAN ≤ 8, CAN FD ≤ 64). |
| `payload_xor_mask` | `offset`, `mask` (byte array) | XOR a custom mask starting at `offset`. |
| `drop_frame` | – | Suppress the frame completely (simulates node loss / timeout). |
| `dual_channel_bit_collision` | `disturb_channel` | Send the valid frame on the target channel and an inverted copy on `disturb_channel` to force a real Bit Error. Disarmed automatically when the disturb channel is not initialized in CAN mode. |

`duration.mode` is `continuous`, `shot_count` (`remaining`/`total`) or `timed_ms` (`duration_ms`). `target_can_id` accepts a decimal integer or a `0x`-prefixed hex string. `enabled` defaults to `true`; `duration` defaults to `continuous`.
- Response: `{ "rule": { ... }, "active_count": 1 }`

#### `POST /faults/clear`
Emergency stop + clear: disarms every armed rule, then removes all rules.
- Response: `{ "disarmed": 1, "cleared": 1 }`

---

## Example (`curl`)

```bash
TOKEN="my-secret-token"
BASE="http://127.0.0.1:8080"

# 1. Start virtual simulation
curl -s -X POST "$BASE/sim/start" -H "Authorization: Bearer $TOKEN"

# 2. Wait for 0x222 with payload [0xDE, 0xAD] (returns timestamp_ms or 0)
curl -s -X POST "$BASE/can/wait" \
  -H "Authorization: Bearer $TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"channel":1,"id":"0x222","data":[222,173],"timeout_ms":1000}'

# 3. Send an ISO-TP payload
curl -s -X POST "$BASE/isotp/send" \
  -H "Authorization: Bearer $TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"channel":1,"tx_id":"0x7E0","rx_id":"0x7E8","is_fd":false,"data":[34,241,144]}'
```
