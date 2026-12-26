//! Modbus requests and answers, without the framing of TCP and RTU.

use super::{Block, Registers};

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Read(Block),
    WriteCoil(bool),
    /// One register uses function 6, more than one function 16.
    WriteRegisters(Vec<u16>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub unit: u8,
    pub address: u16,
    pub action: Action,
}

impl Request {
    pub fn read(block: Block) -> Self {
        Self { unit: block.unit, address: block.start, action: Action::Read(block) }
    }

    fn function(&self) -> u8 {
        match &self.action {
            Action::Read(block) => match block.registers {
                Registers::Coils => 1,
                Registers::DiscreteInputs => 2,
                Registers::Holding => 3,
                Registers::Input => 4,
            },
            Action::WriteCoil(_) => 5,
            Action::WriteRegisters(values) if values.len() == 1 => 6,
            Action::WriteRegisters(_) => 16,
        }
    }

    /// The function and its data.
    pub fn encode(&self) -> Vec<u8> {
        let mut pdu = vec![self.function()];
        pdu.extend(self.address.to_be_bytes());
        match &self.action {
            Action::Read(block) => pdu.extend(block.count.to_be_bytes()),
            Action::WriteCoil(on) => pdu.extend(if *on { [0xFF, 0] } else { [0, 0] }),
            Action::WriteRegisters(values) => {
                if values.len() > 1 {
                    pdu.extend((values.len() as u16).to_be_bytes());
                    pdu.push(values.len() as u8 * 2);
                }
                pdu.extend(values.iter().flat_map(|v| v.to_be_bytes()));
            }
        }
        pdu
    }

    /// The length of the answer, unless it is an exception.
    pub fn answer_len(&self) -> usize {
        match &self.action {
            Action::Read(block) if block.registers.is_bits() => 2 + usize::from(block.count).div_ceil(8),
            Action::Read(block) => 2 + usize::from(block.count) * 2,
            _ => 5,
        }
    }

    /// The values in an answer, or the problem the device reports. `None` if it answers something else.
    pub fn decode(&self, pdu: &[u8]) -> Option<Result<Vec<u16>, String>> {
        if let [function, code] = *pdu {
            return (function == self.function() | 0x80).then(|| Err(exception(code)));
        }
        if pdu.len() != self.answer_len() || pdu[0] != self.function() {
            return None;
        }
        let Action::Read(block) = &self.action else {
            // Writes are confirmed by repeating the address, and the value or the count.
            return (pdu[1..5] == self.encode()[1..5]).then(|| Ok(Vec::new()));
        };
        let data = &pdu[2..];
        if usize::from(pdu[1]) != data.len() {
            return None;
        }
        Some(Ok(if block.registers.is_bits() {
            (0..usize::from(block.count)).map(|i| u16::from(data[i / 8] >> (i % 8) & 1)).collect()
        } else {
            data.as_chunks().0.iter().map(|b| u16::from_be_bytes(*b)).collect()
        }))
    }
}

fn exception(code: u8) -> String {
    let name = match code {
        1 => "Function not supported by the device",
        2 => "Address not available on the device",
        3 => "Value refused by the device",
        4 => "Device failure",
        5 => "Accepted, but still in progress",
        6 => "Device busy",
        8 => "Memory error in the device",
        10 => "Gateway path not available",
        11 => "The gateway got no answer from the device",
        _ => "Unknown error",
    };
    format!("{name} (exception {code})")
}

/// The checksum of RTU frames, in the order it is sent.
pub fn crc(bytes: &[u8]) -> [u8; 2] {
    let mut crc = 0xFFFF_u16;
    for byte in bytes {
        crc ^= u16::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 { crc >> 1 ^ 0xA001 } else { crc >> 1 };
        }
    }
    crc.to_le_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(registers: Registers, start: u16, count: u16) -> Request {
        Request::read(Block { unit: 17, registers, start, count })
    }

    // The examples of the Modbus specification.
    #[test]
    fn requests_match_the_specification() {
        assert_eq!(read(Registers::Holding, 0x6B, 3).encode(), [3, 0, 0x6B, 0, 3]);
        assert_eq!(read(Registers::Coils, 0x13, 0x13).encode(), [1, 0, 0x13, 0, 0x13]);
        let write = |address, action| Request { unit: 17, address, action }.encode();
        assert_eq!(write(0xAC, Action::WriteCoil(true)), [5, 0, 0xAC, 0xFF, 0]);
        assert_eq!(write(1, Action::WriteRegisters(vec![3])), [6, 0, 1, 0, 3]);
        assert_eq!(write(1, Action::WriteRegisters(vec![10, 0x102])), [16, 0, 1, 0, 2, 4, 0, 10, 1, 2]);
    }

    #[test]
    fn answers_match_the_specification() {
        let holding = read(Registers::Holding, 0x6B, 3);
        assert_eq!(holding.decode(&[3, 6, 2, 0x2B, 0, 0, 0, 0x64]), Some(Ok(vec![555, 0, 100])));
        let coils = read(Registers::Coils, 0x13, 19).decode(&[1, 3, 0xCD, 0x6B, 5]).unwrap().unwrap();
        assert_eq!(coils, [1, 0, 1, 1, 0, 0, 1, 1, 1, 1, 0, 1, 0, 1, 1, 0, 1, 0, 1]);
        assert!(holding.decode(&[0x83, 2]).unwrap().unwrap_err().contains("exception 2"));
        // Answers to other requests.
        assert_eq!(holding.decode(&[3, 4, 0, 0, 0, 0]), None);
        assert_eq!(holding.decode(&[0x84, 2]), None);
        let write = Request { unit: 1, address: 1, action: Action::WriteRegisters(vec![1, 2]) };
        assert_eq!(write.decode(&[16, 0, 1, 0, 2]), Some(Ok(vec![])));
        assert_eq!(write.decode(&[16, 0, 9, 0, 2]), None);
    }

    #[test]
    fn crc_matches_a_known_frame() {
        assert_eq!(crc(&[1, 3, 0, 0, 0, 10]), [0xC5, 0xCD]);
    }
}
