#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DtcGroup {
    #[default]
    Powertrain,
    Chassis,
    Body,
    Network,
}

impl DtcGroup {
    pub fn letter(self) -> char {
        match self {
            Self::Powertrain => 'P',
            Self::Chassis => 'C',
            Self::Body => 'B',
            Self::Network => 'U',
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct FormattedDtc {
    pub group: DtcGroup,
    pub code: String,
    pub ftb_hex: String,
    pub ftb_description: String,
    pub display: String,
}

pub fn group_from_raw(raw: u32) -> DtcGroup {
    match (raw >> 22) & 0x03 {
        0x00 => DtcGroup::Powertrain,
        0x01 => DtcGroup::Chassis,
        0x02 => DtcGroup::Body,
        _ => DtcGroup::Network,
    }
}

pub fn format_dtc(raw: u32) -> FormattedDtc {
    let b0 = (raw >> 16) as u8;
    let b1 = (raw >> 8) as u8;
    let b2 = raw as u8;

    let group = group_from_raw(raw);
    let number = ((b0 & 0x3F) as u16) << 8 | b1 as u16;
    let code = format!("{}{:04X}", group.letter(), number);
    let ftb_hex = format!("{b2:02X}");
    let ftb_description = ftb_label(b2).to_string();
    let display = format!("{code}-{ftb_hex}");

    FormattedDtc {
        group,
        code,
        ftb_hex,
        ftb_description,
        display,
    }
}

pub fn ftb_label(ftb: u8) -> &'static str {
    match ftb {
        0x00 => "No Sub Type Information",
        0x11 => "Circuit Short To Ground",
        0x12 => "Circuit Short To Battery",
        0x13 => "Circuit Open",
        0x14 => "Circuit Short To Ground Or Open",
        0x15 => "Circuit Short To Battery Or Open",
        0x16 => "Circuit Current Below Normal",
        0x17 => "Circuit Current Above Normal",
        0x1C => "Circuit Voltage Out of Range",
        0x22 => "Signal Compare Failure",
        0x31 => "Signal Incorrect",
        0x35 => "Processor Fault",
        0x55 => "Not Configured",
        0x71 => "Failed Calibration",
        0x87 => "Missing Message",
        0xF1 => "Parameter Incorrect",
        _ => "Unknown Sub Type",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn j2012_formats_powertrain_dtc() {
        let dtc = format_dtc(0x012313);
        assert_eq!(dtc.group, DtcGroup::Powertrain);
        assert_eq!(dtc.code, "P0123");
        assert_eq!(dtc.ftb_hex, "13");
        assert_eq!(dtc.ftb_description, "Circuit Open");
        assert_eq!(dtc.display, "P0123-13");
    }

    #[test]
    fn j2012_boundary_values() {
        assert_eq!(format_dtc(0x000000).display, "P0000-00");
        assert_eq!(format_dtc(0x412313).display, "C0123-13");
        assert_eq!(format_dtc(0x900100).display, "B1001-00");
        assert_eq!(format_dtc(0xC10087).display, "U0100-87");
    }

    #[test]
    fn j2012_group_letters() {
        assert_eq!(group_from_raw(0x000000), DtcGroup::Powertrain);
        assert_eq!(group_from_raw(0x400000), DtcGroup::Chassis);
        assert_eq!(group_from_raw(0x800000), DtcGroup::Body);
        assert_eq!(group_from_raw(0xC00000), DtcGroup::Network);
    }

    #[test]
    fn ftb_lookup_table() {
        assert_eq!(ftb_label(0x00), "No Sub Type Information");
        assert_eq!(ftb_label(0x11), "Circuit Short To Ground");
        assert_eq!(ftb_label(0x12), "Circuit Short To Battery");
        assert_eq!(ftb_label(0x13), "Circuit Open");
        assert_eq!(ftb_label(0x1C), "Circuit Voltage Out of Range");
        assert_eq!(ftb_label(0x55), "Not Configured");
        assert_eq!(ftb_label(0x87), "Missing Message");
        assert_eq!(ftb_label(0xFF), "Unknown Sub Type");
    }
}
