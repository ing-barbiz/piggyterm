//! Registers as numbers, and back.

use super::{Format, WordOrder};

impl Format {
    /// How many registers a value takes.
    pub fn width(self) -> usize {
        if matches!(self, Self::Uint32 | Self::Int32 | Self::Float32) { 2 } else { 1 }
    }

    /// `None` when a 32-bit value lacks its second register.
    pub fn show(self, words: &[u16], order: WordOrder) -> Option<String> {
        if let [word] = *words {
            return match self {
                Self::Uint16 => Some(word.to_string()),
                Self::Int16 => Some((word as i16).to_string()),
                Self::Binary => {
                    let [a, b] = word.to_be_bytes();
                    Some(format!("{:04b} {:04b} {:04b} {:04b}", a >> 4, a & 15, b >> 4, b & 15))
                }
                _ => None,
            };
        }
        let [high, low] = ordered([words[0], words[1]], order);
        let value = u32::from(high) << 16 | u32::from(low);
        Some(match self {
            Self::Float32 => format!("{:?}", f32::from_bits(value)),
            Self::Int32 => (value as i32).to_string(),
            _ => value.to_string(),
        })
    }

    /// Reads what the user typed. Integers can also be hexadecimal, such as 0x1F.
    pub fn parse(self, text: &str, order: WordOrder) -> Option<Vec<u16>> {
        let text = text.trim();
        let hex = text.strip_prefix("0x").or(text.strip_prefix("0X")).filter(|h| !h.starts_with('+'));
        let hex = |digits: usize| hex.filter(|h| h.len() <= digits).and_then(|h| u32::from_str_radix(h, 16).ok());
        let short = match self {
            Self::Uint16 => hex(4).map(|v| v as u16).or(text.parse().ok()),
            Self::Int16 => hex(4).map(|v| v as u16).or(text.parse::<i16>().ok().map(|v| v as u16)),
            Self::Binary => {
                let digits: String = text.strip_prefix("0b").unwrap_or(text).split_whitespace().collect();
                let valid = digits.len() <= 16 && digits.chars().all(|c| matches!(c, '0' | '1'));
                valid.then(|| u16::from_str_radix(&digits, 2).ok()).flatten()
            }
            _ => None,
        };
        if self.width() == 1 {
            return short.map(|v| vec![v]);
        }
        let value = match self {
            Self::Float32 => text.replace(',', ".").parse().ok().filter(|v: &f32| v.is_finite()).map(f32::to_bits),
            Self::Int32 => hex(8).or(text.parse::<i32>().ok().map(|v| v as u32)),
            _ => hex(8).or(text.parse().ok()),
        }?;
        Some(ordered([(value >> 16) as u16, value as u16], order).to_vec())
    }
}

fn ordered([a, b]: [u16; 2], order: WordOrder) -> [u16; 2] {
    if order == WordOrder::HighFirst { [a, b] } else { [b, a] }
}

#[cfg(test)]
mod tests {
    use super::*;
    use WordOrder::{HighFirst, LowFirst};

    #[test]
    fn values_can_be_shown_and_typed_back() {
        for (format, order, words, text) in [
            (Format::Uint16, HighFirst, &[65535][..], "65535"),
            (Format::Int16, HighFirst, &[65535], "-1"),
            (Format::Binary, HighFirst, &[0x05DC], "0000 0101 1101 1100"),
            (Format::Uint32, HighFirst, &[1, 2], "65538"),
            (Format::Uint32, LowFirst, &[2, 1], "65538"),
            (Format::Int32, HighFirst, &[0xFFFF, 0xFFFE], "-2"),
            (Format::Float32, HighFirst, &[0x41BB, 0x3333], "23.4"),
            (Format::Float32, LowFirst, &[0x3333, 0x41BB], "23.4"),
        ] {
            assert_eq!(format.show(words, order).as_deref(), Some(text), "{format:?}");
            assert_eq!(format.parse(text, order).as_deref(), Some(words), "{format:?}");
        }
        assert_eq!(Format::Float32.show(&[1], HighFirst), None);
    }

    #[test]
    fn only_valid_values_are_accepted() {
        let parse = |format: Format, text| format.parse(text, HighFirst);
        assert_eq!(parse(Format::Uint16, " 0x1F "), Some(vec![31]));
        assert_eq!(parse(Format::Int32, "0xFFFFFFFF"), Some(vec![0xFFFF, 0xFFFF]));
        assert_eq!(parse(Format::Float32, "23,4"), Some(vec![0x41BB, 0x3333]));
        for (format, text) in [
            (Format::Uint16, "65536"),
            (Format::Uint16, "-1"),
            (Format::Uint16, "0x10000"),
            (Format::Uint16, "0x+1"),
            (Format::Int16, "32768"),
            (Format::Binary, "12"),
            (Format::Binary, ""),
            (Format::Float32, "1e99"),
            (Format::Float32, "warm"),
            (Format::Uint32, ""),
        ] {
            assert_eq!(parse(format, text), None, "{format:?} {text}");
        }
    }
}
