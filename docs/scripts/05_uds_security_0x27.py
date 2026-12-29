"""UDS SecurityAccess examples using the embedded Python SeedKey provider."""

from security_helpers import generate_key as _generate_key


def generate_key(seed, level, variant="") -> bytes:
    return _generate_key(seed, level, variant)


def unlock_channel_1(level=0x01, dll_path=None, variant=""):
    return uds_security_unlock1(level, dll_path, variant)


def unlock_channel_2(level=0x01, dll_path=None, variant=""):
    return uds_security_unlock2(level, dll_path, variant)


def unlock_selected_channel(channel, level=0x01, dll_path=None, variant=""):
    return unlock_security(channel, level, dll_path, variant)


# Enable this only when running on Windows with a matching Vector SeedKey DLL.
WINDOWS_DLL_DEMO = False
if WINDOWS_DLL_DEMO:
    dll_key = compute_seed_key_dll(
        r"C:\path\to\SeedKey.dll", [0x12, 0x34, 0x56, 0x78], 0x01, "ExampleECU"
    )
    print("Vector DLL key:", dll_key.hex())

print("Call unlock_channel_1/2 or unlock_selected_channel when an ECU is available.")
