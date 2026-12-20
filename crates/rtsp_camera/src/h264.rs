//! Just enough H.264 to describe and packetize an encoder's output.

const NAL_SPS: u8 = 7;
const NAL_PPS: u8 = 8;
const NAL_AUD: u8 = 9;

/// The type of a NAL unit, from its header byte.
fn nal_type(nal: &[u8]) -> u8 {
    nal.first().map_or(0, |byte| byte & 0x1F)
}

/// Splits an Annex B buffer (start codes of three or four bytes) into NAL
/// units, without the start codes or the zero padding between units.
pub fn split_annex_b(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut index = 0;
    while index + 3 <= data.len() {
        if data[index + 2] > 1 {
            index += 3;
        } else if data[index..index + 3] == [0, 0, 1] {
            starts.push(index);
            index += 3;
        } else {
            index += 1;
        }
    }
    starts
        .iter()
        .enumerate()
        .filter_map(|(position, &start)| {
            let end = starts.get(position + 1).copied().unwrap_or(data.len());
            let mut nal = &data[start + 3..end];
            while let [rest @ .., 0] = nal {
                nal = rest;
            }
            (!nal.is_empty()).then_some(nal)
        })
        .collect()
}

/// The parameter sets a decoder needs before the first picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParameterSets {
    /// Sequence parameter set, without a start code.
    pub sps: Vec<u8>,
    /// Picture parameter set, without a start code.
    pub pps: Vec<u8>,
}

impl ParameterSets {
    /// Finds both sets in an encoder's codec configuration buffer.
    pub fn from_annex_b(data: &[u8]) -> Option<Self> {
        let nals = split_annex_b(data);
        let find = |wanted| nals.iter().find(|nal| nal_type(nal) == wanted);
        let sps = find(NAL_SPS)?.to_vec();
        let pps = find(NAL_PPS)?.to_vec();
        (sps.len() >= 4).then_some(Self { sps, pps })
    }

    /// `profile-level-id` for the SDP: profile, constraints and level.
    pub fn profile_level_id(&self) -> String {
        self.sps[1..4].iter().map(|b| format!("{b:02X}")).collect()
    }
}

/// The NAL units of one picture that go on the wire: everything but
/// delimiters and parameter sets, which are sent from [`ParameterSets`].
pub fn picture_nals(access_unit: &[u8]) -> Vec<Vec<u8>> {
    split_annex_b(access_unit)
        .into_iter()
        .filter(|nal| !matches!(nal_type(nal), NAL_SPS | NAL_PPS | NAL_AUD))
        .map(<[u8]>::to_vec)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_both_start_code_lengths_and_drops_padding() {
        let data = [
            0, 0, 0, 1, 0x67, 1, 2, 3, 0, 0, 0, 1, 0x68, 9, 0, 0, 1, 0x65, 5, 0, 0,
        ];
        let nals = split_annex_b(&data);
        assert_eq!(nals, [&[0x67, 1, 2, 3][..], &[0x68, 9], &[0x65, 5]]);
        let sets = ParameterSets::from_annex_b(&data).unwrap();
        assert_eq!(sets.profile_level_id(), "010203");
        assert_eq!(picture_nals(&data), [vec![0x65, 5]]);
    }

    #[test]
    fn no_parameter_sets_without_a_pps() {
        assert!(ParameterSets::from_annex_b(&[0, 0, 1, 0x67, 1, 2, 3]).is_none());
        assert!(split_annex_b(&[]).is_empty());
    }
}
