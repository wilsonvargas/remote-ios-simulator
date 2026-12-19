//! The parts of encoding that do not depend on macOS.

const START_CODE: [u8; 4] = [0, 0, 0, 1];
const KEY_FRAME_NAL: u8 = 5;

/// The size to encode a screen at: no taller than `max_height`, with the same proportions, and even
/// because 4:2:0 video needs it. Some iPhones have an odd width.
pub fn picture_size((width, height): (usize, usize), max_height: usize) -> (usize, usize) {
    let scaled = height.min(max_height);
    let width = (width * scaled).checked_div(height).unwrap_or(0);
    (width & !1, scaled & !1)
}

/// Replaces the length in front of each NAL unit with a start code, and puts the parameter sets
/// before a key frame. Returns `None` if the lengths do not match the data.
pub fn annex_b(
    avcc: &[u8],
    length_size: usize,
    parameter_sets: &[impl AsRef<[u8]>],
) -> Option<Vec<u8>> {
    if !(1..=4).contains(&length_size) {
        return None;
    }
    let mut units = Vec::new();
    let mut rest = avcc;
    while !rest.is_empty() {
        let (length, tail) = rest.split_at_checked(length_size)?;
        let length = length
            .iter()
            .fold(0usize, |total, byte| total << 8 | usize::from(*byte));
        let (unit, tail) = tail.split_at_checked(length)?;
        units.push(unit);
        rest = tail;
    }

    let is_key_frame = units.iter().any(|unit| {
        unit.first()
            .is_some_and(|byte| byte & 0x1f == KEY_FRAME_NAL)
    });
    let mut output = Vec::with_capacity(avcc.len() + 128);
    if is_key_frame {
        for set in parameter_sets {
            output.extend(START_CODE);
            output.extend(set.as_ref());
        }
    }
    for unit in units {
        output.extend(START_CODE);
        output.extend(unit);
    }
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETS: [&[u8]; 2] = [&[0x67, 1], &[0x68, 2]];

    #[test]
    fn pictures_shrink_to_the_limit_and_are_even() {
        assert_eq!(picture_size((1206, 2622), 1600), (734, 1600));
        assert_eq!(picture_size((1179, 2556), 4000), (1178, 2556));
        assert_eq!(picture_size((0, 0), 1600), (0, 0));
    }

    #[test]
    fn key_frames_get_parameter_sets() {
        let avcc = [0, 0, 0, 2, 0x06, 9, 0, 0, 0, 3, 0x65, 7, 8];
        let expected = [
            0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68, 2, 0, 0, 0, 1, 0x06, 9, 0, 0, 0, 1, 0x65, 7, 8,
        ];
        assert_eq!(annex_b(&avcc, 4, &SETS).unwrap(), expected);
    }

    #[test]
    fn other_frames_do_not() {
        assert_eq!(
            annex_b(&[0, 2, 0x41, 7], 2, &SETS).unwrap(),
            [0, 0, 0, 1, 0x41, 7]
        );
    }

    #[test]
    fn wrong_lengths_are_rejected() {
        assert!(annex_b(&[0, 0, 0, 9, 0x41], 4, &SETS).is_none());
        assert!(annex_b(&[0, 0], 4, &SETS).is_none());
        assert!(annex_b(&[], 0, &SETS).is_none());
    }
}
