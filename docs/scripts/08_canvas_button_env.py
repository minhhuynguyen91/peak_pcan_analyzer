"""Handle a canvas button through a shared environment variable."""

pending_commands = []


@bus.on_env_var("run_demo")
def on_run_demo_changed(name, value):
    # The button writes 1 while pressed and 0 when released.
    if value == 1:
        # Listener callbacks run in a restricted callback context; queue work
        # here and let main_loop() do the CAN transmission.
        pending_commands.append("send")


def main_loop():
    # The script engine calls main_loop() repeatedly after dispatching events.
    # This keeps transmission out of the callback and handles each press once.
    while pending_commands:
        pending_commands.pop(0)
        send_can1(0x321, [0x01])
        print("Canvas button sent the demo command")
