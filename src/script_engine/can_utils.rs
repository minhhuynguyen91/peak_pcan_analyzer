use rustpython_vm as vm;

#[vm::pymodule]
pub(super) mod can_utils {
    use aes::cipher::{
        block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, BlockSizeUser, KeyInit,
        KeyIvInit,
    };
    use aes::{Aes128, Aes256};
    use cmac::{Cmac, Mac};
    use hmac::Hmac;
    use sha2::{Digest, Sha256};

    use super::vm;
    use vm::VirtualMachine;

    type Aes128CbcEnc = cbc::Encryptor<Aes128>;
    type Aes128CbcDec = cbc::Decryptor<Aes128>;
    type Aes128Cmac = Cmac<Aes128>;

    type Aes256CbcEnc = cbc::Encryptor<Aes256>;
    type Aes256CbcDec = cbc::Decryptor<Aes256>;
    type Aes256Cmac = Cmac<Aes256>;

    type HmacSha256 = Hmac<Sha256>;

    #[pyfunction]
    fn crc8(data: Vec<u8>) -> u8 {
        let mut crc = 0u8;
        for byte in data {
            crc ^= byte;
            for _ in 0..8 {
                crc = if crc & 0x80 != 0 {
                    (crc << 1) ^ 0x07
                } else {
                    crc << 1
                };
            }
        }
        crc
    }

    #[pyfunction]
    fn crc16(data: Vec<u8>) -> u16 {
        let mut crc = 0xFFFFu16;
        for byte in data {
            crc ^= (byte as u16) << 8;
            for _ in 0..8 {
                crc = if crc & 0x8000 != 0 {
                    (crc << 1) ^ 0x1021
                } else {
                    crc << 1
                };
            }
        }
        crc
    }

    #[pyfunction]
    fn crc32(data: Vec<u8>) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for byte in data {
            crc ^= byte as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    fn is_little_endian(byteorder: &str, vm: &VirtualMachine) -> vm::PyResult<bool> {
        match byteorder {
            "little" => Ok(true),
            "big" => Ok(false),
            _ => Err(vm.new_value_error("byteorder must be either 'little' or 'big'".to_string())),
        }
    }

    #[pyfunction]
    fn pack_u16(value: u16, byteorder: String, vm: &VirtualMachine) -> vm::PyResult<Vec<u8>> {
        if is_little_endian(&byteorder, vm)? {
            Ok(value.to_le_bytes().to_vec())
        } else {
            Ok(value.to_be_bytes().to_vec())
        }
    }

    #[pyfunction]
    fn unpack_u16(data: Vec<u8>, byteorder: String, vm: &VirtualMachine) -> vm::PyResult<u16> {
        let bytes: [u8; 2] = data
            .try_into()
            .map_err(|_| vm.new_value_error("unpack_u16 requires exactly 2 bytes".to_string()))?;
        Ok(if is_little_endian(&byteorder, vm)? {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    }

    #[pyfunction]
    fn pack_u32(value: u32, byteorder: String, vm: &VirtualMachine) -> vm::PyResult<Vec<u8>> {
        if is_little_endian(&byteorder, vm)? {
            Ok(value.to_le_bytes().to_vec())
        } else {
            Ok(value.to_be_bytes().to_vec())
        }
    }

    #[pyfunction]
    fn unpack_u32(data: Vec<u8>, byteorder: String, vm: &VirtualMachine) -> vm::PyResult<u32> {
        let bytes: [u8; 4] = data
            .try_into()
            .map_err(|_| vm.new_value_error("unpack_u32 requires exactly 4 bytes".to_string()))?;
        Ok(if is_little_endian(&byteorder, vm)? {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    }

    fn parse_key_16(key: Vec<u8>, vm: &VirtualMachine) -> vm::PyResult<[u8; 16]> {
        key.try_into()
            .map_err(|_| vm.new_value_error("AES-128 key must be exactly 16 bytes".to_string()))
    }

    fn parse_key_32(key: Vec<u8>, vm: &VirtualMachine) -> vm::PyResult<[u8; 32]> {
        key.try_into()
            .map_err(|_| vm.new_value_error("AES-256 key must be exactly 32 bytes".to_string()))
    }

    fn parse_iv_16(iv: Vec<u8>, vm: &VirtualMachine) -> vm::PyResult<[u8; 16]> {
        iv.try_into()
            .map_err(|_| vm.new_value_error("AES IV must be exactly 16 bytes".to_string()))
    }

    // --- AES-128 ---

    #[pyfunction]
    fn aes128_ecb_encrypt(
        key: Vec<u8>,
        data: Vec<u8>,
        vm: &VirtualMachine,
    ) -> vm::PyResult<Vec<u8>> {
        let key_arr = parse_key_16(key, vm)?;
        let block_size = Aes128::block_size();
        if data.is_empty() || data.len() % block_size != 0 {
            return Err(vm.new_value_error(
                "aes128_ecb_encrypt data length must be a non-zero multiple of 16 bytes"
                    .to_string(),
            ));
        }

        let mut cipher = Aes128::new(&key_arr.into());
        let mut out = data;
        for chunk in out.chunks_exact_mut(block_size) {
            cipher.encrypt_block_mut(chunk.into());
        }
        Ok(out)
    }

    #[pyfunction]
    fn aes128_ecb_decrypt(
        key: Vec<u8>,
        data: Vec<u8>,
        vm: &VirtualMachine,
    ) -> vm::PyResult<Vec<u8>> {
        let key_arr = parse_key_16(key, vm)?;
        let block_size = Aes128::block_size();
        if data.is_empty() || data.len() % block_size != 0 {
            return Err(vm.new_value_error(
                "aes128_ecb_decrypt data length must be a non-zero multiple of 16 bytes"
                    .to_string(),
            ));
        }

        let mut cipher = Aes128::new(&key_arr.into());
        let mut out = data;
        for chunk in out.chunks_exact_mut(block_size) {
            cipher.decrypt_block_mut(chunk.into());
        }
        Ok(out)
    }

    #[pyfunction]
    fn aes128_cbc_encrypt(
        key: Vec<u8>,
        iv: Vec<u8>,
        data: Vec<u8>,
        vm: &VirtualMachine,
    ) -> vm::PyResult<Vec<u8>> {
        let key_arr = parse_key_16(key, vm)?;
        let iv_arr = parse_iv_16(iv, vm)?;

        let cipher = Aes128CbcEnc::new(&key_arr.into(), &iv_arr.into());
        Ok(cipher.encrypt_padded_vec_mut::<Pkcs7>(&data))
    }

    #[pyfunction]
    fn aes128_cbc_decrypt(
        key: Vec<u8>,
        iv: Vec<u8>,
        data: Vec<u8>,
        vm: &VirtualMachine,
    ) -> vm::PyResult<Vec<u8>> {
        let key_arr = parse_key_16(key, vm)?;
        let iv_arr = parse_iv_16(iv, vm)?;

        let cipher = Aes128CbcDec::new(&key_arr.into(), &iv_arr.into());
        cipher
            .decrypt_padded_vec_mut::<Pkcs7>(&data)
            .map_err(|_| vm.new_value_error("AES-128-CBC decryption or padding error".to_string()))
    }

    #[pyfunction]
    fn aes128_cmac(key: Vec<u8>, data: Vec<u8>, vm: &VirtualMachine) -> vm::PyResult<Vec<u8>> {
        let key_arr = parse_key_16(key, vm)?;
        let mut mac = <Aes128Cmac as Mac>::new_from_slice(&key_arr)
            .map_err(|_| vm.new_value_error("Invalid AES-128-CMAC key".to_string()))?;
        mac.update(&data);
        Ok(mac.finalize().into_bytes().to_vec())
    }

    // --- AES-256 ---

    #[pyfunction]
    fn aes256_ecb_encrypt(
        key: Vec<u8>,
        data: Vec<u8>,
        vm: &VirtualMachine,
    ) -> vm::PyResult<Vec<u8>> {
        let key_arr = parse_key_32(key, vm)?;
        let block_size = Aes256::block_size();
        if data.is_empty() || data.len() % block_size != 0 {
            return Err(vm.new_value_error(
                "aes256_ecb_encrypt data length must be a non-zero multiple of 16 bytes"
                    .to_string(),
            ));
        }

        let mut cipher = Aes256::new(&key_arr.into());
        let mut out = data;
        for chunk in out.chunks_exact_mut(block_size) {
            cipher.encrypt_block_mut(chunk.into());
        }
        Ok(out)
    }

    #[pyfunction]
    fn aes256_ecb_decrypt(
        key: Vec<u8>,
        data: Vec<u8>,
        vm: &VirtualMachine,
    ) -> vm::PyResult<Vec<u8>> {
        let key_arr = parse_key_32(key, vm)?;
        let block_size = Aes256::block_size();
        if data.is_empty() || data.len() % block_size != 0 {
            return Err(vm.new_value_error(
                "aes256_ecb_decrypt data length must be a non-zero multiple of 16 bytes"
                    .to_string(),
            ));
        }

        let mut cipher = Aes256::new(&key_arr.into());
        let mut out = data;
        for chunk in out.chunks_exact_mut(block_size) {
            cipher.decrypt_block_mut(chunk.into());
        }
        Ok(out)
    }

    #[pyfunction]
    fn aes256_cbc_encrypt(
        key: Vec<u8>,
        iv: Vec<u8>,
        data: Vec<u8>,
        vm: &VirtualMachine,
    ) -> vm::PyResult<Vec<u8>> {
        let key_arr = parse_key_32(key, vm)?;
        let iv_arr = parse_iv_16(iv, vm)?;

        let cipher = Aes256CbcEnc::new(&key_arr.into(), &iv_arr.into());
        Ok(cipher.encrypt_padded_vec_mut::<Pkcs7>(&data))
    }

    #[pyfunction]
    fn aes256_cbc_decrypt(
        key: Vec<u8>,
        iv: Vec<u8>,
        data: Vec<u8>,
        vm: &VirtualMachine,
    ) -> vm::PyResult<Vec<u8>> {
        let key_arr = parse_key_32(key, vm)?;
        let iv_arr = parse_iv_16(iv, vm)?;

        let cipher = Aes256CbcDec::new(&key_arr.into(), &iv_arr.into());
        cipher
            .decrypt_padded_vec_mut::<Pkcs7>(&data)
            .map_err(|_| vm.new_value_error("AES-256-CBC decryption or padding error".to_string()))
    }

    #[pyfunction]
    fn aes256_cmac(key: Vec<u8>, data: Vec<u8>, vm: &VirtualMachine) -> vm::PyResult<Vec<u8>> {
        let key_arr = parse_key_32(key, vm)?;
        let mut mac = <Aes256Cmac as Mac>::new_from_slice(&key_arr)
            .map_err(|_| vm.new_value_error("Invalid AES-256-CMAC key".to_string()))?;
        mac.update(&data);
        Ok(mac.finalize().into_bytes().to_vec())
    }

    // --- SHA-256 & HMAC-SHA256 ---

    /// Computes a 32-byte SHA-256 digest.
    #[pyfunction]
    fn sha256(data: Vec<u8>) -> Vec<u8> {
        let mut hasher = Sha256::new();
        hasher.update(&data);
        hasher.finalize().to_vec()
    }

    /// Computes a 32-byte HMAC-SHA256 authentication tag (any key length).
    #[pyfunction]
    fn hmac_sha256(key: Vec<u8>, data: Vec<u8>, vm: &VirtualMachine) -> vm::PyResult<Vec<u8>> {
        let mut mac = <HmacSha256 as Mac>::new_from_slice(&key)
            .map_err(|_| vm.new_value_error("Invalid HMAC-SHA256 key".to_string()))?;
        mac.update(&data);
        Ok(mac.finalize().into_bytes().to_vec())
    }

    #[cfg(test)]
    mod tests {
        use super::{crc16, crc32, crc8};

        #[test]
        fn crc8_matches_smbus_reference_vector() {
            assert_eq!(crc8(b"123456789".to_vec()), 0xF4);
            assert_eq!(crc8(Vec::new()), 0x00);
        }

        #[test]
        fn crc16_matches_ccitt_false_reference_vector() {
            assert_eq!(crc16(b"123456789".to_vec()), 0x29B1);
            assert_eq!(crc16(Vec::new()), 0xFFFF);
        }

        #[test]
        fn crc32_matches_ieee_reference_vector() {
            assert_eq!(crc32(b"123456789".to_vec()), 0xCBF4_3926);
            assert_eq!(crc32(Vec::new()), 0x0000_0000);
        }
    }
}
