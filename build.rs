fn main() {
    // PCAN-Basic is loaded dynamically at runtime via `libloading`
    // (`PCANBasic.dll`, `libpcanbasic.so`, or `libPCBUSB.dylib`), so no
    // compile-time linker dependency on `PCANBasic.lib` is required.
    #[cfg(target_os = "windows")]
    {
        // Reserve this block for Windows-only build resources (for example
        // `.rc` icon compilation). No PCAN-Basic linker directives belong here.
    }
}
