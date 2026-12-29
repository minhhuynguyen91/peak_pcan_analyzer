"""ISO-TP send/request examples for both channels and CAN/CAN FD."""

request = [0x22, 0xF1, 0x90]

send_isotp1(0x7E0, 0x7E8, request)
send_isotp2(0x7E0, 0x7E8, request)
send_isotp_fd1(0x7E0, 0x7E8, request)
send_isotp_fd2(0x7E0, 0x7E8, request)


def try_request(label, request_fn):
    try:
        response = request_fn(0x7E0, 0x7E8, request, timeout_ms=300)
        print(label, "response:", response)
    except Exception as error:
        print(label, "no ECU response:", error)


try_request("request_isotp1", request_isotp1)
try_request("request_isotp2", request_isotp2)
try_request("request_isotp_fd1", request_isotp_fd1)
try_request("request_isotp_fd2", request_isotp_fd2)
