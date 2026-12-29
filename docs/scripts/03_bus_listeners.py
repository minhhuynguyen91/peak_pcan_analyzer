"""Queue listener data, then inspect it from the script's main loop."""

pending_messages = []


@bus.on_message(0x321, channel=1)
def handle_channel_1(msg):
    value = msg.byte(0) if msg.dlc > 0 else None
    pending_messages.append((msg.id, msg.dlc, list(msg.data), msg.channel, value))


@bus.on_message("*", channel=2)
def handle_channel_2(msg):
    value = msg.byte(0) if msg.dlc > 0 else None
    pending_messages.append((msg.id, msg.dlc, list(msg.data), msg.channel, value))


@bus.wait_for_message(0x321, 1000, channel=1)
def report_channel_1_wait(result):
    if result == 1:
        print("Channel 1 message received")
    elif result == -1:
        print("Channel 1 wait timed out or was cancelled")


@bus.wait_for_message(0x456, 1000, channel=2)
def report_channel_2_wait(result):
    if result == 1:
        print("Channel 2 message received")
    elif result == -1:
        print("Channel 2 wait timed out or was cancelled")


def main_loop():
    while pending_messages:
        can_id, dlc, data, channel, first_byte = pending_messages.pop(0)
        print(
            "CAN",
            channel,
            hex(can_id),
            "DLC",
            dlc,
            "data",
            data,
            "byte(0)",
            first_byte,
        )
