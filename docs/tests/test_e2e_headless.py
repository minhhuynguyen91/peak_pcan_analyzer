#!/usr/bin/env python3
"""Headless end-to-end tests for the virtual CAN Control API.

Run from the repository root with: python docs/tests/test_e2e_headless.py
"""

import hashlib
import os
from pathlib import Path
import subprocess
import sys
import threading
import time
import unittest

from control_client import ControlApiError, ControlClient


ROOT = Path(__file__).resolve().parents[2]
RESPONDER = ROOT / "docs" / "scripts" / "06_virtual_ecu_responder.py"


class HeadlessControlApiTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.port = int(os.environ.get("CAN_APP_CONTROL_PORT", "9876"))
        cls.token = os.environ.get("CAN_APP_CONTROL_TOKEN", "docs-e2e-local-token")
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
        cls.client = ControlClient(
            "http://127.0.0.1:{}".format(cls.port), cls.token, timeout=5.0
        )
        deadline = time.monotonic() + 90.0
        last_error = None
        while time.monotonic() < deadline:
            if cls.process.poll() is not None:
                raise RuntimeError(
                    "Control API process exited with {}".format(cls.process.returncode)
                )
            try:
                if cls.client.health().get("ok") is True:
                    return
            except (OSError, ControlApiError) as error:
                last_error = error
            time.sleep(0.1)

        cls._terminate_process()
        raise TimeoutError("Control API did not start: {}".format(last_error))

    @classmethod
    def _terminate_process(cls):
        if getattr(cls, "process", None) is None or cls.process.poll() is not None:
            return
        cls.process.terminate()
        try:
            cls.process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            cls.process.kill()
            cls.process.wait(timeout=5)

    @classmethod
    def tearDownClass(cls):
        try:
            try:
                cls.client.stop_script("*")
            finally:
                cls.client.stop_sim()
        finally:
            cls._terminate_process()

    def wait_for_script(self, name, running, timeout_s=5.0):
        deadline = time.monotonic() + timeout_s
        while time.monotonic() < deadline:
            scripts = self.client.status().get("scripts", [])
            script = next((item for item in scripts if item["name"] == name), None)
            if script is not None and script["is_running"] is running:
                return script
            time.sleep(0.05)
        self.fail("Script {!r} did not reach running={!r}".format(name, running))

    def wait_for_script_success(self, name, timeout_s=5.0):
        deadline = time.monotonic() + timeout_s
        while time.monotonic() < deadline:
            scripts = self.client.status().get("scripts", [])
            script = next((item for item in scripts if item["name"] == name), None)
            if (
                script is not None
                and not script["is_running"]
                and script["last_status"] == "Finished successfully"
            ):
                return script
            if script is not None and script["last_status"].startswith("Python Error:"):
                self.fail("Script {!r} failed: {}".format(name, script["last_status"]))
            time.sleep(0.05)
        self.fail("Script {!r} did not finish successfully".format(name))

    def test_virtual_can_isotp_wait_and_security_access(self):
        client = self.client
        self.assertTrue(client.health()["ok"])
        client.start_sim()
        try:
            self.assertTrue(client.status()["sim_running"])
            client.clear_messages()
            client.run_script(
                "04_crypto_and_crc.py",
                path=str(ROOT / "docs" / "scripts" / "04_crypto_and_crc.py"),
            )
            self.wait_for_script_success("04_crypto_and_crc.py")
            client.run_script("06_virtual_ecu_responder.py", path=str(RESPONDER))
            self.wait_for_script("06_virtual_ecu_responder.py", True)

            classic = [0xCA, 0xFE, 0x01]
            wait_result = {}

            def wait_for_classic():
                wait_result["response"] = client.wait_for_can(
                    0x321, timeout_ms=2500, channel=1, data=classic
                )

            waiter = threading.Thread(target=wait_for_classic)
            waiter.start()
            time.sleep(0.1)
            client.send_can(1, 0x321, classic)
            waiter.join(timeout=4.0)
            self.assertFalse(waiter.is_alive(), "raw CAN wait did not return")
            self.assertTrue(wait_result["response"]["found"])
            self.assertGreater(wait_result["response"]["timestamp_ms"], 0)

            extended_fd = [1, 2, 3, 4, 5, 6, 7, 8, 9]
            client.send_can(2, 0x18DA10F1, extended_fd, is_fd=True)
            frame = self.wait_for_frame(0x18DA10F1, channel=2)
            self.assertTrue(frame["is_fd"])
            self.assertEqual(frame["data"], extended_fd)

            received = {}
            receive_thread = threading.Thread(
                target=lambda: received.setdefault(
                    "response",
                    client.receive_isotp(
                        1, 0x7E0, 0x7E8, timeout_ms=3000
                    ),
                )
            )
            receive_thread.start()
            time.sleep(0.1)
            sent = client.send_isotp(1, 0x7E0, 0x7E8, [0x3E, 0x00])
            self.assertTrue(sent["accepted"])
            receive_thread.join(timeout=5.0)
            self.assertFalse(receive_thread.is_alive(), "ISO-TP receive did not return")
            self.assertTrue(
                received["response"]["received"],
                "ISO-TP receive timed out; script status={!r}, messages={!r}".format(
                    client.status().get("scripts"),
                    client.messages(limit=100),
                ),
            )
            self.assertEqual(received["response"]["data"], [0x7E, 0x00])

            vin_response = client.request_isotp(
                1, 0x7E0, 0x7E8, [0x22, 0xF1, 0x90], timeout_ms=4000
            )
            self.assertTrue(vin_response["ok"])
            expected_vin = [0x62, 0xF1, 0x90] + list(b"1HGBH41JXMN109186")
            self.assertEqual(vin_response["data"], expected_vin)

            seed_response = client.request_isotp(
                1, 0x7E0, 0x7E8, [0x27, 0x01], timeout_ms=2000
            )
            seed = seed_response["data"]
            self.assertEqual(seed[:2], [0x67, 0x01])
            seed_bytes = bytes(seed[2:])
            key = hashlib.sha256(seed_bytes + bytes([0x01])).digest()[:len(seed_bytes)]
            unlock_response = client.request_isotp(
                1,
                0x7E0,
                0x7E8,
                [0x27, 0x02] + list(key),
                timeout_ms=2000,
            )
            self.assertEqual(unlock_response["data"], [0x67, 0x02])

            messages = client.messages(limit=1000)["messages"]
            self.assertTrue(any(item["id"] == 0x321 for item in messages))
            self.assertTrue(
                any(item["id"] == 0x18DA10F1 and item["is_fd"] for item in messages)
            )
            self.assertGreater(client.clear_messages()["cleared"], 0)

            client.stop_script("06_virtual_ecu_responder.py")
            self.wait_for_script("06_virtual_ecu_responder.py", False)
        finally:
            client.stop_script("*")
            client.stop_sim()
        self.assertFalse(client.status()["sim_running"])

    def wait_for_frame(self, can_id, channel, timeout_s=3.0):
        deadline = time.monotonic() + timeout_s
        while time.monotonic() < deadline:
            messages = self.client.messages(
                limit=1000, can_id=can_id, channel=channel
            )["messages"]
            if messages:
                return messages[-1]
            time.sleep(0.05)
        self.fail("No frame captured for ID 0x{:X}".format(can_id))


if __name__ == "__main__":
    unittest.main()
