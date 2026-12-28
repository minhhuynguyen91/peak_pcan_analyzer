//! Standalone HTML report generator for CANdelaStudio Lite test sequences.
//!
//! The report is fully self-contained (inline CSS/JS, zero external
//! dependencies) and includes a summary, a per-step table with decoded
//! parameters, and an expandable raw ISO-TP frame breakdown.

use std::path::Path;

use crate::cdd::CddTransportConfig;
use crate::cdd::uds_test::{
    hex_pdu, nrc_description, uds_service_name, UdsTestResult, TestStepStatus,
};
use crate::isotp::build_isotp_tx_frames;

/// Metadata captured from the active CDD panel configuration at export time.
#[derive(Clone, Debug)]
pub struct ReportMetadata {
    pub generated_at: String,
    pub tool_version: String,
    pub channel: u8,
    pub cdd_filename: Option<String>,
    pub security_dll_filename: Option<String>,
    pub req_id: u32,
    pub resp_id: u32,
    pub func_req_id: u32,
    pub addressing: String,
    pub can_fd: bool,
    pub brs: bool,
    pub st_min_ms: u8,
    pub block_size: u8,
    pub pad_frames: bool,
    pub filler_byte: u8,
    pub tester_present_enabled: bool,
    pub tester_present_subfunction: String,
    pub tester_present_interval_ms: u32,
    pub transport: CddTransportConfig,
}

impl ReportMetadata {
    pub fn new(
        generated_at: String,
        tool_version: String,
        channel: u8,
        cdd_filename: Option<String>,
        security_dll_filename: Option<String>,
        req_id: u32,
        resp_id: u32,
        func_req_id: u32,
        addressing: String,
        can_fd: bool,
        brs: bool,
        tester_present_enabled: bool,
        tester_present_subfunction: String,
        tester_present_interval_ms: u32,
        transport: CddTransportConfig,
    ) -> Self {
        let st_min_ms = transport.st_min_ms;
        let block_size = transport.block_size;
        let pad_frames = transport.pad_frames;
        let filler_byte = transport.filler_byte;
        Self {
            generated_at,
            tool_version,
            channel,
            cdd_filename,
            security_dll_filename,
            req_id,
            resp_id,
            func_req_id,
            addressing,
            can_fd,
            brs,
            st_min_ms,
            block_size,
            pad_frames,
            filler_byte,
            tester_present_enabled,
            tester_present_subfunction,
            tester_present_interval_ms,
            transport,
        }
    }
}

pub fn export_uds_html_report(
    path: &Path,
    metadata: &ReportMetadata,
    results: &[UdsTestResult],
) -> anyhow::Result<()> {
    let html = render_uds_html_report(metadata, results);
    std::fs::write(path, html)
        .map_err(|error| anyhow::anyhow!("Failed to write HTML report to {}: {error}", path.display()))
}

pub fn render_uds_html_report(
    metadata: &ReportMetadata,
    results: &[UdsTestResult],
) -> String {
    let total = results.len();
    let passed = results.iter().filter(|result| result.is_pass()).count();
    let failed = total - passed;
    let pass_rate = if total == 0 {
        0.0
    } else {
        passed as f64 / total as f64 * 100.0
    };
    let duration_ms: f64 = results.iter().map(|result| result.duration_ms).sum();

    let mut html = String::new();
    html.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n");
    html.push_str("<meta charset=\"utf-8\">\n");
    html.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    html.push_str(&format!(
        "<title>CANdelaStudio Lite UDS Test Report - {}</title>\n",
        escape_html(&metadata.generated_at)
    ));
    html.push_str(
        r#"<style>
:root { color-scheme: dark; --bg:#0f141b; --panel:#17202b; --panel2:#1d2836; --text:#e6edf3; --muted:#93a1b1; --pass:#2ea043; --fail:#d1242f; --warn:#bf8700; --info:#1f6feb; --border:#2b3947; }
* { box-sizing: border-box; }
body { margin:0; padding:24px; background:var(--bg); color:var(--text); font:14px/1.45 -apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif; }
h1 { font-size:22px; margin:0 0 4px; }
h2 { font-size:16px; margin:24px 0 10px; }
.subtitle { color:var(--muted); margin:0 0 18px; }
.header-grid { display:grid; grid-template-columns:repeat(auto-fit,minmax(260px,1fr)); gap:8px 24px; background:var(--panel); border:1px solid var(--border); border-radius:10px; padding:16px 18px; }
.header-grid div { break-inside:avoid; }
.header-grid .k { color:var(--muted); font-size:12px; text-transform:uppercase; letter-spacing:.04em; }
.header-grid .v { font-family:ui-monospace,SFMono-Regular,Menlo,monospace; word-break:break-word; }
.cards { display:grid; grid-template-columns:repeat(auto-fit,minmax(150px,1fr)); gap:12px; margin:18px 0; }
.card { background:var(--panel); border:1px solid var(--border); border-radius:10px; padding:14px 16px; }
.card-value { font-size:26px; font-weight:700; font-family:ui-monospace,monospace; }
.card-label { color:var(--muted); font-size:12px; margin-top:2px; }
.card.pass .card-value { color:var(--pass); }
.card.fail .card-value { color:var(--fail); }
.card.warn .card-value { color:var(--warn); }
.toolbar { display:flex; flex-wrap:wrap; gap:8px; align-items:center; margin:14px 0; }
.toolbar button { background:var(--panel2); color:var(--text); border:1px solid var(--border); border-radius:6px; padding:6px 12px; cursor:pointer; }
.toolbar input { background:var(--panel2); color:var(--text); border:1px solid var(--border); border-radius:6px; padding:6px 10px; min-width:220px; }
.table-wrap { overflow:auto; border:1px solid var(--border); border-radius:10px; background:var(--panel); }
table { border-collapse:collapse; width:100%; min-width:1500px; }
th, td { border-bottom:1px solid var(--border); padding:8px 10px; text-align:left; vertical-align:top; }
th { position:sticky; top:0; background:var(--panel2); color:var(--muted); font-size:12px; text-transform:uppercase; letter-spacing:.04em; z-index:1; }
tr:nth-child(even) td { background:#1a2431; }
tr:hover td { background:#202d3d; }
.mono { font-family:ui-monospace,SFMono-Regular,Menlo,monospace; }
.hex { white-space:pre-wrap; word-break:break-word; font-family:ui-monospace,SFMono-Regular,Menlo,monospace; font-size:12px; color:#b8c7d6; }
.small { color:var(--muted); font-size:12px; }
.badge { display:inline-block; padding:2px 8px; border-radius:999px; font-size:11px; font-weight:700; letter-spacing:.04em; white-space:nowrap; }
.badge.pass { background:rgba(46,160,67,.18); color:#7ee2a8; border:1px solid rgba(46,160,67,.5); }
.badge.fail { background:rgba(209,36,47,.18); color:#ff9b9f; border:1px solid rgba(209,36,47,.5); }
.badge.timeout { background:rgba(191,135,0,.18); color:#ffd479; border:1px solid rgba(191,135,0,.5); }
.badge.error { background:rgba(224,139,24,.18); color:#ffcf8a; border:1px solid rgba(224,139,24,.5); }
details.raw { margin-top:6px; }
details.raw summary { cursor:pointer; color:var(--info); font-size:12px; }
details.raw pre { white-space:pre-wrap; word-break:break-word; background:#0b1016; border:1px solid var(--border); border-radius:6px; padding:8px; font-size:12px; margin:6px 0 0; }
.signals { font-size:12px; }
.signals div { margin:1px 0; }
.signals .k { color:var(--muted); }
.signals .v { font-family:ui-monospace,monospace; }
.statusline { font-size:12px; margin-top:4px; }
.nrc { color:#ff9b9f; }
.hidden { display:none; }
footer { margin-top:24px; color:var(--muted); font-size:12px; }
@media print { body { background:#fff; color:#000; } .card, .header-grid, .table-wrap { background:#fff; } th { background:#eee; color:#000; } tr:nth-child(even) td { background:#fff; } .badge { border:1px solid #666; } }
</style>
</head>
<body>
"#);

    html.push_str(&format!("<h1>CANdelaStudio Lite - UDS Test Report</h1>\n"));
    html.push_str(&format!(
        "<p class=\"subtitle\">Generated {} by {} v{}</p>\n",
        escape_html(&metadata.generated_at),
        escape_html("CANdelaStudio Lite"),
        escape_html(&metadata.tool_version)
    ));

    html.push_str("<section class=\"header-grid\">\n");
    header_pair(&mut html, "Generation Timestamp", &metadata.generated_at);
    header_pair(&mut html, "Tool Version", &metadata.tool_version);
    header_pair(&mut html, "Channel", &metadata.channel.to_string());
    header_pair(
        &mut html,
        "Loaded CDD",
        metadata
            .cdd_filename
            .as_deref()
            .unwrap_or("not loaded"),
    );
    header_pair(
        &mut html,
        "Security DLL / Provider",
        metadata
            .security_dll_filename
            .as_deref()
            .unwrap_or("Python callback / not loaded"),
    );
    header_pair(
        &mut html,
        "Physical Request / Response ID",
        &format!(
            "0x{:03X} / 0x{:03X}",
            metadata.req_id, metadata.resp_id
        ),
    );
    header_pair(
        &mut html,
        "Functional Request ID",
        &format!("0x{:03X}", metadata.func_req_id),
    );
    header_pair(&mut html, "Addressing Mode", &metadata.addressing);
    header_pair(
        &mut html,
        "Bus Mode",
        &if metadata.can_fd {
            "CAN FD".to_string()
        } else {
            "CAN".to_string()
        },
    );
    header_pair(
        &mut html,
        "CAN FD BRS",
        &(if metadata.brs { "Enabled" } else { "Disabled" }.to_string()),
    );
    header_pair(
        &mut html,
        "ISO-TP STmin / Block Size",
        &format!("{} ms / {}", metadata.st_min_ms, metadata.block_size),
    );
    header_pair(
        &mut html,
        "DLC Padding",
        &if metadata.pad_frames {
            format!("enabled (filler 0x{:02X})", metadata.filler_byte)
        } else {
            "disabled".to_string()
        },
    );
    header_pair(
        &mut html,
        "Tester Present",
        &if metadata.tester_present_enabled {
            format!(
                "Active (subfunction 0x{}, {} ms)",
                metadata.tester_present_subfunction, metadata.tester_present_interval_ms
            )
        } else {
            "Disabled".to_string()
        },
    );
    html.push_str("</section>\n");

    html.push_str("<section class=\"cards\">\n");
    card(&mut html, "total", total.to_string(), "Total Executed", "");
    card(&mut html, "passed", passed.to_string(), "Passed", "pass");
    card(&mut html, "failed", failed.to_string(), "Failed (NRC/Timeout/Error)", "fail");
    card(
        &mut html,
        "pass-rate",
        format!("{pass_rate:.1}%"),
        "Pass Rate",
        if pass_rate >= 99.0 { "pass" } else if pass_rate >= 50.0 { "warn" } else { "fail" },
    );
    card(
        &mut html,
        "duration",
        format!("{duration_ms:.1}"),
        "Total Execution Duration (ms)",
        "",
    );
    html.push_str("</section>\n");

    html.push_str("<section>\n");
    html.push_str("<div class=\"toolbar\">\n");
    html.push_str("<button id=\"expand-all\" type=\"button\">Expand all raw frames</button>\n");
    html.push_str("<button id=\"collapse-all\" type=\"button\">Collapse all raw frames</button>\n");
    html.push_str(
        "<input id=\"filter\" type=\"search\" placeholder=\"Filter steps by service, SID, status or NRC...\">\n",
    );
    html.push_str("</div>\n");

    html.push_str("<div class=\"table-wrap\">\n<table>\n<thead><tr>\n");
    for header in [
        "#",
        "Service Name",
        "SID / Sub-ID",
        "Request Hex PDU",
        "Response Hex PDU",
        "Latency (ms)",
        "Status",
        "Decoded Parameters / NRC Text",
        "Raw ISO-TP Frame Breakdown",
    ] {
        html.push_str(&format!("<th>{header}</th>\n"));
    }
    html.push_str("</tr></thead>\n<tbody>\n");

    for (index, result) in results.iter().enumerate() {
        let (badge_text, badge_class) = status_badge(&result.status);
        let request_hex = hex_pdu(&result.tx_pdu);
        let response_hex = result.rx_pdu.as_deref().map(hex_pdu).unwrap_or_else(|| "—".to_string());
        let decoded = result
            .decoded_signals
            .iter()
            .map(|(key, value)| {
                format!(
                    "<div><span class=\"k\">{}:</span> <span class=\"v\">{}</span></div>",
                    escape_html(key),
                    escape_html(value)
                )
            })
            .collect::<Vec<_>>()
            .join("");
        let nrc_line = match &result.status {
            TestStepStatus::FailNrc(nrc, text) => format!(
                "<div class=\"statusline nrc\">NRC 0x{nrc:02X}: {}</div>",
                escape_html(text)
            ),
            TestStepStatus::Timeout => {
                "<div class=\"statusline\">No response within the configured P2/P2* budget.</div>".to_string()
            }
            TestStepStatus::Error(message) => format!(
                "<div class=\"statusline\">Execution error: {}</div>",
                escape_html(message)
            ),
            TestStepStatus::Pass => String::new(),
        };

        let raw_frames = render_raw_frames(&result.tx_pdu, result.rx_pdu.as_deref(), &metadata.transport);
        let data_attributes = format!(
            " data-step-id=\"{}\" data-service=\"{}\" data-status=\"{}\"",
            result.step.id,
            escape_html(&result.step.service_name),
            result.status.label().to_ascii_lowercase().replace(' ', "_"),
        );

        html.push_str(&format!("<tr{data_attributes}>\n"));
        html.push_str(&format!("<td>{}</td>\n", index + 1));
        html.push_str(&format!(
            "<td>{}<div class=\"small\">{}</div></td>\n",
            escape_html(&result.step.service_name),
            escape_html(&result.step.target_label()),
        ));
        html.push_str(&format!(
            "<td class=\"mono\">{}</td>\n",
            escape_html(&result.step.sid_label())
        ));
        html.push_str(&format!(
            "<td><div class=\"hex\">{}</div><div class=\"small\" data-tx-hex=\"{}\">{} bytes</div></td>\n",
            escape_html(&hex_wrapped(&result.tx_pdu, 16)),
            escape_html(&request_hex),
            result.tx_pdu.len(),
        ));
        html.push_str(&format!(
            "<td><div class=\"hex\">{}</div><div class=\"small\" data-rx-hex=\"{}\">{} bytes</div></td>\n",
            escape_html(&hex_wrapped(result.rx_pdu.as_deref().unwrap_or(&[]), 16)),
            escape_html(&response_hex),
            result.rx_pdu.as_ref().map_or(0, Vec::len),
        ));
        html.push_str(&format!(
            "<td class=\"mono\">{:.2}</td>\n",
            result.duration_ms
        ));
        html.push_str(&format!(
            "<td><span class=\"badge {badge_class}\" data-testid=\"status-{}\">{badge_text}</span>{nrc_line}</td>\n",
            index + 1
        ));
        html.push_str(&format!("<td><div class=\"signals\">{decoded}</div></td>\n"));
        html.push_str(&format!("<td>{raw_frames}</td>\n"));
        html.push_str("</tr>\n");
    }

    if results.is_empty() {
        html.push_str("<tr><td colspan=\"9\" class=\"small\">No test steps executed.</td></tr>\n");
    }
    html.push_str("</tbody>\n</table>\n</div>\n");
    html.push_str("</section>\n");

    html.push_str("<footer>CANdelaStudio Lite report - generated locally. All traffic was routed through the live CAN/CAN-FD ISO-TP pipeline.</footer>\n");
    html.push_str(
        "<script>\n(function() {\n  var expand = document.getElementById('expand-all');\n  var collapse = document.getElementById('collapse-all');\n  var filter = document.getElementById('filter');\n  if (expand) expand.addEventListener('click', function() { document.querySelectorAll('details.raw').forEach(function(d) { d.open = true; }); });\n  if (collapse) collapse.addEventListener('click', function() { document.querySelectorAll('details.raw').forEach(function(d) { d.open = false; }); });\n  if (filter) filter.addEventListener('input', function() { var term = filter.value.toLowerCase(); document.querySelectorAll('tbody tr').forEach(function(row) { row.style.display = row.textContent.toLowerCase().indexOf(term) !== -1 ? '' : 'none'; }); });\n})();\n</script>\n");
    html.push_str("</body>\n</html>\n");
    html
}

fn header_pair(html: &mut String, key: &str, value: &str) {
    html.push_str(&format!(
        "<div><div class=\"k\">{}</div><div class=\"v\">{}</div></div>\n",
        escape_html(key),
        escape_html(value)
    ));
}

fn card(
    html: &mut String,
    test_id: &str,
    value: String,
    label: &str,
    modifier: &str,
) {
    html.push_str(&format!(
        "<div class=\"card {modifier}\"><div class=\"card-value\" data-testid=\"{test_id}\">{}</div><div class=\"card-label\">{}</div></div>\n",
        escape_html(&value),
        escape_html(label)
    ));
}

fn status_badge(status: &TestStepStatus) -> (&'static str, &'static str) {
    match status {
        TestStepStatus::Pass => ("PASS", "pass"),
        TestStepStatus::FailNrc(_, _) => ("NRC", "fail"),
        TestStepStatus::Timeout => ("TIMEOUT", "timeout"),
        TestStepStatus::Error(_) => ("ERROR", "error"),
    }
}

fn hex_wrapped(bytes: &[u8], per_line: usize) -> String {
    if bytes.is_empty() {
        return "—".to_string();
    }
    bytes
        .chunks(per_line.max(1))
        .map(hex_pdu)
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_raw_frames(
    tx_pdu: &[u8],
    rx_pdu: Option<&[u8]>,
    transport: &CddTransportConfig,
) -> String {
    let tx_frames = build_isotp_tx_frames(tx_pdu, transport);
    let rx_frames = rx_pdu.map(|pdu| build_isotp_tx_frames(pdu, transport)).unwrap_or_default();

    let render = |frames: &[Vec<u8>], direction: &str| -> String {
        if frames.is_empty() {
            return "<div class=\"small\">—</div>".to_string();
        }
        let mut out = format!("<div class=\"small\">{direction} ISO-TP frames ({}):</div>", frames.len());
        out.push_str("<details class=\"raw\"><summary>Show / hide raw frames</summary><pre>");
        for (index, frame) in frames.iter().enumerate() {
            let pci = frame.first().copied().unwrap_or(0) >> 4;
            out.push_str(&format!(
                "  [{index:03}] PCI 0x{:02X} type={} len={} data={}\n",
                frame.first().copied().unwrap_or(0),
                match pci {
                    0 => "SingleFrame",
                    1 => "FirstFrame",
                    2 => "ConsecutiveFrame",
                    3 => "FlowControl",
                    _ => "Other",
                },
                frame.len(),
                hex_pdu(frame),
            ));
        }
        out.push_str("</pre></details>");
        out
    };

    format!(
        "{}{}",
        render(&tx_frames, "Request"),
        render(&rx_frames, "Response")
    )
}

fn escape_html(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#x27;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cdd::uds_test::{UdsTestStep, UdsTestResult};

    fn result(
        _id: u64,
        sid: u8,
        name: &str,
        tx: Vec<u8>,
        rx: Option<Vec<u8>>,
        status: TestStepStatus,
    ) -> UdsTestResult {
        let step = UdsTestStep::new(name, sid, Some(0x00), None, hex_pdu(&tx), true);
        UdsTestResult {
            step,
            timestamp: "2026-12-29 12:00:00.000".to_string(),
            duration_ms: if status == TestStepStatus::Pass { 12.5 } else { 480.0 },
            tx_pdu: tx,
            rx_pdu: rx,
            status,
            decoded_signals: vec![
                ("Service".to_string(), "Test".to_string()),
                ("Outcome".to_string(), "Pass".to_string()),
            ],
        }
    }

    fn metadata() -> ReportMetadata {
        ReportMetadata::new(
            "2026-12-29 12:00:00.000".to_string(),
            "0.1.0".to_string(),
            1,
            Some("sample.cdd".to_string()),
            Some("SeedKey.dll".to_string()),
            0x7E0,
            0x7E8,
            0x7DF,
            "Physical".to_string(),
            true,
            true,
            true,
            "00".to_string(),
            1000,
            CddTransportConfig {
                use_can_fd: true,
                st_min_ms: 20,
                block_size: 8,
                pad_frames: true,
                filler_byte: 0x00,
                brs: true,
                ..Default::default()
            },
        )
    }

    fn pdu_64(prefix: &[u8]) -> Vec<u8> {
    let mut pdu = prefix.to_vec();
    let mut value = 0x40u8;
    while pdu.len() < 64 {
        pdu.push(value);
        value = value.wrapping_add(1);
    }
    pdu.truncate(64);
    pdu
}

    #[test]
    fn test_html_report_generation() {
        let pass = result(
            1,
            0x22,
            "Read VIN <script>alert(1)</script>",
            vec![0x22, 0xF1, 0x90],
            Some(pdu_64(&[0x62, 0xF1, 0x90])),
            TestStepStatus::Pass,
        );

        let denied = result(
            2,
            0x2E,
            "Write DID 0xF190",
            pdu_64(&[0x2E, 0xF1, 0x90]),
            Some(vec![0x7F, 0x2E, 0x33]),
            TestStepStatus::FailNrc(0x33, "Security Access Denied".to_string()),
        );

        let timeout = result(
            3,
            0x31,
            "Routine Control 0x01FF00",
            vec![0x31, 0x01, 0xFF, 0x00, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF],
            None,
            TestStepStatus::Timeout,
        );

        let results = vec![pass, denied, timeout];
        let _html = render_uds_html_report(&metadata(), &results);
        let path = std::env::temp_dir().join("candelastudio_lite_report_test.html");
        export_uds_html_report(&path, &metadata(), &results).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        assert!(written.starts_with("<!DOCTYPE html>"));
        assert!(written.trim_end().ends_with("</html>"));
        assert!(written.contains("<style>") && written.contains("</style>"));
        assert!(written.contains("<script>") && written.contains("</script>"));

        // Header section.
        assert!(written.contains("CANdelaStudio Lite"));
        assert!(written.contains("sample.cdd"));
        assert!(written.contains("SeedKey.dll"));
        assert!(written.contains("0x7E0 / 0x7E8"));
        assert!(written.contains("CAN FD"));
        assert!(written.contains("Tester Present"));

        // Summary cards and counts.
        assert!(written.contains("data-testid=\"total\">3<"));
        assert!(written.contains("data-testid=\"passed\">1<"));
        assert!(written.contains("data-testid=\"failed\">2<"));
        assert!(written.contains("data-testid=\"pass-rate\">33.3%<"));
        assert!(written.contains("data-testid=\"duration\""));

        // HTML escaping.
        assert!(written.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(!written.contains("<script>alert(1)</script>"));

        // All PDUs are present (compact hex in data attributes plus wrapped cells).
        assert!(written.contains("data-tx-hex=\"22 F1 90\""));
        assert!(written.contains("data-rx-hex=\"62 F1 90"));
        assert!(written.contains("data-rx-hex=\"7F 2E 33\""));
        assert!(written.contains("data-rx-hex=\"—\""));

        // NRC text and timeout status.
        assert!(written.contains("NRC 0x33: Security Access Denied"));
        assert!(written.contains("Security Access Denied"));
        assert!(written.contains("TIMEOUT"));

        // Raw ISO-TP breakdown: a 64-byte FD PDU starts with a First Frame.
        assert!(written.contains("FirstFrame"));
        assert!(written.contains("10 40"));

        // No external CDN dependencies.
        assert!(!written.contains("http://"));
        assert!(!written.contains("https://"));
    }

    #[test]
    fn test_html_report_escapes_reserved_characters() {
        let step_result = result(
            1,
            0x22,
            "A & B <tag> \"quoted\" 'single'",
            vec![0x22, 0xF1, 0x90],
            Some(vec![0x62, 0xF1, 0x90, 0xFF]),
            TestStepStatus::Pass,
        );
        let html = render_uds_html_report(&metadata(), &[step_result]);
        assert!(html.contains("A &amp; B &lt;tag&gt; &quot;quoted&quot; &#x27;single&#x27;"));
        assert!(!html.contains("A & B <tag>"));
    }

    #[test]
    fn test_html_report_empty_results() {
        let html = render_uds_html_report(&metadata(), &[]);
        assert!(html.contains("No test steps executed"));
        assert!(html.contains("data-testid=\"total\">0<"));
        assert!(html.contains("data-testid=\"pass-rate\">0.0%<"));
    }
}