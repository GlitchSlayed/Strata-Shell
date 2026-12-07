//! Bounded XPM2/XPM3 icon decoder. Returns straight-alpha pixels; callers
//! premultiply after resizing, just as for PNG icons. Invalid files are rejected.
use std::collections::HashMap;

pub fn decode(source: &[u8]) -> Option<image::RgbaImage> {
    if source.len() > 16 * 1024 * 1024 {
        return None;
    }
    let records = if source.starts_with(b"! XPM2") {
        source
            .split(|b| *b == b'\n')
            .skip(1)
            .map(|line| line.strip_suffix(b"\r").unwrap_or(line).to_vec())
            .collect()
    } else {
        c_strings(source)?
    };
    let header = std::str::from_utf8(records.first()?)
        .ok()?
        .split_whitespace()
        .take(4)
        .map(str::parse::<usize>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    if header.len() != 4 {
        return None;
    }
    let (width, height, count, cpp) = (header[0], header[1], header[2], header[3]);
    if width == 0
        || height == 0
        || width > 4096
        || height > 4096
        || count == 0
        || count > 65536
        || cpp == 0
        || cpp > 16
    {
        return None;
    }
    if records.len() < 1 + count + height {
        return None;
    }
    let mut palette = HashMap::new();
    for record in &records[1..=count] {
        let key = record.get(..cpp)?.to_vec();
        let definition = std::str::from_utf8(record.get(cpp..)?).ok()?;
        let tokens = definition.split_whitespace().collect::<Vec<_>>();
        let mut fields = HashMap::new();
        let mut i = 0;
        while i < tokens.len() {
            let kind = tokens[i];
            i += 1;
            let start = i;
            while i < tokens.len() && !matches!(tokens[i], "c" | "g" | "g4" | "m" | "s") {
                i += 1;
            }
            fields.insert(kind, tokens[start..i].join(" "));
        }
        let value = ["c", "g", "g4", "m"]
            .iter()
            .find_map(|key| fields.get(key))?;
        let rgba = color(value)?;
        if palette.insert(key, rgba).is_some() {
            return None;
        }
    }
    let mut bytes = Vec::with_capacity(width * height * 4);
    for record in &records[1 + count..1 + count + height] {
        if record.len() != width * cpp {
            return None;
        }
        for key in record.chunks_exact(cpp) {
            bytes.extend_from_slice(palette.get(key)?);
        }
    }
    image::RgbaImage::from_raw(width as u32, height as u32, bytes)
}
fn c_strings(source: &[u8]) -> Option<Vec<Vec<u8>>> {
    let mut result = Vec::new();
    let mut i = 0;
    while i < source.len() {
        if source.get(i..i + 2) == Some(b"/*") {
            i += 2;
            while source.get(i..i + 2) != Some(b"*/") {
                if i >= source.len() {
                    return None;
                }
                i += 1;
            }
            i += 2;
        } else if source.get(i..i + 2) == Some(b"//") {
            while i < source.len() && source[i] != b'\n' {
                i += 1;
            }
        } else if source[i] == b'"' {
            i += 1;
            let mut string = Vec::new();
            while *source.get(i)? != b'"' {
                let b = source[i];
                i += 1;
                if b != b'\\' {
                    string.push(b);
                    continue;
                }
                let escape = *source.get(i)?;
                i += 1;
                match escape {
                    b'\\' | b'"' | b'\'' => string.push(escape),
                    b'n' => string.push(b'\n'),
                    b'r' => string.push(b'\r'),
                    b't' => string.push(b'\t'),
                    b'\n' => {}
                    b'0'..=b'7' => {
                        let mut value = (escape - b'0') as u16;
                        for _ in 0..2 {
                            if let Some(next @ b'0'..=b'7') = source.get(i).copied() {
                                value = value * 8 + (next - b'0') as u16;
                                i += 1;
                            } else {
                                break;
                            }
                        }
                        string.push(u8::try_from(value).ok()?);
                    }
                    _ => return None,
                }
            }
            i += 1;
            result.push(string);
        } else {
            i += 1;
        }
    }
    Some(result)
}
fn normalize(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}
fn color(value: &str) -> Option<[u8; 4]> {
    if value.eq_ignore_ascii_case("None") {
        return Some([0; 4]);
    }
    if let Some(hex) = value.strip_prefix('#') {
        if ![3, 6, 9, 12].contains(&hex.len()) || !hex.is_ascii() {
            return None;
        }
        let digits = hex.len() / 3;
        let maximum = (1u32 << (digits * 4)) - 1;
        let mut rgba = [0, 0, 0, 255];
        for (i, channel) in rgba[..3].iter_mut().enumerate() {
            *channel = ((u32::from_str_radix(&hex[i * digits..(i + 1) * digits], 16).ok()? * 255
                + maximum / 2)
                / maximum) as u8;
        }
        return Some(rgba);
    }
    let name = normalize(value);
    match name.as_str() {
        "black" => return Some([0, 0, 0, 255]),
        "white" => return Some([255; 4]),
        "red" => return Some([255, 0, 0, 255]),
        "green" => return Some([0, 255, 0, 255]),
        "blue" => return Some([0, 0, 255, 255]),
        _ => {}
    }
    if let Some(number) = name
        .strip_prefix("gray")
        .or_else(|| name.strip_prefix("grey"))
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|v| *v <= 100)
    {
        let level = ((number * 255 + 50) / 100) as u8;
        return Some([level, level, level, 255]);
    }
    static NAMED: std::sync::OnceLock<HashMap<String, [u8; 4]>> = std::sync::OnceLock::new();
    NAMED
        .get_or_init(|| {
            let mut names = HashMap::new();
            if let Ok(source) = std::fs::read_to_string("/usr/share/X11/rgb.txt") {
                for line in source.lines() {
                    let mut tokens = line.split_whitespace();
                    let mut parse = || tokens.next().and_then(|v| v.parse::<u8>().ok());
                    if let (Some(r), Some(g), Some(b)) = (parse(), parse(), parse()) {
                        names.insert(
                            normalize(&tokens.collect::<Vec<_>>().join(" ")),
                            [r, g, b, 255],
                        );
                    }
                }
            }
            names
        })
        .get(&name)
        .copied()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decodes_c_array_transparency_and_multichar_symbols() {
        let image=decode(br##"/* XPM \" ignored */ static char * icon[]={"2 1 2 2", "aa c #123", " b c None", "aa b"};"##).unwrap();
        assert_eq!(image.dimensions(), (2, 1));
        assert_eq!(image.into_raw(), vec![17, 34, 51, 255, 0, 0, 0, 0]);
    }
    #[test]
    fn decodes_plain_xpm_and_gray_fallback() {
        let image = decode(b"! XPM2\n2 1 2 1\na g gray50\nb c #FFFF00008080\nab\n").unwrap();
        assert_eq!(image.into_raw(), vec![128, 128, 128, 255, 255, 0, 128, 255]);
    }
    #[test]
    fn rejects_truncation_unknown_pixels_and_oversized_images() {
        for input in [
            b"\"999999 1 1 1\"".as_slice(),
            b"\"1 1 1 1\" \"a c red\" \"b\"",
            b"\"1 1 1 1\" \"a c red\"",
            b"\"1 1 1 1",
        ] {
            assert!(decode(input).is_none());
        }
    }
    #[test]
    fn preserves_escaped_pixel_symbols() {
        assert_eq!(
            decode(br#""1 1 1 1", "\\ c blue", "\\""#)
                .unwrap()
                .into_raw(),
            vec![0, 0, 255, 255]
        );
    }
}
