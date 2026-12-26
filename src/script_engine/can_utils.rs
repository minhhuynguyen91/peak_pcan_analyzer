use rustpython_vm as vm;

#[vm::pymodule]
pub(super) mod can_utils {
    use super::vm;
    use vm::VirtualMachine;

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
}
