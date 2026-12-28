#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DtcStatusMask(pub u8);

impl DtcStatusMask {
    pub const TEST_FAILED: u8 = 0x01;
    pub const TEST_FAILED_THIS_OPERATION_CYCLE: u8 = 0x02;
    pub const PENDING_DTC: u8 = 0x04;
    pub const CONFIRMED_DTC: u8 = 0x08;
    pub const TEST_NOT_COMPLETED_SINCE_LAST_CLEAR: u8 = 0x10;
    pub const TEST_FAILED_SINCE_LAST_CLEAR: u8 = 0x20;
    pub const TEST_NOT_COMPLETED_THIS_OPERATION_CYCLE: u8 = 0x40;
    pub const WARNING_INDICATOR_REQUESTED: u8 = 0x80;

    pub fn bits(self) -> u8 {
        self.0
    }

    pub fn test_failed(self) -> bool {
        self.0 & Self::TEST_FAILED != 0
    }

    pub fn test_failed_this_operation_cycle(self) -> bool {
        self.0 & Self::TEST_FAILED_THIS_OPERATION_CYCLE != 0
    }

    pub fn pending_dtc(self) -> bool {
        self.0 & Self::PENDING_DTC != 0
    }

    pub fn confirmed_dtc(self) -> bool {
        self.0 & Self::CONFIRMED_DTC != 0
    }

    pub fn test_not_completed_since_last_clear(self) -> bool {
        self.0 & Self::TEST_NOT_COMPLETED_SINCE_LAST_CLEAR != 0
    }

    pub fn test_failed_since_last_clear(self) -> bool {
        self.0 & Self::TEST_FAILED_SINCE_LAST_CLEAR != 0
    }

    pub fn test_not_completed_this_operation_cycle(self) -> bool {
        self.0 & Self::TEST_NOT_COMPLETED_THIS_OPERATION_CYCLE != 0
    }

    pub fn warning_indicator_requested(self) -> bool {
        self.0 & Self::WARNING_INDICATOR_REQUESTED != 0
    }

    pub fn labels(self) -> [(&'static str, bool); 8] {
        [
            ("testFailed", self.test_failed()),
            ("testFailedThisOperationCycle", self.test_failed_this_operation_cycle()),
            ("pendingDTC", self.pending_dtc()),
            ("confirmedDTC", self.confirmed_dtc()),
            ("testNotCompletedSinceLastClear", self.test_not_completed_since_last_clear()),
            ("testFailedSinceLastClear", self.test_failed_since_last_clear()),
            ("testNotCompletedThisOperationCycle", self.test_not_completed_this_operation_cycle()),
            ("warningIndicatorRequested", self.warning_indicator_requested()),
        ]
    }

    pub fn supported_labels(self, availability_mask: u8) -> [(&'static str, bool, bool); 8] {
        let bits = self.labels();
        [
            (bits[0].0, bits[0].1, availability_mask & Self::TEST_FAILED != 0),
            (bits[1].0, bits[1].1, availability_mask & Self::TEST_FAILED_THIS_OPERATION_CYCLE != 0),
            (bits[2].0, bits[2].1, availability_mask & Self::PENDING_DTC != 0),
            (bits[3].0, bits[3].1, availability_mask & Self::CONFIRMED_DTC != 0),
            (bits[4].0, bits[4].1, availability_mask & Self::TEST_NOT_COMPLETED_SINCE_LAST_CLEAR != 0),
            (bits[5].0, bits[5].1, availability_mask & Self::TEST_FAILED_SINCE_LAST_CLEAR != 0),
            (bits[6].0, bits[6].1, availability_mask & Self::TEST_NOT_COMPLETED_THIS_OPERATION_CYCLE != 0),
            (bits[7].0, bits[7].1, availability_mask & Self::WARNING_INDICATOR_REQUESTED != 0),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_mask_decodes_all_iso_14229_bits() {
        let mask = DtcStatusMask(0x09);
        assert!(mask.test_failed());
        assert!(!mask.test_failed_this_operation_cycle());
        assert!(!mask.pending_dtc());
        assert!(mask.confirmed_dtc());
        assert!(!mask.test_not_completed_since_last_clear());
        assert!(!mask.test_failed_since_last_clear());
        assert!(!mask.test_not_completed_this_operation_cycle());
        assert!(!mask.warning_indicator_requested());
    }

    #[test]
    fn status_mask_full_byte() {
        let mask = DtcStatusMask(0xFF);
        assert!(mask.test_failed());
        assert!(mask.test_failed_this_operation_cycle());
        assert!(mask.pending_dtc());
        assert!(mask.confirmed_dtc());
        assert!(mask.test_not_completed_since_last_clear());
        assert!(mask.test_failed_since_last_clear());
        assert!(mask.test_not_completed_this_operation_cycle());
        assert!(mask.warning_indicator_requested());
    }

    #[test]
    fn status_mask_empty() {
        let mask = DtcStatusMask(0x00);
        assert!(!mask.test_failed());
        assert!(!mask.warning_indicator_requested());
    }

    #[test]
    fn status_mask_labels_report_bits() {
        let mask = DtcStatusMask(0x81);
        let labels = mask.labels();
        assert_eq!(labels[0], ("testFailed", true));
        assert_eq!(labels[7], ("warningIndicatorRequested", true));
        assert!(!labels[1].1);
        assert!(!labels[2].1);
    }

    #[test]
    fn supported_labels_reflect_availability_mask() {
        let mask = DtcStatusMask(0x01);
        let supported = mask.supported_labels(0x01);
        assert_eq!(supported[0], ("testFailed", true, true));
        assert_eq!(supported[1], ("testFailedThisOperationCycle", false, false));
        assert_eq!(supported[3], ("confirmedDTC", false, false));

        let full = DtcStatusMask(0x00).supported_labels(0xFF);
        assert!(full.iter().all(|(_, _, supported)| *supported));
    }
}
