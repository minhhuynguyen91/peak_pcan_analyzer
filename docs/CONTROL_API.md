# Local Control API

The Control API provides a loopback-only HTTP/JSON interface for automated
testing. Its CAN backend is an isolated software simulation: API-originated and
embedded-script transmissions are recorded as `loopback` frames and delivered
to embedded `bus.on_message` handlers. They are never forwarded to the
application's physical CAN worker or hardware adapter.

## Quickstart

Start a headless virtual simulation control server:

```sh
cargo run --release -- --headless --control-port 9876
```

If `--control-token` is omitted, the app generates a cryptographically random
per-session bearer token and prints it to stdout. Provide a token explicitly
when the launcher needs to capture it deterministically:

```sh
cargo run --release -- --headless \
  --control-port 9876 \
  --control-token local-test-token
```

The server binds only to `127.0.0.1`. Every endpoint, including `/health`,
requires `Authorization: Bearer <TOKEN>`. With `--control-port` but without
`--headless`, the desktop UI also opens; API traffic still uses the separate
virtual backend. Without `--control-port`, the API is disabled.

`--headless` requires `--control-port`. `--control-token` is invalid without a
control port.

## Authentication and common responses

Use the token printed during startup, or the value passed with
`--control-token`:

```sh
export CAN_APP_TOKEN=local-test-token
export CAN_APP_URL=http://127.0.0.1:9876
```

Successful requests return JSON. Errors have the form:

```json
{"error":"description"}
```

All endpoints return `401 Unauthorized` when the bearer token is missing or
incorrect. Malformed JSON is rejected by Axum with `422 Unprocessable Entity`.

## Endpoint reference

| Method | URL | Query parameters | Request JSON | Success JSON | Status codes |
|---|---|---|---|---|---|
| `GET` | `/health` | — | — | `{"ok":true,"version":"0.1.0"}` | 200, 401 |
| `GET` | `/status` | — | — | `{"sim_running":bool,"bus_stats":{"sim_running":bool,"tx_frames":int,"rx_frames":int,"frames_captured":int},"scripts":[{"name":string,"path":string|null,"is_running":bool,"last_status":string}]}` | 200, 401, 500 |
| `POST` | `/sim/start` | — | — | `{"sim_running":true,"stopped_scripts":0}` | 200, 401, 500 |
| `POST` | `/sim/stop` | — | — | `{"sim_running":false,"stopped_scripts":int}` | 200, 401, 500 |
| `POST` | `/scripts/run` | — | `{"name":string,"code"?:string,"path"?:string}` | `{"name":string,"path":string,"is_running":bool,"last_status":string}` | 200, 400, 401, 409, 500 |
| `POST` | `/scripts/stop` | — | `{"name":string}` (`"*"` stops all) | `{"stopped":[string,...]}` | 200, 401, 404, 500 |
| `POST` | `/can/send` | — | `{"channel":1|2,"id":int,"is_fd":bool,"data":[0..255,...]}` | `{"accepted":true}` | 200, 400, 401, 409, 500 |
| `GET` | `/can/messages` | `limit` optional (default 100, max 10000); `id` optional (decimal or `0x` hex); `channel` optional (1 or 2) | — | `{"messages":[frame,...],"count":int}` | 200, 400, 401, 500 |
| `DELETE` | `/can/messages` | — | — | `{"cleared":int}` | 200, 401, 500 |

A captured `frame` is:

```json
{
  "timestamp_ms": 14,
  "channel": 1,
  "id": 801,
  "is_fd": false,
  "dlc": 2,
  "data": [202, 254],
  "direction": "loopback"
}
```

`timestamp_ms` is relative to the most recent simulation start. The `direction`
field is always `"loopback"`; this API does not observe or transmit physical
bus traffic. The capture buffer holds at most 10,000 frames, dropping the
oldest when full. `count` is the number of frames matching the filters before
the requested `limit` is applied.

### `GET /health`

Readiness endpoint; it still requires the bearer token.

```sh
curl -H "Authorization: Bearer $CAN_APP_TOKEN" "$CAN_APP_URL/health"
```

### `GET /status`

Returns virtual simulation counters and script status.

```sh
curl -H "Authorization: Bearer $CAN_APP_TOKEN" "$CAN_APP_URL/status"
```

### `POST /sim/start` and `POST /sim/stop`

Start is idempotent. Stopping also requests cancellation of all active scripts.

```sh
curl -X POST -H "Authorization: Bearer $CAN_APP_TOKEN" "$CAN_APP_URL/sim/start"
curl -X POST -H "Authorization: Bearer $CAN_APP_TOKEN" "$CAN_APP_URL/sim/stop"
```

### `POST /scripts/run`

The `code` field runs inline code. If `code` is omitted, the app reads the
script from `path`, or from a file named by `name` when `path` is omitted.
Repeated requests with the same resolved path reload that script entry. A
script that is already running cannot be reloaded.

```sh
curl -X POST "$CAN_APP_URL/scripts/run" \
  -H "Authorization: Bearer $CAN_APP_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"name":"example.py","code":"send_can1(0x321, [0xCA, 0xFE])"}'
```

### `POST /scripts/stop`

```sh
curl -X POST "$CAN_APP_URL/scripts/stop" \
  -H "Authorization: Bearer $CAN_APP_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"name":"example.py"}'
```

Pass `"name":"*"` to request cancellation of every active script.

### `POST /can/send`

Channel must be 1 or 2. Standard/extended format is inferred from the ID
(`id > 0x7FF` is extended). IDs must fit in 29 bits. Classic CAN payloads are
limited to 8 bytes; CAN FD payloads to 64 bytes.

```sh
curl -X POST "$CAN_APP_URL/can/send" \
  -H "Authorization: Bearer $CAN_APP_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"channel":1,"id":801,"is_fd":false,"data":[202,254]}'
```

This submits a frame only to the software loopback backend. The captured
loopback frame is also dispatched to registered embedded `bus.on_message`
handlers.

### `GET /can/messages` and `DELETE /can/messages`

Use `id` in decimal or prefixed hexadecimal form. Filtering and limiting example:

```sh
curl -G "$CAN_APP_URL/can/messages" \
  -H "Authorization: Bearer $CAN_APP_TOKEN" \
  --data-urlencode 'limit=100' \
  --data-urlencode 'id=0x321' \
  --data-urlencode 'channel=1'
```

Clear captured frames before a test case:

```sh
curl -X DELETE -H "Authorization: Bearer $CAN_APP_TOKEN" \
  "$CAN_APP_URL/can/messages"
```

## Python client

`tests/can_app_client.py` uses only Python's standard library:

```python
from tests.can_app_client import CanAppClient

client = CanAppClient(token="local-test-token")
client.wait_until_ready()
client.start_sim()
client.clear_messages()
print(client.get_status())
client.run_inline_script("send_can1(0x321, [0xCA, 0xFE])")
frame = client.wait_for_frame(
    0x321, timeout_s=5, channel=1, data=[0xCA, 0xFE]
)
assert frame["direction"] == "loopback"
client.send_frame(2, 0x456, [0x12, 0x34], is_fd=True)
assert client.wait_for_frame(0x456, channel=2, is_fd=True)["data"] == [0x12, 0x34]
print(client.get_messages(limit=100, can_id=0x456, channel=2))
client.stop_script("*")
client.stop_sim()
```

The client methods map to all routes: `wait_until_ready()` → `/health`,
`get_status()` → `/status`, `start_sim()`/`stop_sim()` → `/sim/start` and
`/sim/stop`, `run_script()`/`run_inline_script()` → `/scripts/run`,
`stop_script()` → `/scripts/stop`, `send_frame()` → `/can/send`,
`get_messages()`/`wait_for_frame()` → `/can/messages`, and
`clear_messages()` → `DELETE /can/messages`. To run a file instead of inline
code, use `client.run_script(name="listener.py", path="/path/to/listener.py")`;
`stop_script("listener.py")` requests its cancellation.

Run the end-to-end example with:

```sh
python -m unittest tests.test_smoke_control
```

The example starts the app with `--headless --control-port 9876`, starts the
virtual simulation, executes an inline script, sends a CAN FD frame, asserts
both captured loopback frames, and stops the simulation. Set
`CAN_APP_BINARY` to an already-built executable to skip `cargo run`, or set
`CAN_APP_CONTROL_PORT` and `CAN_APP_CONTROL_TOKEN` to override its defaults.

## Error handling and thread safety

- `400 Bad Request`: invalid channel, CAN ID, data length, query value, empty
  script name, or unreadable script path.
- `401 Unauthorized`: absent or invalid bearer token.
- `404 Not Found`: no running script matched `/scripts/stop`'s name.
- `409 Conflict`: script execution or frame transmission was requested while
  the virtual simulation is stopped, or a matching script is already running.
- `422 Unprocessable Entity`: request JSON cannot be deserialized.
- `500 Internal Server Error`: internal lock or virtual backend failure.

The simulation starts stopped. Start it before `POST /scripts/run` or
`POST /can/send`; requests while stopped return `409`. Script start/stop and
simulation control synchronize access to the shared `ScriptController` with a
mutex. The virtual backend's command channel is separate from the desktop
hardware worker channel. Script transmissions, direct API sends, and
`bus.on_message` callbacks therefore remain inside the software-only
simulation.

The API binds to IPv4 loopback only and requires a per-session bearer token.
Keep the token private; any local process that obtains it can control the
virtual test session.
