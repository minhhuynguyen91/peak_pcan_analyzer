"""End-to-end example; run with `python -m unittest tests.test_smoke_control`."""

import os
from pathlib import Path
import subprocess
import time
import unittest
import urllib.error
import urllib.request

from tests.can_app_client import CanAppClient, CanAppError


ROOT = Path(__file__).resolve().parents[1]


class ControlApiSmokeTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.port = int(os.environ.get("CAN_APP_CONTROL_PORT", "9876"))
        cls.token = os.environ.get("CAN_APP_CONTROL_TOKEN", "smoke-test-local-token")
        binary = os.environ.get("CAN_APP_BINARY")
        if binary:
            command = [binary]
        else:
            command = ["cargo", "run", "--quiet", "--"]
        command.extend(
            [
                "--headless",
                "--control-port",
                str(cls.port),
                "--control-token",
                cls.token,
            ]
        )
        cls.process = subprocess.Popen(
            command,
            cwd=ROOT,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.STDOUT,
        )
        cls.client = CanAppClient(
            base_url=f"http://127.0.0.1:{cls.port}", token=cls.token
        )
        try:
            deadline = time.monotonic() + 60.0
            while time.monotonic() < deadline:
                if cls.process.poll() is not None:
                    raise RuntimeError(
                        f"Control app exited during startup with {cls.process.returncode}"
                    )
                try:
                    cls.client.wait_until_ready(timeout_s=0.5)
                    break
                except TimeoutError:
                    continue
            else:
                raise TimeoutError("Control app did not become ready within 60 seconds")
        except Exception:
            cls.process.terminate()
            try:
                cls.process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                cls.process.kill()
                cls.process.wait(timeout=5)
            raise

    @classmethod
    def tearDownClass(cls):
        if cls.process.poll() is None:
            cls.process.terminate()
            try:
                cls.process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                cls.process.kill()
                cls.process.wait(timeout=5)

    def test_virtual_simulation_script_and_frame_capture(self):
        client = self.client
        with self.assertRaises(CanAppError) as error:
            client.send_frame(1, 0x321, [0xCA, 0xFE])
        self.assertEqual(error.exception.status, 409)

        client.start_sim()
        try:
            client.clear_messages()
            with self.assertRaises(CanAppError) as error:
                client.send_frame(1, 0x20000000, [])
            self.assertEqual(error.exception.status, 400)

            client.run_inline_script(
                "@bus.on_message(0x321)\n"
                "def respond(message):\n"
                "    if message.byte(1) != 0xFE:\n"
                "        raise RuntimeError('unexpected payload')\n"
                "    raise RuntimeError('received expected frame')",
                name="smoke_handler.py",
            )
            deadline = time.monotonic() + 5.0
            script = None
            while time.monotonic() < deadline:
                status = client.get_status()
                script = next(
                    item
                    for item in status["scripts"]
                    if item["name"] == "smoke_handler.py"
                )
                if "Listening for CAN messages" in script["last_status"]:
                    break
                time.sleep(0.05)
            else:
                self.fail(f"Embedded script did not start listening: {script}")

            client.send_frame(1, 0x321, [0xCA, 0xFE])
            frame = client.wait_for_frame(
                0x321,
                timeout_s=5.0,
                channel=1,
                data=[0xCA, 0xFE],
                is_fd=False,
            )
            self.assertEqual(frame["direction"], "loopback")
            deadline = time.monotonic() + 5.0
            while time.monotonic() < deadline:
                status = client.get_status()
                script = next(
                    item
                    for item in status["scripts"]
                    if item["name"] == "smoke_handler.py"
                )
                if "received expected frame" in script["last_status"]:
                    break
                time.sleep(0.05)
            else:
                self.fail(f"Embedded script did not receive the frame: {script}")

            client.stop_script("smoke_handler.py")
            deadline = time.monotonic() + 5.0
            script = None
            while time.monotonic() < deadline:
                status = client.get_status()
                script = next(
                    item
                    for item in status["scripts"]
                    if item["name"] == "smoke_handler.py"
                )
                if not script["is_running"]:
                    break
                time.sleep(0.05)
            else:
                self.fail(f"Embedded script did not stop: {script}")

            client.run_inline_script(
                "send_can1(0x323, [0xBE, 0xEF])",
                name="smoke_inline.py",
            )
            client.wait_for_frame(
                0x323,
                timeout_s=5.0,
                channel=1,
                data=[0xBE, 0xEF],
                is_fd=False,
            )

            client.send_frame(2, 0x456, [0x12, 0x34, 0x56], is_fd=True)
            fd_frame = client.wait_for_frame(
                0x456,
                timeout_s=5.0,
                channel=2,
                data=[0x12, 0x34, 0x56],
                is_fd=True,
            )
            self.assertEqual(fd_frame["dlc"], 3)

            status = client.get_status()
            self.assertTrue(status["sim_running"])
            self.assertGreaterEqual(status["bus_stats"]["tx_frames"], 2)
        finally:
            client.stop_sim()

        self.assertFalse(client.get_status()["sim_running"])

    def test_invalid_script_reports_structured_error_without_crashing(self):
        client = self.client
        client.start_sim()
        try:
            # Syntax errors are caught by the pre-flight compile check, so the
            # run response already carries the structured failure.
            response = client.run_inline_script(
                "def broken(\n    pass\n",
                name="broken_syntax.py",
            )
            self.assertEqual(response["name"], "broken_syntax.py")
            self.assertFalse(response["is_running"])
            self.assertEqual(response["status"], "failed")
            error = response["error"]
            self.assertIsNotNone(error)
            self.assertEqual(error["kind"], "SyntaxError")
            self.assertEqual(error["exc_type"], "SyntaxError")
            self.assertTrue(error["message"])
            self.assertIsNotNone(error["line"])
            self.assertIn("SyntaxError", error["traceback"])

            status = client.get_status()
            script = next(
                item
                for item in status["scripts"]
                if item["name"] == "broken_syntax.py"
            )
            self.assertTrue(script["script_id"].startswith("tab_"))
            self.assertEqual(script["status"], "failed")
            self.assertEqual(script["error"]["kind"], "SyntaxError")

            # Runtime exceptions surface the same way once the script runs.
            client.run_inline_script("x = 1 / 0\n", name="runtime_error.py")
            deadline = time.monotonic() + 5.0
            runtime_script = None
            while time.monotonic() < deadline:
                status = client.get_status()
                runtime_script = next(
                    item
                    for item in status["scripts"]
                    if item["name"] == "runtime_error.py"
                )
                if runtime_script["status"] == "failed":
                    break
                time.sleep(0.05)
            else:
                self.fail(f"Runtime error was not reported: {runtime_script}")

            runtime_error = runtime_script["error"]
            self.assertEqual(runtime_error["kind"], "RuntimeError")
            self.assertEqual(runtime_error["exc_type"], "ZeroDivisionError")
            self.assertEqual(runtime_error["line"], 1)
            self.assertIn("ZeroDivisionError", runtime_error["traceback"])

            # The process is still healthy and can run valid scripts.
            self.assertTrue(client._request("GET", "/health")["ok"])
            client.run_inline_script("send_can1(0x324, [0x01])", name="after_error.py")
            client.wait_for_frame(0x324, timeout_s=5.0, channel=1, data=[0x01])
        finally:
            client.stop_sim()

    def test_health_is_fast_and_requires_bearer_token(self):
        started = time.monotonic()
        health = self.client._request("GET", "/health")
        self.assertTrue(health["ok"])
        self.assertLess(time.monotonic() - started, 0.5)

        request = urllib.request.Request(
            f"http://127.0.0.1:{self.port}/health"
        )
        with self.assertRaises(urllib.error.HTTPError) as error:
            urllib.request.urlopen(request, timeout=1.0)
        self.assertEqual(error.exception.code, 401)
        error.exception.close()


    def test_uds_run_sequence_report_and_export(self):
        client = self.client
        client.timeout = 30.0
        client.start_sim()
        try:
            client.clear_messages()
            client.run_inline_script(
                "def generate_key(seed, level, variant=''):\n"
                "    return bytes([b ^ 0x5A for b in seed])\n",
                name="uds_e2e_provider.py",
            )
            deadline = time.monotonic() + 5.0
            while time.monotonic() < deadline:
                status = client.get_status()
                script = next(
                    item
                    for item in status["scripts"]
                    if item["name"] == "uds_e2e_provider.py"
                )
                if script["is_running"]:
                    break
                time.sleep(0.05)
            else:
                self.fail("UDS provider script did not start")

            request = {
                "channel": 1,
                "req_id": 0x7E0,
                "resp_id": 0x7E8,
                "func_req_id": 0x7DF,
                "is_extended": False,
                "is_fd": False,
                "addressing": "physical",
                "st_min_ms": 0,
                "block_size": 8,
                "pad_frames": True,
                "filler_byte": 0,
                "brs": False,
                "security_level": 1,
                "ecu_variant": "CommonDiagnostics",
                "ecu": {
                    "channel": 1,
                    "request_id": 0x7E0,
                    "response_id": 0x7E8,
                    "is_extended": False,
                    "is_fd": False,
                    "brs": False,
                    "st_min_ms": 0,
                    "block_size": 8,
                    "security": {"seed_hex": "AA BB", "xor_mask": 0x5A},
                    "rules": [
                        {"request_hex": "10 03", "response_hex": "50 03"},
                        {"request_hex": "3E 00", "response_hex": "7E 00"},
                        {"request_hex": "3E 80", "response_hex": "7E 80"},
                        {
                            "request_hex": "22 F1 90",
                            "response_hex": "62 F1 90 01 02 03 04 05 06 07 08 09",
                        },
                        {"request_hex": "2E F1 90 AA", "response_hex": "6E F1 90"},
                        {"request_hex": "31 01 01 01", "response_hex": "71 01 01"},
                        {"request_hex": "22 F1 91", "response_hex": "7F 22 7F"},
                        {
                            "request_hex": "31 01 FF 00",
                            "response_hex": "7F 31 7F",
                            "pending_response_hex": "7F 31 78",
                            "delay_ms": 300,
                        },
                    ],
                },
                "steps": [
                    {"payload_hex": "10 03"},
                    {"payload_hex": "3E 00"},
                    {"payload_hex": "22 F1 90"},
                    {"payload_hex": "2E F1 90 AA"},
                    {"payload_hex": "31 01 01 01"},
                    {
                        "payload_hex": "22 F1 91",
                        "expected_positive": False,
                        "expected_nrc": 0x7F,
                    },
                    {"payload_hex": "27 01"},
                    {
                        "payload_hex": "31 01 FF 00",
                        "expected_positive": False,
                        "expected_nrc": 0x7F,
                    },
                ],
            }
            result = client._request("POST", "/uds/run_sequence", request)
            self.assertTrue(result["ok"], result)
            self.assertEqual(result["passed"], 8)
            self.assertEqual(result["failed"], 0)
            self.assertEqual(
                [item["status"] for item in result["results"]],
                ["Pass"] * 8,
            )

            report = client.post_text("/uds/report", request)
            self.assertIn("<!DOCTYPE html>", report)
            self.assertIn("PASS", report)
            self.assertIn("SecurityAccess", report)

            import tempfile
            from pathlib import Path

            with tempfile.TemporaryDirectory() as directory:
                csv_path = Path(directory) / "trace.csv"
                asc_path = Path(directory) / "trace.asc"
                csv_result = client._request(
                    "POST", "/trace/export", {"format": "csv", "path": str(csv_path)}
                )
                asc_result = client._request(
                    "POST", "/trace/export", {"format": "asc", "path": str(asc_path)}
                )
                self.assertGreater(csv_result["count"], 0)
                self.assertGreater(asc_result["count"], 0)
                self.assertTrue(csv_path.exists())
                self.assertTrue(asc_path.exists())
                csv_text = csv_path.read_text()
                asc_text = asc_path.read_text()
                self.assertIn("Time_s,Protocol,Channel,Direction", csv_text)
                self.assertIn("0x7E0", csv_text)
                self.assertIn("date ", asc_text)
                self.assertIn("7e0", asc_text.lower())
        finally:
            client.stop_sim()


if __name__ == "__main__":
    unittest.main()
