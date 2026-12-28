#[derive(Debug, Clone)]
pub struct DtcWithStatus {
    pub raw: u32,
    pub status: u8,
}

#[derive(Debug, Clone)]
pub struct SnapshotRecord {
    pub record_number: u8,
    pub num_dids: u8,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct ExtendedRecord {
    pub record_number: u8,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub enum DtcInfoResponse {
    ReportDtcByStatusMask {
        availability_mask: u8,
        entries: Vec<DtcWithStatus>,
    },
    ReportSupportedDtc {
        availability_mask: u8,
        entries: Vec<DtcWithStatus>,
    },
    ReportDtcSnapshotRecordByDtcNumber {
        raw: u32,
        status: u8,
        records: Vec<SnapshotRecord>,
    },
    ReportExtendedDataRecordByDtcNumber {
        raw: u32,
        status: u8,
        records: Vec<ExtendedRecord>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parse19Error {
    TooShort,
    UnexpectedSubfunction(u8),
    Truncated,
}

fn take_u32(bytes: &[u8], offset: usize) -> Option<(u32, usize)> {
    if bytes.len() < offset + 3 {
        return None;
    }
    let raw = ((bytes[offset] as u32) << 16) | ((bytes[offset + 1] as u32) << 8) | (bytes[offset + 2] as u32);
    Some((raw, offset + 3))
}

fn parse_dtc_list(bytes: &[u8], offset: usize) -> Option<(u8, Vec<DtcWithStatus>)> {
    if bytes.len() < offset + 1 {
        return None;
    }
    let availability_mask = bytes[offset];
    let mut entries = Vec::new();
    let mut index = offset + 1;
    while index + 4 <= bytes.len() {
        let (raw, next) = take_u32(bytes, index)?;
        let status = bytes[next];
        entries.push(DtcWithStatus { raw, status });
        index = next + 1;
    }
    Some((availability_mask, entries))
}

pub fn parse_59_response(pdu: &[u8]) -> Result<DtcInfoResponse, Parse19Error> {
    if pdu.is_empty() {
        return Err(Parse19Error::TooShort);
    }
    if pdu[0] != 0x59 {
        return Err(Parse19Error::UnexpectedSubfunction(pdu.first().copied().unwrap_or(0)));
    }
    if pdu.len() < 3 {
        return Err(Parse19Error::TooShort);
    }

    match pdu[1] {
        0x02 => {
            let (availability_mask, entries) =
                parse_dtc_list(pdu, 2).ok_or(Parse19Error::Truncated)?;
            Ok(DtcInfoResponse::ReportDtcByStatusMask {
                availability_mask,
                entries,
            })
        }
        0x0A => {
            let (availability_mask, entries) =
                parse_dtc_list(pdu, 2).ok_or(Parse19Error::Truncated)?;
            Ok(DtcInfoResponse::ReportSupportedDtc {
                availability_mask,
                entries,
            })
        }
        0x04 => {
            let (raw, _) = take_u32(pdu, 2).ok_or(Parse19Error::Truncated)?;
            let status = pdu[5];
            let mut records = Vec::new();
            if 6 + 2 <= pdu.len() {
                let record_number = pdu[6];
                let num_dids = pdu[7];
                let data = if 8 <= pdu.len() {
                    pdu[8..].to_vec()
                } else {
                    Vec::new()
                };
                records.push(SnapshotRecord {
                    record_number,
                    num_dids,
                    data,
                });
            }
            Ok(DtcInfoResponse::ReportDtcSnapshotRecordByDtcNumber {
                raw,
                status,
                records,
            })
        }
        0x06 => {
            let (raw, _) = take_u32(pdu, 2).ok_or(Parse19Error::Truncated)?;
            let status = pdu[5];
            let mut records = Vec::new();
            if 6 < pdu.len() {
                let record_number = pdu[6];
                let data = if 7 <= pdu.len() {
                    pdu[7..].to_vec()
                } else {
                    Vec::new()
                };
                records.push(ExtendedRecord { record_number, data });
            }
            Ok(DtcInfoResponse::ReportExtendedDataRecordByDtcNumber {
                raw,
                status,
                records,
            })
        }
        other => Err(Parse19Error::UnexpectedSubfunction(other)),
    }
}

pub fn dtc_raw_bytes(raw: u32) -> [u8; 3] {
    [
        (raw >> 16) as u8,
        (raw >> 8) as u8,
        raw as u8,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uds_dtc::j2012::{group_from_raw, DtcGroup};

    #[test]
    fn parses_multi_dtc_report_by_status_mask() {
        // 59 02 FF <DTC1=01 23 13 status 09> <DTC2=00 10 05 status 04>
        let pdu = [
            0x59, 0x02, 0xFF, 0x01, 0x23, 0x13, 0x09, 0x00, 0x10, 0x05, 0x04,
        ];
        let parsed = parse_59_response(&pdu).unwrap();
        match parsed {
            DtcInfoResponse::ReportDtcByStatusMask {
                availability_mask,
                entries,
            } => {
                assert_eq!(availability_mask, 0xFF);
                assert_eq!(entries.len(), 2);
                assert_eq!(entries[0].raw, 0x012313);
                assert_eq!(entries[0].status, 0x09);
                assert_eq!(entries[1].raw, 0x001005);
                assert_eq!(entries[1].status, 0x04);
            }
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn parses_empty_fault_memory() {
        let pdu = [0x59, 0x02, 0xFF];
        let parsed = parse_59_response(&pdu).unwrap();
        match parsed {
            DtcInfoResponse::ReportDtcByStatusMask {
                availability_mask,
                entries,
            } => {
                assert_eq!(availability_mask, 0xFF);
                assert!(entries.is_empty());
            }
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn parses_report_supported_dtc() {
        let pdu = [0x59, 0x0A, 0xFF, 0x01, 0x23, 0x13, 0x09];
        let parsed = parse_59_response(&pdu).unwrap();
        match parsed {
            DtcInfoResponse::ReportSupportedDtc {
                availability_mask,
                entries,
            } => {
                assert_eq!(availability_mask, 0xFF);
                assert_eq!(entries.len(), 1);
                assert_eq!(entries[0].raw, 0x012313);
                assert_eq!(entries[0].status, 0x09);
            }
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn parses_snapshot_record_by_dtc() {
        let pdu = [
            0x59, 0x04, 0x01, 0x23, 0x13, 0x09, 0x01, 0x01, 0xF1, 0x90, 0x00, 0x11, 0x22,
        ];
        let parsed = parse_59_response(&pdu).unwrap();
        match parsed {
            DtcInfoResponse::ReportDtcSnapshotRecordByDtcNumber {
                raw,
                status,
                records,
            } => {
                assert_eq!(raw, 0x012313);
                assert_eq!(status, 0x09);
                assert_eq!(records.len(), 1);
                assert_eq!(records[0].record_number, 0x01);
                assert_eq!(records[0].num_dids, 0x01);
                assert_eq!(records[0].data, vec![0xF1, 0x90, 0x00, 0x11, 0x22]);
            }
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn parses_extended_data_record_by_dtc() {
        let pdu = [0x59, 0x06, 0x01, 0x23, 0x13, 0x09, 0x01, 0xAA, 0xBB, 0xCC];
        let parsed = parse_59_response(&pdu).unwrap();
        match parsed {
            DtcInfoResponse::ReportExtendedDataRecordByDtcNumber {
                raw,
                status,
                records,
            } => {
                assert_eq!(raw, 0x012313);
                assert_eq!(status, 0x09);
                assert_eq!(records.len(), 1);
                assert_eq!(records[0].record_number, 0x01);
                assert_eq!(records[0].data, vec![0xAA, 0xBB, 0xCC]);
            }
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn rejects_non_59_pdu() {
        assert!(parse_59_response(&[0x54, 0xFF, 0xFF, 0xFF]).is_err());
        assert!(parse_59_response(&[]).is_err());
    }

    #[test]
    fn rejects_unsupported_subfunction() {
        assert!(parse_59_response(&[0x59, 0xFF, 0x00]).is_err());
    }

    #[test]
    fn dtc_raw_bytes_matches_input_order() {
        assert_eq!(dtc_raw_bytes(0x012313), [0x01, 0x23, 0x13]);
        assert_eq!(dtc_raw_bytes(0xC10087), [0xC1, 0x00, 0x87]);
    }

    #[test]
    fn group_from_raw_matches_j2012_letter() {
        assert_eq!(group_from_raw(0x012313), DtcGroup::Powertrain);
        assert_eq!(group_from_raw(0x412313), DtcGroup::Chassis);
        assert_eq!(group_from_raw(0x900100), DtcGroup::Body);
        assert_eq!(group_from_raw(0xC10087), DtcGroup::Network);
    }
}
