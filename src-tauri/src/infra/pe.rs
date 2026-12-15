//! The machine a Windows executable was built for, read from its PE header.
//!
//! Windows on Arm64 runs x64 images under emulation, and a service the
//! catalogue serves only for x64 can need a different start there.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

/// The machine field of the PE image at `path`, `None` when the file is not
/// a PE image.
pub fn machine(path: &Path) -> io::Result<Option<u16>> {
    read_machine(&mut File::open(path)?)
}

fn read_machine(image: &mut (impl Read + Seek)) -> io::Result<Option<u16>> {
    let mut dos = [0u8; 64];
    if !read_all(image, &mut dos)? || &dos[..2] != b"MZ" {
        return Ok(None);
    }
    let header = u32::from_le_bytes([dos[0x3C], dos[0x3D], dos[0x3E], dos[0x3F]]);
    image.seek(SeekFrom::Start(u64::from(header)))?;
    let mut signature = [0u8; 6];
    if !read_all(image, &mut signature)? || &signature[..4] != b"PE\0\0" {
        return Ok(None);
    }
    Ok(Some(u16::from_le_bytes([signature[4], signature[5]])))
}

/// Fills `buffer`, `false` when the image ends before it is full.
fn read_all(image: &mut impl Read, buffer: &mut [u8]) -> io::Result<bool> {
    match image.read_exact(buffer) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}

/// Win32_Processor reports the hardware architecture even when Windows
/// runs the current executable under x64 emulation.
#[cfg(windows)]
fn host_machine() -> Option<u16> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Processor {
        architecture: u16,
    }

    let processors = wmi::WMIConnection::new()
        .and_then(|connection| {
            connection.raw_query::<Processor>("SELECT Architecture FROM Win32_Processor")
        })
        .inspect_err(|error| log::warn!("[PE] Cannot query processor architecture: {error}"))
        .ok()?;
    processor_machine(processors.first()?.architecture)
}

/// Maps Win32_Processor.Architecture to the PE machine field.
#[cfg(any(windows, test))]
fn processor_machine(architecture: u16) -> Option<u16> {
    match architecture {
        9 => Some(0x8664),
        12 => Some(0xAA64),
        _ => None,
    }
}

#[cfg(not(windows))]
fn host_machine() -> Option<u16> {
    None
}

/// Whether the executable at `path` runs under emulation on this host: a
/// Windows image whose machine differs from the native machine of the
/// host. An image that cannot be read, and any executable outside Windows,
/// reads as native.
pub fn runs_emulated(path: &Path) -> bool {
    if !cfg!(windows) {
        return false;
    }
    match (machine(path), host_machine()) {
        (Ok(Some(image)), Some(host)) => image != host,
        (Err(e), _) => {
            log::warn!("[PE] {} could not be read: {e}", path.display());
            false
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// `IMAGE_FILE_MACHINE_AMD64`.
    const AMD64: u16 = 0x8664;
    /// `IMAGE_FILE_MACHINE_ARM64`.
    const ARM64: u16 = 0xAA64;

    #[test]
    fn processor_architectures_map_to_pe_machine_codes() {
        assert_eq!(processor_machine(9), Some(AMD64));
        assert_eq!(processor_machine(12), Some(ARM64));
        assert_eq!(processor_machine(999), None);
    }

    fn image(machine: u16) -> Vec<u8> {
        let mut bytes = vec![0u8; 0x80];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3C..0x40].copy_from_slice(&0x70u32.to_le_bytes());
        bytes[0x70..0x74].copy_from_slice(b"PE\0\0");
        bytes[0x74..0x76].copy_from_slice(&machine.to_le_bytes());
        bytes
    }

    #[test]
    fn reads_the_machine_of_an_x64_and_an_arm64_image() {
        for expected in [AMD64, ARM64] {
            let found = read_machine(&mut Cursor::new(image(expected))).unwrap();
            assert_eq!(found, Some(expected));
        }
    }

    #[test]
    fn a_file_that_is_not_a_pe_image_has_no_machine() {
        let mut elf = image(AMD64);
        elf[..4].copy_from_slice(b"\x7fELF");
        assert_eq!(read_machine(&mut Cursor::new(elf)).unwrap(), None);

        let mut no_signature = image(AMD64);
        no_signature[0x70..0x74].copy_from_slice(b"NE\0\0");
        assert_eq!(read_machine(&mut Cursor::new(no_signature)).unwrap(), None);

        assert_eq!(
            read_machine(&mut Cursor::new(b"MZ".to_vec())).unwrap(),
            None
        );
    }

    #[test]
    fn a_header_offset_past_the_end_has_no_machine() {
        let mut truncated = image(AMD64);
        truncated[0x3C..0x40].copy_from_slice(&0x1000u32.to_le_bytes());
        assert_eq!(read_machine(&mut Cursor::new(truncated)).unwrap(), None);
    }

    #[test]
    fn the_test_binary_runs_emulated_when_built_for_another_machine() {
        // Cross-target builds the tests for the runner's own machine, so they
        // run natively there. An x64 build run on Arm64 Windows reads as
        // emulated, which is the case the app's own x64 build is in.
        let me = std::env::current_exe().unwrap();
        let built_for = match std::env::consts::ARCH {
            "aarch64" => ARM64,
            _ => AMD64,
        };
        if cfg!(windows) {
            assert_eq!(machine(&me).unwrap(), Some(built_for));
            let host = host_machine().expect("WMI reports a supported processor");
            assert_eq!(runs_emulated(&me), host != built_for);
        } else {
            assert!(!runs_emulated(&me));
        }
    }

    #[test]
    fn an_image_of_the_other_architecture_runs_emulated_on_windows_alone() {
        let other = if host_machine() == Some(ARM64) {
            AMD64
        } else {
            ARM64
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mariadbd.exe");
        std::fs::write(&path, image(other)).unwrap();
        assert_eq!(runs_emulated(&path), cfg!(windows));
    }
}
