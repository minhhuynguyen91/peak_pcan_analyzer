"""Read, update, and listen for workspace Environment Variable changes."""

# Configure initial_value, min_value, max_value, and reset_on_restart in Env Vars.
# Float/Int writes are clamped to the configured bounds.
set_env("target_speed", 42.5)
print("target speed:", get_env("target_speed"))


@bus.on_env_var("target_speed")
def target_speed_changed(name, value):
    print(name, "changed to", value)


def main_loop():
    # Listener callbacks are dispatched before main_loop() is called.
    pass
