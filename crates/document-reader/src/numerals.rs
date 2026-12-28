//! Numbers written with letters.

/// `A` to `Z`, then `AA`, `AB` and on: the names of a sheet's columns, which
/// lists count in as well. `index` starts at 0.
pub(crate) fn column_name(index: usize) -> String {
    let mut letters = Vec::new();
    let mut left = index + 1;
    while left > 0 {
        letters.push(char::from(b'A' + ((left - 1) % 26) as u8));
        left = (left - 1) / 26;
    }
    letters.iter().rev().collect()
}

/// The column a cell is in, from its name: 27 for `AB12`.
pub(crate) fn column_index(cell: &str) -> Option<usize> {
    let letters = cell.bytes().take_while(u8::is_ascii_alphabetic);
    // Sheets end within three letters.
    let count = letters.take(4).fold(0, |count, letter| {
        count * 26 + usize::from(letter.to_ascii_uppercase() - b'A') + 1
    });
    count.checked_sub(1)
}

/// Roman numerals in lower case. `None` past where they can be read.
pub(crate) fn roman(mut number: u64) -> Option<String> {
    const NUMERALS: [(u64, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    if !(1..4000).contains(&number) {
        return None;
    }
    let mut text = String::new();
    for (value, numeral) in NUMERALS {
        while number >= value {
            text.push_str(numeral);
            number -= value;
        }
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_continue_after_z() {
        let names = [0, 25, 26, 27, 701, 702, 16_383].map(column_name);
        assert_eq!(names, ["A", "Z", "AA", "AB", "ZZ", "AAA", "XFD"]);
        assert_eq!(names.map(|name| column_index(&name).unwrap())[6], 16_383);
        assert_eq!(column_index("ab12"), Some(27));
        assert_eq!(column_index("12"), None);
    }

    #[test]
    fn roman_numerals_subtract_and_have_an_end() {
        let numerals = [4, 9, 14, 40, 1994].map(|number| roman(number).unwrap());
        assert_eq!(numerals, ["iv", "ix", "xiv", "xl", "mcmxciv"]);
        assert_eq!([roman(0), roman(4000)], [None, None]);
    }
}
