"""Zero-dependency client for the application's loopback control API."""

import json
import time
import urllib.error
import urllib.parse
import urllib.request


class CanAppError(RuntimeError):
    """Raised when the control API returns a non-success status."""

    def __init__(self, status, message):
        super().__init__(f"Control API returned HTTP {status}: {message}")
        self.status = status
        self.message = message


class CanAppClient:
    def __init__(self, base_url="http://127.0.0.1:9876", token="", timeout=2.0):
        self.base_url = base_url.rstrip("/")
        self.token = token
        self.timeout = timeout

    def _request(self, method, path, payload=None, query=None, timeout=None):
        url = f"{self.base_url}{path}"
        if query:
            url = f"{url}?{urllib.parse.urlencode(query)}"
        body = None if payload is None else json.dumps(payload).encode("utf-8")
        headers = {"Authorization": f"Bearer {self.token}"}
        if body is not None:
            headers["Content-Type"] = "application/json"
        request = urllib.request.Request(
            url, data=body, headers=headers, method=method
        )
        try:
            with urllib.request.urlopen(request, timeout=timeout or self.timeout) as response:
                raw = response.read()
                return json.loads(raw.decode("utf-8")) if raw else None
        except urllib.error.HTTPError as error:
            raw = error.read()
            error.close()
            try:
                message = json.loads(raw.decode("utf-8")).get("error", raw.decode("utf-8"))
            except (UnicodeDecodeError, json.JSONDecodeError, AttributeError):
                message = raw.decode("utf-8", errors="replace")
            raise CanAppError(error.code, message) from error

    def post_text(self, path, payload):
        body = json.dumps(payload).encode("utf-8")
        request = urllib.request.Request(
            f"{self.base_url}{path}",
            data=body,
            headers={
                "Authorization": f"Bearer {self.token}",
                "Content-Type": "application/json",
            },
            method="POST",
        )
        with urllib.request.urlopen(request, timeout=self.timeout) as response:
            return response.read().decode("utf-8")

    def wait_until_ready(self, timeout_s=10.0, poll_interval_s=0.1):
        deadline = time.monotonic() + timeout_s
        last_error = None
        while time.monotonic() < deadline:
            try:
                response = self._request("GET", "/health", timeout=0.5)
                if response and response.get("ok") is True:
                    return response
            except (OSError, CanAppError) as error:
                last_error = error
            time.sleep(poll_interval_s)
        raise TimeoutError(f"Control API was not ready within {timeout_s}s: {last_error}")

    def get_status(self):
        return self._request("GET", "/status")

    def start_sim(self):
        return self._request("POST", "/sim/start")

    def stop_sim(self):
        return self._request("POST", "/sim/stop")

    def run_script(self, name, code=None, path=None):
        payload = {"name": name}
        if code is not None:
            payload["code"] = code
        if path is not None:
            payload["path"] = path
        return self._request("POST", "/scripts/run", payload)

    def run_inline_script(self, code, name="inline_script.py"):
        return self.run_script(name=name, code=code)

    def stop_script(self, name="*"):
        return self._request("POST", "/scripts/stop", {"name": name})

    def send_frame(self, channel, id, data, is_fd=False):
        return self._request(
            "POST",
            "/can/send",
            {
                "channel": channel,
                "id": id,
                "is_fd": is_fd,
                "data": list(data),
            },
        )

    def get_messages(self, limit=100, can_id=None, channel=None):
        query = {"limit": limit}
        if can_id is not None:
            query["id"] = hex(can_id) if isinstance(can_id, int) else can_id
        if channel is not None:
            query["channel"] = channel
        return self._request("GET", "/can/messages", query=query)

    def clear_messages(self):
        return self._request("DELETE", "/can/messages")

    def wait_for_frame(
        self,
        id,
        timeout_s=5.0,
        channel=None,
        data=None,
        is_fd=None,
        poll_interval_s=0.05,
    ):
        deadline = time.monotonic() + timeout_s
        expected_data = None if data is None else list(data)
        while time.monotonic() < deadline:
            result = self.get_messages(limit=1000, can_id=id, channel=channel)
            for frame in reversed(result["messages"]):
                if expected_data is not None and frame["data"] != expected_data:
                    continue
                if is_fd is not None and frame["is_fd"] != is_fd:
                    continue
                return frame
            time.sleep(poll_interval_s)
        raise TimeoutError(
            f"No matching loopback frame id=0x{id:X} observed within {timeout_s}s"
        )
