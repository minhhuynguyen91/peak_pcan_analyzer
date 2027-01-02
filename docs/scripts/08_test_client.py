"""Test-client example: send one UDS VIN request to the virtual ECU."""

response = request_isotp1(
    0x7E0,
    0x7E8,
    [0x22, 0xF1, 0x90],
    1000,
)
print("VIN response:", response)
