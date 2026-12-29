"""Stdlib-only client for the loopback HTTP+JSON Control API."""

import json
import urllib.error
import urllib.parse
import urllib.request


class ControlApiError(RuntimeError):
    """A non-success response from the Control API."""

    def __init__(self, status, message):
        super().__init__("Control API returned HTTP {}: {}".format(status, message))
        self.status = status
        self.message = message


class ControlClient:
    def __init__(self, base_url="http://127.0.0.1:8080", token="", timeout=5.0):
        self.base_url = base_url.rstrip("/")
        self.token = token
        self.timeout = timeout

    def _request(self, method, path, payload=None, query=None, timeout=None):
        url = self.base_url + path
        if query:
            url += "?" + urllib.parse.urlencode(query)
        body = None if payload is None else json.dumps(payload).encode("utf-8")
        headers = {"Authorization": "Bearer " + self.token}
        if body is not None:
            headers["Content-Type"] = "application/json"
        request = urllib.request.Request(url, data=body, headers=headers, method=method)
        try:
            with urllib.request.urlopen(request, timeout=timeout or self.timeout) as response:
                raw = response.read()
                return json.loads(raw.decode("utf-8")) if raw else None
        except urllib.error.HTTPError as error:
            raw = error.read().decode("utf-8", errors="replace")
            error.close()
            try:
                message = json.loads(raw).get("error", raw)
            except (json.JSONDecodeError, AttributeError):
                message = raw
            raise ControlApiError(error.code, message) from error

    def health(self):
        return self._request("GET", "/health")

    def status(self):
        return self._request("GET", "/status")

    def start_sim(self):
        return self._request("POST", "/sim/start")

    def stop_sim(self):
        return self._request("POST", "/sim/stop")

    def run_script(self, name, path=None, code=None):
        payload = {"name": name}
        if path is not None:
            payload["path"] = path
        if code is not None:
            payload["code"] = code
        return self._request("POST", "/scripts/run", payload)

    def stop_script(self, name="*"):
        return self._request("POST", "/scripts/stop", {"name": name})

    def send_can(self, channel, can_id, data, is_fd=False):
        return self._request(
            "POST",
            "/can/send",
            {"channel": channel, "id": can_id, "is_fd": is_fd, "data": list(data)},
        )

    def messages(self, limit=100, can_id=None, channel=None):
        query = {"limit": limit}
        if can_id is not None:
            query["id"] = hex(can_id) if isinstance(can_id, int) else can_id
        if channel is not None:
            query["channel"] = channel
        return self._request("GET", "/can/messages", query=query)

    def clear_messages(self):
        return self._request("DELETE", "/can/messages")

    def wait_for_can(
        self, can_id, timeout_ms=1000, channel=None, data=None, is_fd=False
    ):
        payload = {"id": hex(can_id), "timeout_ms": timeout_ms, "is_fd": is_fd}
        if channel is not None:
            payload["channel"] = channel
        if data is not None:
            payload["data"] = list(data)
        return self._request(
            "POST",
            "/can/wait",
            payload,
            timeout=max(self.timeout, timeout_ms / 1000.0 + 1.0),
        )

    def send_isotp(self, channel, tx_id, rx_id, data, is_fd=False):
        return self._request(
            "POST",
            "/isotp/send",
            {
                "channel": channel,
                "tx_id": hex(tx_id),
                "rx_id": hex(rx_id),
                "is_fd": is_fd,
                "data": list(data),
            },
        )

    def receive_isotp(self, channel, tx_id, rx_id, timeout_ms=1000, is_fd=False):
        return self._request(
            "POST",
            "/isotp/receive",
            {
                "channel": channel,
                "tx_id": hex(tx_id),
                "rx_id": hex(rx_id),
                "is_fd": is_fd,
                "timeout_ms": timeout_ms,
            },
            timeout=max(self.timeout, timeout_ms / 1000.0 + 1.0),
        )

    def request_isotp(
        self, channel, tx_id, rx_id, data, timeout_ms=1500, is_fd=False
    ):
        return self._request(
            "POST",
            "/isotp/request",
            {
                "channel": channel,
                "tx_id": hex(tx_id),
                "rx_id": hex(rx_id),
                "is_fd": is_fd,
                "data": list(data),
                "timeout_ms": timeout_ms,
            },
            timeout=max(self.timeout, timeout_ms / 1000.0 + 1.0),
        )
