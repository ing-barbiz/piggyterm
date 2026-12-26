//! A small Modbus TCP device, for `--demo modbus` and the tests.

use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};

/// Starts it on a free port, and returns its address. It has 100 registers and 100 coils.
pub fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        let mut registers = [0; 100];
        registers[..10].copy_from_slice(&[230, 1500, 0, 65535, 0x41BB, 0x3333, 7, 42, 850, 12]);
        let mut coils = [false; 100];
        coils[1] = true;
        for stream in listener.incoming().flatten() {
            let _ = answer(stream, &mut registers, &mut coils);
        }
    });
    address
}

fn answer(mut stream: TcpStream, registers: &mut [u16; 100], coils: &mut [bool; 100]) -> io::Result<()> {
    loop {
        let mut header = [0; 7];
        stream.read_exact(&mut header)?;
        let mut pdu = vec![0; usize::from(header[5]) - 1];
        stream.read_exact(&mut pdu)?;
        let function = pdu[0];
        let address = usize::from(u16::from_be_bytes([pdu[1], pdu[2]]));
        let value = u16::from_be_bytes([pdu[3], pdu[4]]);
        // Writes of one value do not have a count.
        let count = if matches!(function, 5 | 6) { 1 } else { usize::from(value) };
        let mut reply = vec![function];
        if address + count > 100 {
            reply = vec![function | 0x80, 2];
        } else {
            match function {
                1 | 2 => {
                    let mut bytes = vec![0; count.div_ceil(8)];
                    for i in 0..count {
                        bytes[i / 8] |= u8::from(coils[address + i]) << (i % 8);
                    }
                    reply.push(bytes.len() as u8);
                    reply.extend(bytes);
                }
                3 | 4 => {
                    reply.push(count as u8 * 2);
                    reply.extend(registers[address..address + count].iter().flat_map(|r| r.to_be_bytes()));
                }
                5 => coils[address] = value != 0,
                6 => registers[address] = value,
                16 => {
                    for (register, bytes) in registers[address..].iter_mut().zip(pdu[6..].as_chunks::<2>().0) {
                        *register = u16::from_be_bytes(*bytes);
                    }
                }
                _ => reply = vec![function | 0x80, 1],
            }
            if matches!(function, 5 | 6 | 16) {
                reply.extend(&pdu[1..5]);
            }
        }
        header[5] = reply.len() as u8 + 1;
        stream.write_all(&[&header[..], &reply].concat())?;
    }
}
