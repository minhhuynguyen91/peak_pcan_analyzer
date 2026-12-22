use std::ffi::{c_char, c_void, CString};
use std::mem::size_of;
use std::path::PathBuf;

use libloading::Library;

type HLinClient = u8;
type HLinHardware = u16;
type LinError = u32;

type RegisterClient = unsafe extern "system" fn(*mut c_char, u32, *mut HLinClient) -> LinError;
type RemoveClient = unsafe extern "system" fn(HLinClient) -> LinError;
type ConnectClient = unsafe extern "system" fn(HLinClient, HLinHardware) -> LinError;
type DisconnectClient = unsafe extern "system" fn(HLinClient, HLinHardware) -> LinError;
type GetAvailableHardware = unsafe extern "system" fn(*mut HLinHardware, u16, *mut i32) -> LinError;
type GetHardwareParam = unsafe extern "system" fn(HLinHardware, u16, *mut c_void, u16) -> LinError;
type InitializeHardware = unsafe extern "system" fn(HLinClient, HLinHardware, u8, u16) -> LinError;
type SetClientFilter = unsafe extern "system" fn(HLinClient, HLinHardware, u64) -> LinError;
type ReadMessage = unsafe extern "system" fn(HLinClient, *mut LinReceivedMessage) -> LinError;

const ERR_OK: LinError = 0;
const ERR_RECEIVE_QUEUE_EMPTY: LinError = 3;
const HARDWARE_TYPE_PCAN_USB_PRO_FD: i32 = 2;
const HARDWARE_PARAM_DEVICE_NUMBER: u16 = 2;
const HARDWARE_PARAM_CHANNEL_NUMBER: u16 = 3;
const HARDWARE_PARAM_TYPE: u16 = 13;
const MODE_NONE: u8 = 0;
const MODE_SLAVE: u8 = 1;
const RECEIVE_ALL_FRAME_IDS: u64 = u64::MAX;

#[repr(C)]
pub struct LinReceivedMessage {
    pub message_type: u8,
    pub frame_id: u8,
    pub length: u8,
    pub direction: u8,
    pub checksum_type: u8,
    pub data: [u8; 8],
    pub checksum: u8,
    pub error_flags: i32,
    pub timestamp_us: u64,
    pub hardware: HLinHardware,
}

struct Api {
    register_client: RegisterClient,
    remove_client: RemoveClient,
    connect_client: ConnectClient,
    disconnect_client: DisconnectClient,
    get_available_hardware: GetAvailableHardware,
    get_hardware_param: GetHardwareParam,
    initialize_hardware: InitializeHardware,
    set_client_filter: SetClientFilter,
    read_message: ReadMessage,
}

pub struct LinManager {
    _library: Library,
    api: Api,
    client: HLinClient,
    connected_hardware: Vec<HLinHardware>,
}

impl LinManager {
    pub fn new() -> Result<Self, String> {
        let library = load_library()?;
        let api = unsafe { Api::load(&library)? };
        let name = CString::new("PCAN Pro FD Analysis").expect("static client name has no NUL");
        let mut client = 0;
        check(
            unsafe { (api.register_client)(name.as_ptr() as *mut c_char, 0, &mut client) },
            "LIN_RegisterClient",
        )?;

        Ok(Self {
            _library: library,
            api,
            client,
            connected_hardware: Vec::new(),
        })
    }

    pub fn connect_channel(&mut self, channel: u8, baudrate: u16) -> Result<HLinHardware, String> {
        let hardware = self.find_channel_hardware(channel)?;
        check(
            unsafe { (self.api.connect_client)(self.client, hardware) },
            "LIN_ConnectClient",
        )?;
        self.connected_hardware.push(hardware);

        let mode = self.hardware_param_i32(hardware, 7)?;
        let current_baudrate = self.hardware_param_i32(hardware, 6)?;
        if mode == i32::from(MODE_NONE) {
            check(
                unsafe {
                    (self.api.initialize_hardware)(self.client, hardware, MODE_SLAVE, baudrate)
                },
                "LIN_InitializeHardware",
            )?;
        } else if current_baudrate != i32::from(baudrate) {
            return Err(format!(
                "LIN channel {channel} is already initialized at {current_baudrate} bit/s; \
                 stop the other LIN client or select the same baud rate."
            ));
        }

        check(
            unsafe { (self.api.set_client_filter)(self.client, hardware, RECEIVE_ALL_FRAME_IDS) },
            "LIN_SetClientFilter",
        )?;
        Ok(hardware)
    }

    pub fn read(&self) -> Result<Option<LinReceivedMessage>, String> {
        let mut message = unsafe { std::mem::zeroed() };
        let result = unsafe { (self.api.read_message)(self.client, &mut message) };
        match result {
            ERR_OK => Ok(Some(message)),
            ERR_RECEIVE_QUEUE_EMPTY => Ok(None),
            error => Err(format!("LIN_Read failed (error 0x{error:04X}).")),
        }
    }

    fn find_channel_hardware(&self, channel: u8) -> Result<HLinHardware, String> {
        let mut count = 0;
        check(
            unsafe { (self.api.get_available_hardware)(std::ptr::null_mut(), 0, &mut count) },
            "LIN_GetAvailableHardware",
        )?;
        if count <= 0 {
            return Err("PLIN reports no available LIN hardware.".to_string());
        }

        let mut handles = vec![0; count as usize];
        let buffer_size = handles
            .len()
            .checked_mul(size_of::<HLinHardware>())
            .and_then(|size| u16::try_from(size).ok())
            .ok_or_else(|| "PLIN hardware list exceeds the API buffer limit.".to_string())?;
        check(
            unsafe {
                (self.api.get_available_hardware)(handles.as_mut_ptr(), buffer_size, &mut count)
            },
            "LIN_GetAvailableHardware",
        )?;
        handles.truncate(count.max(0) as usize);

        let mut matching = Vec::new();
        for handle in handles {
            let hardware_type = self.hardware_param_i32(handle, HARDWARE_PARAM_TYPE)?;
            if hardware_type != HARDWARE_TYPE_PCAN_USB_PRO_FD {
                continue;
            }

            let device_number = self.hardware_param_i32(handle, HARDWARE_PARAM_DEVICE_NUMBER)?;
            let channel_number = self.hardware_param_i32(handle, HARDWARE_PARAM_CHANNEL_NUMBER)?;
            matching.push((device_number, channel_number, handle));
        }
        matching.sort_unstable();

        let expected_channel = i32::from(channel.saturating_sub(1));
        matching
            .iter()
            .find(|(_, hardware_channel, _)| *hardware_channel == expected_channel)
            .map(|(_, _, handle)| *handle)
            .ok_or_else(|| {
                format!(
                    "No PCAN-USB Pro FD LIN hardware found for channel {channel}. \
                     Check that the PEAK LIN driver and PLinApi.dll are installed."
                )
            })
    }

    fn hardware_param_i32(&self, hardware: HLinHardware, parameter: u16) -> Result<i32, String> {
        let mut value = 0;
        check(
            unsafe {
                (self.api.get_hardware_param)(
                    hardware,
                    parameter,
                    (&mut value as *mut i32).cast(),
                    0,
                )
            },
            "LIN_GetHardwareParam",
        )?;
        Ok(value)
    }
}

impl Drop for LinManager {
    fn drop(&mut self) {
        for hardware in self.connected_hardware.drain(..) {
            unsafe {
                (self.api.disconnect_client)(self.client, hardware);
            }
        }
        if self.client != 0 {
            unsafe {
                (self.api.remove_client)(self.client);
            }
            self.client = 0;
        }
    }
}

impl Api {
    unsafe fn load(library: &Library) -> Result<Self, String> {
        unsafe fn symbol<T: Copy>(library: &Library, name: &'static [u8]) -> Result<T, String> {
            library
                .get::<T>(name)
                .map(|symbol| *symbol)
                .map_err(|error| {
                    format!(
                        "PLinApi.dll is missing required export {}: {error}",
                        String::from_utf8_lossy(&name[..name.len() - 1])
                    )
                })
        }

        Ok(Self {
            register_client: symbol(library, b"LIN_RegisterClient\0")?,
            remove_client: symbol(library, b"LIN_RemoveClient\0")?,
            connect_client: symbol(library, b"LIN_ConnectClient\0")?,
            disconnect_client: symbol(library, b"LIN_DisconnectClient\0")?,
            get_available_hardware: symbol(library, b"LIN_GetAvailableHardware\0")?,
            get_hardware_param: symbol(library, b"LIN_GetHardwareParam\0")?,
            initialize_hardware: symbol(library, b"LIN_InitializeHardware\0")?,
            set_client_filter: symbol(library, b"LIN_SetClientFilter\0")?,
            read_message: symbol(library, b"LIN_Read\0")?,
        })
    }
}

fn check(result: LinError, function: &str) -> Result<(), String> {
    if result == ERR_OK {
        Ok(())
    } else {
        Err(format!("{function} failed (error 0x{result:04X})."))
    }
}

fn load_library() -> Result<Library, String> {
    let executable_directory: Option<PathBuf> = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|directory| directory.to_path_buf()));
    let bundled_library = executable_directory.map(|directory| directory.join("PLinApi.dll"));
    let library_path = bundled_library
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from("PLinApi.dll"));

    unsafe { Library::new(&library_path) }.map_err(|error| {
        format!(
            "Could not load {}: {error}. Install the PEAK LIN driver or place PLinApi.dll beside the application.",
            library_path.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn received_message_matches_the_plin_api_record_size() {
        assert_eq!(size_of::<LinReceivedMessage>(), 40);
    }
}
