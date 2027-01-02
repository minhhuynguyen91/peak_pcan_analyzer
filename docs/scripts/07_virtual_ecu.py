"""Virtual ECU example: respond to ReadDataByIdentifier 0x22F190."""

requests = []


@bus.on_message(0x7E0, channel=1)
def queue_request(msg):
    requests.append(list(msg.data))


def main_loop():
    while requests:
        frame = requests.pop(0)
        if not frame:
            continue

        pci_type = frame[0] >> 4
        if pci_type != 0:
            continue

        length = frame[0] & 0x0F
        payload = frame[1:1 + length]
        if payload == [0x22, 0xF1, 0x90]:
            send_isotp1(0x7E8, 0x7E0, [0x62, 0xF1, 0x90, 0x56, 0x49, 0x4E])
