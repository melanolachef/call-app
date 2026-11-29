//! What the encoder hands out is an Annex B byte stream (NAL units after
//! 00 00 01 / 00 00 00 01 start codes). This splits it, drops what WebRTC
//! must not carry and tells keyframes apart. Pure code: tested everywhere.

/// NAL unit types we care about (H.264 table 7-1).
pub const NAL_SLICE: u8 = 1;
pub const NAL_IDR: u8 = 5;
pub const NAL_SEI: u8 = 6;
pub const NAL_SPS: u8 = 7;
pub const NAL_PPS: u8 = 8;
pub const NAL_AUD: u8 = 9;
/// Filler data: AMF pads CBR streams with it; str0m would send it as is,
/// wasting bandwidth on every frame (docs/nativo/03-captura-encoder.md).
pub const NAL_FILLER: u8 = 12;

/// The NAL units of an Annex B buffer, without their start codes.
pub fn nal_units(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new(); // (start code position, payload position)
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            let code = if i > 0 && data[i - 1] == 0 { i - 1 } else { i };
            starts.push((code, i + 3));
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut units = Vec::with_capacity(starts.len());
    for (n, &(_, payload)) in starts.iter().enumerate() {
        let end = starts.get(n + 1).map_or(data.len(), |&(code, _)| code);
        if end > payload {
            units.push(&data[payload..end]);
        }
    }
    units
}

pub fn nal_type(unit: &[u8]) -> u8 {
    unit.first().map_or(0, |b| b & 0x1F)
}

/// Rebuilds the access unit without filler data and access unit delimiters
/// (useless over RTP), every unit behind a 4-byte start code.
pub fn clean_access_unit(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    for unit in nal_units(data) {
        if matches!(nal_type(unit), NAL_FILLER | NAL_AUD) {
            continue;
        }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(unit);
    }
    out
}

/// An IDR picture: a viewer can start decoding here.
pub fn is_keyframe(data: &[u8]) -> bool {
    nal_units(data).iter().any(|u| nal_type(u) == NAL_IDR)
}

/// Bytes per NAL type, for the statistics of the capture example.
pub fn bytes_by_type(data: &[u8], totals: &mut [u64; 32]) {
    for unit in nal_units(data) {
        totals[nal_type(unit) as usize] += unit.len() as u64 + 4;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // SPS, PPS, IDR slice, filler; with both start code lengths.
    const IDR_AU: &[u8] = &[
        0, 0, 0, 1, 0x67, 0x42, 0xE0, 0x1F, // SPS
        0, 0, 1, 0x68, 0xCE, 0x3C, // PPS (3-byte start code)
        0, 0, 0, 1, 0x65, 0x88, 0x84, 0x00, // IDR slice
        0, 0, 0, 1, 0x0C, 0xFF, 0xFF, 0xFF, 0x80, // filler
    ];
    const P_AU: &[u8] = &[0, 0, 0, 1, 0x09, 0xF0, 0, 0, 0, 1, 0x41, 0x9A, 0x02];

    #[test]
    fn splits_annex_b_with_both_start_codes() {
        let types: Vec<u8> = nal_units(IDR_AU).iter().map(|u| nal_type(u)).collect();
        assert_eq!(types, [NAL_SPS, NAL_PPS, NAL_IDR, NAL_FILLER]);
        assert_eq!(nal_units(IDR_AU)[1], &[0x68, 0xCE, 0x3C]);
    }

    #[test]
    fn drops_filler_and_delimiters() {
        let clean = clean_access_unit(IDR_AU);
        let types: Vec<u8> = nal_units(&clean).iter().map(|u| nal_type(u)).collect();
        assert_eq!(types, [NAL_SPS, NAL_PPS, NAL_IDR]);
        let clean = clean_access_unit(P_AU);
        assert_eq!(clean, [0, 0, 0, 1, 0x41, 0x9A, 0x02]);
    }

    #[test]
    fn tells_keyframes_apart() {
        assert!(is_keyframe(IDR_AU));
        assert!(!is_keyframe(P_AU));
        assert!(!is_keyframe(&[]));
    }

    #[test]
    fn counts_bytes_per_type() {
        let mut totals = [0u64; 32];
        bytes_by_type(IDR_AU, &mut totals);
        assert_eq!(totals[NAL_FILLER as usize], 9);
        assert_eq!(totals[NAL_IDR as usize], 8);
    }
}
