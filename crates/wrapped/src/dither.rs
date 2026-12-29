//! Shades of one colour as dots of it, the way the website draws them.

/// How much it takes for each dot of a 4 by 4 pattern to show.
const PATTERN: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

fn shows(amount: f32, column: usize, row: usize) -> bool {
    amount > (f32::from(PATTERN[row % 4][column % 4]) + 0.5) / 16.
}

/// What a place looks like: how solid it is, and how far it is on the way
/// from the first colour to the second.
#[derive(Clone, Copy, Default)]
pub struct Shade {
    pub amount: f32,
    pub second: f32,
}

/// The dots of a `columns` by `rows` grid in each of the two colours, as
/// lengths along a row: where each starts, and how long it is.
pub fn dots(
    (columns, rows): (usize, usize),
    shade: impl Fn(usize, usize) -> Shade,
) -> [Vec<(usize, usize, usize)>; 2] {
    let mut out = [Vec::new(), Vec::new()];
    for row in 0..rows {
        for column in 0..columns {
            let Shade { amount, second } = shade(column, row);
            if !shows(amount, column, row) {
                continue;
            }
            // Moved along, or the second colour would favour the first dots.
            let color = &mut out[usize::from(shows(second, column + 1, row + 2))];
            match color.last_mut() {
                Some((start, at, length)) if *at == row && *start + *length == column => {
                    *length += 1;
                }
                _ => color.push((column, row, 1)),
            }
        }
    }
    out
}

/// 0 up to `from`, 1 from `to` on, and evenly between them.
pub fn ramp(value: f32, from: f32, to: f32) -> f32 {
    ((value - from) / (to - from)).clamp(0., 1.)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(amount: f32, second: f32) -> [usize; 2] {
        dots((8, 8), |_, _| Shade { amount, second })
            .map(|color| color.iter().map(|(_, _, length)| length).sum())
    }

    #[test]
    fn a_shade_fills_its_share_of_the_grid() {
        assert_eq!(count(0., 0.), [0, 0]);
        assert_eq!(count(0.5, 0.), [32, 0]);
        assert_eq!(count(1., 0.), [64, 0]);
        assert_eq!(count(1., 0.25), [48, 16]);
        assert_eq!(count(1., 1.), [0, 64]);
    }

    #[test]
    fn neighbours_in_a_row_are_one_length() {
        let solid = |_, _| Shade {
            amount: 1.,
            second: 0.,
        };
        assert_eq!(dots((5, 2), solid)[0], [(0, 0, 5), (0, 1, 5)]);
    }
}
