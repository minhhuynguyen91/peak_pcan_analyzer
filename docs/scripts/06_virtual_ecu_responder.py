"""Software-only ECU: VIN, TesterPresent, and UDS SecurityAccess examples."""

from security_helpers import generate_key
from uds_helpers import (
    NRC,
    SID_READ_DATA_BY_IDENTIFIER,
    SID_SECURITY_ACCESS,
    SID_TESTER_PRESENT,
    negative_response,
    positive_response,
)


REQUEST_ID = 0x7E0
RESPONSE_ID = 0x7E8
VIN = "1HGBH41JXMN109186"
SEED = [0x12, 0x34, 0x56, 0x78]
pending_messages = []
pending_response = []
next_sequence = 1


@bus.on_message(REQUEST_ID, channel=1)
def queue_request(msg):
    # Callbacks only copy incoming data. All transmissions happen in main_loop.
    pending_messages.append(list(msg.data))


def send_payload(payload):
    global pending_response, next_sequence
    if len(payload) <= 7:
        send_can1(RESPONSE_ID, [len(payload)] + payload)
        return

    send_can1(
        RESPONSE_ID,
        [0x10 | ((len(payload) >> 8) & 0x0F), len(payload) & 0xFF] + payload[:6],
    )
    pending_response = payload[6:]
    next_sequence = 1


def handle_uds_request(payload):
    if not payload:
        return

    if payload[0] == SID_READ_DATA_BY_IDENTIFIER:
        if payload[1:] == [0xF1, 0x90]:
            send_payload([positive_response(SID_READ_DATA_BY_IDENTIFIER), 0xF1, 0x90] + list(VIN.encode("ascii")))
        else:
            send_payload(negative_response(SID_READ_DATA_BY_IDENTIFIER, NRC["request_out_of_range"]))
        return

    if payload[0] == SID_TESTER_PRESENT:
        send_payload([positive_response(SID_TESTER_PRESENT)] + payload[1:2])
        return

    if payload[0] == SID_SECURITY_ACCESS and len(payload) >= 2:
        level = payload[1]
        if level == 0x01:
            send_payload([positive_response(SID_SECURITY_ACCESS), level] + SEED)
            return
        if level == 0x02:
            expected_key = generate_key(bytes(SEED), 0x01, "")
            if bytes(payload[2:]) == expected_key:
                send_payload([positive_response(SID_SECURITY_ACCESS), level])
            else:
                send_payload(negative_response(SID_SECURITY_ACCESS, NRC["invalid_key"]))
            return

    service_id = payload[0]
    send_payload(negative_response(service_id, NRC["service_not_supported"]))


def main_loop():
    global next_sequence
    while pending_messages:
        frame = pending_messages.pop(0)
        if not frame:
            continue

        pci_type = frame[0] >> 4
        if pci_type == 0:
            length = frame[0] & 0x0F
            handle_uds_request(frame[1:1 + length])
        elif pci_type == 3 and pending_response:
            while pending_response:
                chunk = pending_response[:7]
                del pending_response[:7]
                send_can1(RESPONSE_ID, [0x20 | (next_sequence & 0x0F)] + chunk)
                next_sequence = (next_sequence + 1) & 0x0F
