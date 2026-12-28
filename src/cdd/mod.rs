use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use roxmltree::Document;

pub mod uds_test;

#[derive(Clone, Debug)]
pub struct CddTransportConfig {
    pub ecu_qualifier: String,
    pub channel: u8,
    pub use_can_fd: bool,
    pub req_can_id: u32,
    pub res_can_id: u32,
    pub func_can_id: u32,
    pub st_min_ms: u8,
    pub block_size: u8,
    pub filler_byte: u8,
    pub pad_frames: bool,
    pub brs: bool,
}

impl Default for CddTransportConfig {
    fn default() -> Self {
        Self {
            ecu_qualifier: "DIAGNOSTIC".to_string(),
            channel: 1,
            use_can_fd: true,
            req_can_id: 0x2BD,
            res_can_id: 0x2C7,
            func_can_id: 0x7DF,
            st_min_ms: 20,
            block_size: 8,
            filler_byte: 0x00,
            pad_frames: true,
            brs: true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct DiagServiceItem {
    pub category: String,
    pub name: String,
    pub shortcut_name: String,
    pub sid: u8,
    pub subfunction_or_did: Vec<u8>,
    pub default_payload: Vec<u8>,
    pub description: String,
}

impl DiagServiceItem {
    pub fn full_pdu(&self) -> Vec<u8> {
        let mut pdu = vec![self.sid];
        pdu.extend_from_slice(&self.subfunction_or_did);
        pdu.extend_from_slice(&self.default_payload);
        pdu
    }

    pub fn pdu_hex(&self) -> String {
        self.full_pdu()
        .iter()
        .map(|b| format!("{:02X}", b))
        .collect::<Vec<_>>()
        .join(" ")
    }
}

#[derive(Clone, Debug, Default)]
pub struct CddDatabase {
    pub loaded_file_path: Option<PathBuf>,
    pub loaded_file_name: Option<String>,
    pub transport: CddTransportConfig,
    pub services: Vec<DiagServiceItem>,
    pub dtcs: HashMap<u32, CddDtcEntry>,
    pub ecu_variant: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct CddDtcEntry {
    pub dtc_number: u32,
    pub display_code: Option<String>,
    pub description: String,
    pub snapshot_dids: Vec<u16>,
}

impl CddDatabase {
    pub fn dtc_entry(&self, raw: u32) -> Option<&CddDtcEntry> {
        self.dtcs.get(&raw)
    }

    /// Security access levels advertised by the ECU: odd subfunction values of
    /// service 0x27 (Security Access) declared in the CDD.
    pub fn security_levels(&self) -> Vec<u32> {
        let mut levels: Vec<u32> = self
            .services
            .iter()
            .filter(|service| service.sid == 0x27)
            .filter_map(|service| service.subfunction_or_did.first().copied())
            .filter(|&level| level != 0 && level % 2 == 1)
            .map(|level| level as u32)
            .collect();
        levels.sort_unstable();
        levels.dedup();
        levels
    }

    /// ECU variant name carried by the CDD (e.g. "CommonDiagnostics"), used to
    /// pre-populate the SeedKey variant input.
    pub fn ecu_variant_name(&self) -> Option<String> {
        self.ecu_variant.clone()
    }

    pub fn load_from_path(path: &Path) -> Result<Self, String> {
        let xml = fs::read_to_string(path)
            .map_err(|e| format!("Failed to read CDD file: {e}"))?;
        let parse_opts = roxmltree::ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        };
        let doc = Document::parse_with_options(&xml, parse_opts)
            .map_err(|e| format!("Invalid CANdela XML (.cdd): {e}"))?;
        let mut transport = CddTransportConfig::default();

        // 1. Extract ECU qualifier and variant name
        let mut ecu_variant: Option<String> = None;
        if let Some(ecu_node) = doc.descendants().find(|n| n.has_tag_name("ECU")) {
            if let Some(qual) = ecu_node.attribute("qual").or_else(|| {
                ecu_node
                .children()
                .find(|c| c.has_tag_name("QUAL"))
                .and_then(|q| q.text())
            }) {
                transport.ecu_qualifier = qual.trim().to_string();
            }
            ecu_variant = ecu_node
                .attribute("variant")
                .or_else(|| {
                    ecu_node
                        .descendants()
                        .find(|c| c.has_tag_name("VARIANT"))
                        .and_then(|v| v.text())
                })
                .map(|v| v.trim().to_string());
        }

        // 2. Parse <COMMONSTRING> key=value transport table (CAN & CAN_FD IDs, STmin, BS, Padding)
        for cs in doc.descendants().filter(|n| n.has_tag_name("COMMONSTRING")) {
            if let Some(text) = cs.text() {
                if text.contains("CAN.ReqCanId=") || text.contains("CAN_FD.ReqCanId=") {
                    parse_commonstring_transport(text, &mut transport);
                    break;
                }
            }
        }

        // 3. Map <DCLSRVTMPL id="..." tmplref="..."> -> <PROTOCOLSERVICE id="..."> for SID lookup
        let mut proto_sid_by_id: HashMap<&str, u8> = HashMap::new();
        for psvc in doc.descendants().filter(|n| n.has_tag_name("PROTOCOLSERVICE")) {
            if let Some(id) = psvc.attribute("id") {
                if let Some(req) = psvc.children().find(|c| c.has_tag_name("REQ")) {
                    if let Some(sid_node) = req
                    .children()
                    .find(|c| c.has_tag_name("CONSTCOMP") && c.attribute("spec") == Some("sid"))
                    {
                        if let Some(v) = sid_node.attribute("v").and_then(|s| s.parse::<u8>().ok()) {
                            proto_sid_by_id.insert(id, v);
                        }
                    }
                }
            }
        }

        let mut dclsrv_to_sid: HashMap<&str, u8> = HashMap::new();
        for dclsrv in doc.descendants().filter(|n| n.has_tag_name("DCLSRVTMPL")) {
            if let (Some(id), Some(tmplref)) = (dclsrv.attribute("id"), dclsrv.attribute("tmplref")) {
                if let Some(&sid) = proto_sid_by_id.get(tmplref) {
                    dclsrv_to_sid.insert(id, sid);
                }
            }
        }

        // 4. Parse active <DIAGCLASS> and <DIAGINST> items into a clean UDS Console tree
        let mut services = Vec::new();

        for diag_inst in doc.descendants().filter(|n| n.has_tag_name("DIAGINST")) {
            if diag_inst.attribute("act") == Some("0") {
                continue;
            }

            let inst_name = extract_node_name(&diag_inst).unwrap_or_else(|| "Service".to_string());

            let category = diag_inst
            .parent()
            .filter(|p| p.has_tag_name("DIAGCLASS"))
            .and_then(|p| extract_node_name(&p))
            .unwrap_or_else(|| inst_name.clone());

            // Static subfunction or DID/RID value (<STATICVALUE v="..."/>)
            let static_val: Option<u32> = diag_inst
            .children()
            .find(|c| c.has_tag_name("STATICVALUE"))
            .and_then(|sv| sv.attribute("v"))
            .and_then(|v| v.parse::<u32>().ok());

            for svc in diag_inst.children().filter(|c| c.has_tag_name("SERVICE")) {
                if svc.attribute("act") == Some("0") {
                    continue;
                }

                let svc_name = extract_node_name(&svc).unwrap_or_else(|| "Execute".to_string());

                let shortcut = svc
                .children()
                .find(|c| c.has_tag_name("SHORTCUTNAME"))
                .and_then(|n| n.descendants().find(|t| t.has_tag_name("TUV")))
                .and_then(|t| t.text())
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| format!("{inst_name} {svc_name}"));

                let sid = svc
                .attribute("tmplref")
                .and_then(|r| dclsrv_to_sid.get(r).copied())
                .unwrap_or(0x22);

                let mut sub_bytes = Vec::new();
                match sid {
                    // 2-byte DID services ($22 ReadDataByIdentifier, $2E WriteDataByIdentifier)
                    0x22 | 0x2E => {
                        if let Some(did) = static_val {
                            sub_bytes.extend_from_slice(&(did as u16).to_be_bytes());
                        }
                    }
                    // $31 RoutineControl: subfunction 0x01 (Start) + 2-byte Routine ID
                    0x31 => {
                        let sub = if svc_name.eq_ignore_ascii_case("Stop") {
                            0x02
                        } else if svc_name.contains("Result") {
                            0x03
                        } else {
                            0x01
                        };
                        sub_bytes.push(sub);
                        if let Some(rid) = static_val {
                            sub_bytes.extend_from_slice(&(rid as u16).to_be_bytes());
                        }
                    }
                    // 1-byte subfunction services ($10 Session, $11 ECUReset, $28 CommControl, $85 DTCSetting)
                    0x10 | 0x11 | 0x28 | 0x85 => {
                        if let Some(sub) = static_val {
                            sub_bytes.push((sub & 0xFF) as u8);
                        }
                        if sid == 0x28 {
                            let comm_type = diag_inst
                            .descendants()
                            .find(|n| {
                                n.has_tag_name("DATAOBJ")
                                && n.children().any(|c| {
                                    c.has_tag_name("QUAL")
                                    && c.text() == Some("CommunicationType")
                                })
                            })
                            .and_then(|d| d.attribute("v"))
                            .and_then(|v| v.parse::<u8>().ok())
                            .unwrap_or(0x01);
                            sub_bytes.push(comm_type);
                        }
                    }
                    // $3E TesterPresent -> 0x00
                    0x3E => sub_bytes.push(0x00),
                    _ => {
                        if let Some(val) = static_val {
                            if val <= 0xFF {
                                sub_bytes.push(val as u8);
                            } else {
                                sub_bytes.extend_from_slice(&(val as u16).to_be_bytes());
                            }
                        }
                    }
                }

                services.push(DiagServiceItem {
                    category: category.clone(),
                    name: inst_name.clone(),
                    shortcut_name: shortcut,
                    sid,
                    subfunction_or_did: sub_bytes,
                    default_payload: Vec::new(),
                    description: format!("SID 0x{sid:02X} — {svc_name}"),
                });
            }
        }

        // Add standard UDS FaultMemory ($19 / $14) helper entries if FaultMemory class exists
        if doc
        .descendants()
        .any(|n| n.has_tag_name("DCLTMPL") && n.attribute("cls") == Some("ftm"))
        {
            services.push(DiagServiceItem {
                category: "Fault Memory".to_string(),
                name: "Read DTCs by Status Mask".to_string(),
                shortcut_name: "19 02 FF - Read DTCs".to_string(),
                sid: 0x19,
                subfunction_or_did: vec![0x02, 0xFF],
                default_payload: Vec::new(),
                description: "ReadDTCInformation (reportDTCByStatusMask)".to_string(),
            });
            services.push(DiagServiceItem {
                category: "Fault Memory".to_string(),
                name: "Clear All DTCs".to_string(),
                shortcut_name: "14 FF FF FF - Clear DTCs".to_string(),
                sid: 0x14,
                subfunction_or_did: vec![0xFF, 0xFF, 0xFF],
                default_payload: Vec::new(),
                description: "ClearDiagnosticInformation (All Groups)".to_string(),
            });
        }
        // 5. Parse <DTC> entries inside <DTCS> / <FAULTMEMORY> blocks
        let mut dtcs = HashMap::new();
        for dtc_node in doc.descendants().filter(|n| n.has_tag_name("DTC")) {
            let in_fault_block = dtc_node
                .ancestors()
                .any(|a| a.has_tag_name("DTCS") || a.has_tag_name("FAULTMEMORY"));
            if !in_fault_block {
                continue;
            }
            let Some(raw) = extract_dtc_number(&dtc_node) else {
                continue;
            };
            let entry = CddDtcEntry {
                dtc_number: raw,
                display_code: extract_dtc_display_code(&dtc_node),
                description: extract_dtc_description(&dtc_node),
                snapshot_dids: extract_dtc_snapshot_dids(&dtc_node),
            };
            dtcs.insert(raw, entry);
        }

        Ok(Self {
            loaded_file_name: path.file_name().map(|n| n.to_string_lossy().into_owned()),
            loaded_file_path: Some(path.to_path_buf()),
            transport,
            services,
            dtcs,
            ecu_variant,
        })
    }
}
fn extract_node_name(node: &roxmltree::Node) -> Option<String> {
    node.children()
    .find(|c| c.has_tag_name("NAME"))
    .and_then(|n| n.descendants().find(|t| t.has_tag_name("TUV")))
    .and_then(|t| t.text())
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty())
}
fn parse_commonstring_transport(text: &str, cfg: &mut CddTransportConfig) {
    let mut in_first_ecu = false;
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            if in_first_ecu {
                break;
            }
            in_first_ecu = true;
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();
        match key {
            "CAN.ReqCanId" if !cfg.use_can_fd => {
                if let Some(id) = parse_hex_or_dec(val) {
                    cfg.req_can_id = id;
                }
            }
            "CAN.ResCanId" if !cfg.use_can_fd => {
                if let Some(id) = parse_hex_or_dec(val) {
                    cfg.res_can_id = id;
                }
            }
            "CAN.ReqCanIdFunc" => {
                if let Some(id) = parse_hex_or_dec(val) {
                    cfg.func_can_id = id;
                }
            }
            "CAN_FD.ReqCanId" => {
                if let Some(id) = parse_hex_or_dec(val) {
                    cfg.req_can_id = id;
                    cfg.use_can_fd = true;
                }
            }
            "CAN_FD.ResCanId" => {
                if let Some(id) = parse_hex_or_dec(val) {
                    cfg.res_can_id = id;
                }
            }
            "CAN_FD.StMin" | "CAN.StMin" => {
                if let Ok(v) = val.parse::<u8>() {
                    cfg.st_min_ms = v;
                }
            }
            "CAN_FD.Blocksize" | "CAN.Blocksize" => {
                if let Ok(v) = val.parse::<u8>(){
                    cfg.block_size = v;
                }
            }
            "CAN_FD.CANFrameFillerByte" | "CAN.CANFrameFillerByte" => {
                if let Some(b) = parse_hex_or_dec(val) {
                    cfg.filler_byte = (b & 0xFF) as u8;
                }
            }
            _ => {}
        }
    }
}
fn parse_hex_or_dec(s: &str) -> Option<u32> {
    let trimmed = s.trim();
    if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).ok()
    } else {
        trimmed.parse::<u32>().ok()
    }
}

fn parse_u32_flex(text: &str) -> Option<u32> {
    let trimmed = text.trim();
    if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).ok()
    } else {
        trimmed
            .parse::<u32>()
            .ok()
            .or_else(|| u32::from_str_radix(trimmed, 16).ok())
    }
}

fn parse_u16_flex(text: &str) -> Option<u16> {
    let trimmed = text.trim();
    if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
        u16::from_str_radix(hex, 16).ok()
    } else {
        trimmed
            .parse::<u16>()
            .ok()
            .or_else(|| u16::from_str_radix(trimmed, 16).ok())
    }
}

fn node_inner_text(node: &roxmltree::Node) -> Option<String> {
    node.descendants()
        .find(|n| n.has_tag_name("TUV"))
        .and_then(|n| n.text())
        .or_else(|| node.text())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn extract_dtc_number(node: &roxmltree::Node) -> Option<u32> {
    let text = node
        .attribute("dtcnumber")
        .or_else(|| node.attribute("number"))
        .or_else(|| {
            node.descendants()
                .find(|n| {
                    n.has_tag_name("DTCNUMBER") || n.has_tag_name("DTCDISPLAYID")
                })
                .and_then(|n| n.text().map(|t| t.trim()))
        });
    let text = text?;
    parse_u32_flex(text)
}

fn extract_dtc_display_code(node: &roxmltree::Node) -> Option<String> {
    node.attribute("displaycode")
        .map(|s| s.to_string())
        .or_else(|| {
            node.descendants()
                .find(|n| n.has_tag_name("DISPLAYCODE"))
                .and_then(|n| n.text().map(|t| t.trim().to_string()))
        })
        .filter(|s| !s.is_empty())
}

fn extract_dtc_description(node: &roxmltree::Node) -> String {
    for tag in ["QUAL", "NAME", "TEXT", "LONGNAME"] {
        if let Some(text) = node
            .children()
            .find(|c| c.has_tag_name(tag))
            .and_then(|c| node_inner_text(&c))
        {
            return text;
        }
    }
    String::new()
}

fn extract_dtc_snapshot_dids(node: &roxmltree::Node) -> Vec<u16> {
    node.children()
        .filter(|c| c.has_tag_name("DID"))
        .filter_map(|n| {
            n.attribute("did")
                .or_else(|| n.attribute("id"))
                .and_then(|text| parse_u16_flex(text))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_physical_and_functional_request_ids_separately() {
        let mut transport = CddTransportConfig::default();
        parse_commonstring_transport(
            "CAN_FD.ReqCanId=0x7E0\nCAN_FD.ResCanId=0x7E8\nCAN.ReqCanIdFunc=0x7DF",
            &mut transport,
        );

        assert_eq!(transport.req_can_id, 0x7E0);
        assert_eq!(transport.res_can_id, 0x7E8);
        assert_eq!(transport.func_can_id, 0x7DF);
    }

    #[test]
    fn parses_dtc_entries_from_dtc_block() {
        let xml = r#"<?xml version="1.0"?>
<CDD>
  <DTCS>
    <DTC dtcnumber="0x012313" displaycode="P0123-13">
      <NAME><TUV>Oxygen sensor circuit open</TUV></NAME>
      <DID did="0xF190"/>
    </DTC>
    <DTC dtcnumber="0xC10087">
      <QUAL><TUV>Lost communication with ECU</TUV></QUAL>
      <LONGNAME><TUV>U0100 long description</TUV></LONGNAME>
    </DTC>
    <DTC dtcnumber="xyz">
      <NAME><TUV>Invalid DTC</TUV></NAME>
    </DTC>
  </DTCS>
</CDD>"#;
        let path = std::env::temp_dir().join("pcan_uds_dtc_cdd_test_parse.xml");
        std::fs::write(&path, xml).unwrap();
        let db = CddDatabase::load_from_path(&path).unwrap();

        let entry_012313 = db.dtc_entry(0x012313).unwrap();
        assert_eq!(entry_012313.dtc_number, 0x012313);
        assert_eq!(entry_012313.display_code.as_deref(), Some("P0123-13"));
        assert_eq!(entry_012313.description, "Oxygen sensor circuit open");
        assert_eq!(entry_012313.snapshot_dids, vec![0xF190]);

        let entry_c10087 = db.dtc_entry(0xC10087).unwrap();
        assert_eq!(entry_c10087.description, "Lost communication with ECU");
        assert!(entry_c10087.display_code.is_none());
        assert!(entry_c10087.snapshot_dids.is_empty());

        assert!(db.dtc_entry(0xDEADBEEF).is_none());
        assert_eq!(db.dtcs.len(), 2);
    }

    #[test]
    fn parses_dtc_entries_from_fault_memory_block() {
        let xml = r#"<?xml version="1.0"?>
<CDD>
  <FAULTMEMORY>
    <DTC dtcnumber="0x412313">
      <TEXT><TUV>Chassis fault example</TUV></TEXT>
    </DTC>
  </FAULTMEMORY>
</CDD>"#;
        let path = std::env::temp_dir().join("pcan_uds_dtc_cdd_test_faultmem.xml");
        std::fs::write(&path, xml).unwrap();
        let db = CddDatabase::load_from_path(&path).unwrap();

        let entry = db.dtc_entry(0x412313).unwrap();
        assert_eq!(entry.description, "Chassis fault example");
        assert_eq!(db.dtcs.len(), 1);
    }

    #[test]
    fn cdd_without_dtc_nodes_loads_with_empty_dtc_table() {
        let xml = r#"<?xml version="1.0"?>
<CDD>
  <ECU qual="ENGINE">
    <COMMONSTRING>CAN_FD.ReqCanId=0x7E0</COMMONSTRING>
  </ECU>
</CDD>"#;
        let path = std::env::temp_dir().join("pcan_uds_dtc_cdd_test_nodtc.xml");
        std::fs::write(&path, xml).unwrap();
        let db = CddDatabase::load_from_path(&path).unwrap();

        assert!(db.dtcs.is_empty());
        assert_eq!(db.transport.ecu_qualifier, "ENGINE");
    }
}