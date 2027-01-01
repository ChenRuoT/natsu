//! Word 97–2003 [MS-DOC], Retrieving Text. Follow the main
//! story's character positions, never scan the container for strings:
//! other streams and unused extents can contain old revisions or macros.
use super::*;

fn number<const N: usize>(data: &[u8], at: usize) -> Result<[u8; N]> {
    data.get(at..at + N)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(invalid)
}

fn long(data: &[u8], at: usize) -> Result<usize> {
    Ok(u32::from_le_bytes(number(data, at)?) as usize)
}

pub(super) fn read(bytes: &[u8]) -> Result<Content> {
    let mut doc = cfb::CompoundFile::open(Cursor::new(bytes)).map_err(|_| invalid())?;
    if doc.is_stream("EncryptedPackage") {
        return Err(encrypted());
    }
    let mut stream = |name: &str| {
        let mut data = Vec::new();
        doc.open_stream(name)
            .map_err(|_| invalid())?
            .take((32 * MIB + 1) as u64)
            .read_to_end(&mut data)
            .map_err(|_| invalid())?;
        if data.len() > 32 * MIB {
            return Err(limit());
        }
        Ok(data)
    };
    let main = stream("WordDocument")?;
    if number::<2>(&main, 0)? != [0xec, 0xa5] || u16::from_le_bytes(number(&main, 2)?) < 0xc1 {
        return Err(invalid());
    }
    let flags = u16::from_le_bytes(number(&main, 10)?);
    if flags & 0x8100 != 0 {
        return Err(encrypted());
    }
    let table = stream(if flags & 0x200 == 0 {
        "0Table"
    } else {
        "1Table"
    })?;
    let chars = long(&main, 76)?; // FibRgLw97.ccpText
    if chars > MIB {
        return Err(limit());
    }
    let offset = long(&main, 418)?; // FibRgFcLcb97.fcClx
    let mut clx = table
        .get(offset..offset + long(&main, 422)?)
        .ok_or_else(invalid)?;
    while clx.first() == Some(&1) {
        let len = u16::from_le_bytes(number(clx, 1)?) as usize;
        clx = clx.get(3 + len..).ok_or_else(invalid)?;
    }
    let len = long(clx, 1)?;
    if clx[0] != 2 || len < 16 || !(len - 4).is_multiple_of(12) {
        return Err(invalid());
    }
    let pieces = clx.get(5..5 + len).ok_or_else(invalid)?;
    let count = (len - 4) / 12;
    let mut units = Vec::<u16>::new();
    for i in 0..count {
        if units.len() == chars {
            break;
        }
        let start = long(pieces, 4 * i)?;
        let end = long(pieces, 4 * i + 4)?.min(chars);
        if start != units.len() || end <= start {
            return Err(invalid());
        }
        let fc = long(pieces, 4 * (count + 1) + 8 * i + 2)?;
        let at = fc & 0x3fff_ffff;
        if fc & 0x4000_0000 == 0 {
            let slice = main.get(at..at + 2 * (end - start)).ok_or_else(invalid)?;
            units.extend(
                slice
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .copied()
                    .map(u16::from_le_bytes),
            );
        } else {
            let slice = main
                .get(at / 2..at / 2 + (end - start))
                .ok_or_else(invalid)?;
            units.extend(
                encoding_rs::WINDOWS_1252
                    .decode_without_bom_handling(slice)
                    .0
                    .encode_utf16(),
            );
        }
    }
    if units.len() != chars {
        return Err(invalid());
    }
    let mut text = String::new();
    let mut field = Vec::new();
    let mut hidden = 0usize;
    for ch in String::from_utf16_lossy(&units).chars() {
        match ch {
            '\x13' => {
                field.push(true);
                hidden += 1;
            }
            '\x14' => {
                if let Some(instruction) = field.last_mut()
                    && *instruction
                {
                    *instruction = false;
                    hidden -= 1;
                }
            }
            '\x15' => {
                if field.pop() == Some(true) {
                    hidden -= 1;
                }
            }
            _ if hidden != 0 => (),
            '\r' | '\x0b' | '\x0c' => text.push('\n'),
            '\x07' | '\t' => text.push_str("    "),
            _ if !ch.is_control() => text.push(ch),
            _ => (),
        }
    }
    if text.trim().is_empty() {
        return Err(invalid());
    }
    let mut content = Content::default();
    for line in text.lines() {
        if line.len() > 64 * 1024 || content.rows.len() >= 25_000 {
            return Err(limit());
        }
        content.rows.push(Row::Paragraph(Paragraph {
            text: line.into(),
            ..Default::default()
        }));
    }
    Ok(content)
}
