"""Exercise every function exported by the native can_utils module."""

import can_utils


sample = [0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39]
assert can_utils.crc8(sample) == 0xF4
assert can_utils.crc16(sample) == 0x29B1
assert can_utils.crc32(sample) == 0xCBF43926

packed16 = can_utils.pack_u16(0x1234, "little")
packed32 = can_utils.pack_u32(0x12345678, "big")
assert can_utils.unpack_u16(packed16, "little") == 0x1234
assert can_utils.unpack_u32(packed32, "big") == 0x12345678

key128 = [0x00] * 16
key256 = [0x00] * 32
iv = [0x01] * 16
block = [0x11] * 16
message = [0x41, 0x42, 0x43, 0x44, 0x45]

encrypted = can_utils.aes128_ecb_encrypt(key128, block)
assert can_utils.aes128_ecb_decrypt(key128, list(encrypted)) == bytes(block)
encrypted = can_utils.aes128_cbc_encrypt(key128, iv, message)
assert can_utils.aes128_cbc_decrypt(key128, iv, list(encrypted)) == bytes(message)
assert len(can_utils.aes128_cmac(key128, message)) == 16

encrypted = can_utils.aes256_ecb_encrypt(key256, block)
assert can_utils.aes256_ecb_decrypt(key256, list(encrypted)) == bytes(block)
encrypted = can_utils.aes256_cbc_encrypt(key256, iv, message)
assert can_utils.aes256_cbc_decrypt(key256, iv, list(encrypted)) == bytes(message)
assert len(can_utils.aes256_cmac(key256, message)) == 16

assert len(can_utils.sha256(sample)) == 32
assert len(can_utils.hmac_sha256(key128, sample)) == 32
print("can_utils CRC, packing, AES, CMAC, SHA-256, and HMAC checks passed")
