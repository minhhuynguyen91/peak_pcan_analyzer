"""Small UDS constants and response helpers for embedded scripts."""

SID_DIAGNOSTIC_SESSION_CONTROL = 0x10
SID_ECU_RESET = 0x11
SID_READ_DATA_BY_IDENTIFIER = 0x22
SID_SECURITY_ACCESS = 0x27
SID_TESTER_PRESENT = 0x3E

NRC = {
    "general_reject": 0x10,
    "service_not_supported": 0x11,
    "sub_function_not_supported": 0x12,
    "incorrect_message_length_or_invalid_format": 0x13,
    "conditions_not_correct": 0x22,
    "request_sequence_error": 0x24,
    "request_out_of_range": 0x31,
    "security_access_denied": 0x33,
    "invalid_key": 0x35,
    "exceeded_number_of_attempts": 0x36,
    "required_time_delay_not_expired": 0x37,
    "response_pending": 0x78,
}


def negative_response(service_id, nrc):
    """Build a UDS negative-response PDU as a list of bytes."""
    return [0x7F, service_id & 0xFF, nrc & 0xFF]


def positive_response(service_id):
    """Return the positive-response service ID."""
    return (service_id + 0x40) & 0xFF
