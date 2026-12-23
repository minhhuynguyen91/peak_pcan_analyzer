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


if __name__ == "__main__":
    unittest.main()
