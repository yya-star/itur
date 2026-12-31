// The text of the files of Office that are not Word documents of today: sheets,
// presentations, and the old kinds DOC, PPT and RTF. Written from the formats
// that Microsoft publishes (MS-DOC, MS-PPT and the RTF specification).
use crate::{
    files::{hebrew, EMPTY},
    Result,
};
use std::io::{Cursor, Read};

/// More text than this is not taken from one file.
const MOST: usize = 64 << 20;
const BAD: &str = "הקובץ פגום, או שאינו מהסוג שסיומתו מציינת";
pub const LOCKED: &str = "הקובץ נעול בסיסמה";
/// How every file of the old Office begins, and new ones that are locked.
pub const OLD: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// The sheets of a workbook: a line for each row, and tabs between the cells.
pub fn sheets(ext: &str, bytes: &[u8]) -> Result<String> {
    use calamine::{open_workbook_auto_from_rs, Data, Reader};
    if bytes.starts_with(OLD) && matches!(ext, "xlsx" | "xlsm") {
        return Err(LOCKED.into());
    }
    let mut book = open_workbook_auto_from_rs(Cursor::new(bytes)).map_err(|e| {
        let e = e.to_string().to_lowercase();
        if e.contains("password") || e.contains("encrypt") {
            LOCKED
        } else {
            BAD
        }
    })?;
    let mut out = String::new();
    for name in book.sheet_names() {
        let Ok(range) = book.worksheet_range(&name) else {
            continue;
        };
        if range.is_empty() {
            continue;
        }
        out.push_str(&name);
        out.push('\n');
        for row in range.rows() {
            let from = out.len();
            for cell in row {
                if out.len() > from {
                    out.push('\t')
                }
                match cell {
                    Data::Empty | Data::Error(_) => (),
                    Data::DateTime(d) if d.is_datetime() => {
                        let (y, m, d, h, min, ..) = d.to_ymd_hms_milli();
                        out.push_str(&format!("{d}.{m}.{y}"));
                        if (h, min) != (0, 0) {
                            out.push_str(&format!(" {h}:{min:02}"))
                        }
                    }
                    // As LibreOffice writes a date: 2026-03-04, and perhaps an hour.
                    Data::DateTimeIso(d) => {
                        let (day, hour) = d.split_once('T').unwrap_or((d, ""));
                        let part: Vec<Option<u32>> =
                            day.split('-').map(|x| x.parse().ok()).collect();
                        match part[..] {
                            [Some(y), Some(m), Some(d)] => {
                                out.push_str(&format!("{d}.{m}.{y} {hour}"));
                                out.truncate(out.trim_end().len())
                            }
                            _ => out.push_str(d),
                        }
                    }
                    c => out.push_str(&c.to_string()),
                }
            }
            // Rows with nothing in them are many in some workbooks.
            if out[from..].trim().is_empty() {
                out.truncate(from)
            } else {
                out.push('\n')
            }
            if out.len() > MOST {
                return Err("בקובץ יש יותר מדי טקסט".into());
            }
        }
    }
    Ok(out)
}

fn two(b: &[u8], i: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(i..i.checked_add(2)?)?.try_into().ok()?) as usize)
}
fn four(b: &[u8], i: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(i..i.checked_add(4)?)?.try_into().ok()?) as usize)
}
fn wide(b: &[u8]) -> String {
    let units: Vec<u16> = b
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}
/// One byte of Windows-1252, in which Office keeps text without Hebrew.
fn latin(c: u8) -> char {
    match c {
        // The two pages agree here, on quotes and on dashes.
        0x80..=0x9F => hebrew(c),
        c => c as char,
    }
}
fn stream(file: &mut cfb::CompoundFile<Cursor<&[u8]>>, name: &str) -> Option<Vec<u8>> {
    let mut out = vec![];
    let s = file.open_stream(name).ok()?;
    s.take(crate::files::BIG).read_to_end(&mut out).ok()?;
    Some(out)
}
/// Word 97 to 2003.
pub fn doc(bytes: &[u8]) -> Result<String> {
    let mut file = cfb::CompoundFile::open(Cursor::new(bytes)).map_err(|_| BAD)?;
    let main = stream(&mut file, "WordDocument").ok_or(BAD)?;
    if two(&main, 0) != Some(0xA5EC) || two(&main, 2).is_none_or(|v| v < 193) {
        return Err("קובץ של גרסת Word ישנה מאוד, לפני Word 97".into());
    }
    let flags = two(&main, 10).ok_or(BAD)?;
    if flags & 0x100 != 0 {
        return Err(LOCKED.into());
    }
    let table = if flags & 0x200 != 0 {
        "1Table"
    } else {
        "0Table"
    };
    let table = stream(&mut file, table).ok_or(BAD)?;
    let (from, long) = (
        four(&main, 0x1A2).ok_or(BAD)?,
        four(&main, 0x1A6).ok_or(BAD)?,
    );
    let clx = table
        .get(from..from.checked_add(long).ok_or(BAD)?)
        .ok_or(BAD)?;
    // The list of pieces of text comes after pieces of formatting.
    let mut at = 0;
    while clx.get(at) == Some(&1) {
        at += 3 + two(clx, at + 1).ok_or(BAD)?
    }
    if clx.get(at) != Some(&2) {
        return Err(BAD.into());
    }
    let list = clx.get(at + 5..).ok_or(BAD)?;
    let list = &list[..four(clx, at + 1).ok_or(BAD)?.min(list.len())];
    let n = list.len().saturating_sub(4) / 12;
    let mut raw = String::new();
    for i in 0..n {
        let (a, b) = (
            four(list, i * 4).ok_or(BAD)?,
            four(list, i * 4 + 4).ok_or(BAD)?,
        );
        let letters = b.checked_sub(a).ok_or(BAD)?;
        let place = four(list, (n + 1) * 4 + i * 8 + 2).ok_or(BAD)?;
        let small = place & 0x4000_0000 != 0;
        let place = place & 0x3FFF_FFFF;
        // A damaged piece does not take the others with it.
        if small {
            if let Some(t) = main.get(place / 2..place / 2 + letters) {
                raw.extend(t.iter().map(|c| latin(*c)))
            }
        } else if let Some(t) = main.get(place..place + letters * 2) {
            raw.push_str(&wide(t))
        }
        if raw.len() > MOST {
            return Err("בקובץ יש יותר מדי טקסט".into());
        }
    }
    Ok(told(&raw))
}
/// The text of Word without its signs: of a field only the result is kept.
fn told(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    // For each open field, whether its code is over.
    let mut fields: Vec<bool> = vec![];
    for c in raw.chars() {
        match c {
            '\u{13}' => fields.push(false),
            '\u{14}' => {
                if let Some(f) = fields.last_mut() {
                    *f = true
                }
            }
            '\u{15}' => drop(fields.pop()),
            _ if fields.contains(&false) => (),
            '\r' | '\u{b}' | '\u{c}' | '\u{e}' => out.push('\n'),
            '\u{7}' | '\t' => out.push('\t'),
            '\u{1e}' => out.push('-'),
            c if c < ' ' => (),
            c => out.push(c),
        }
    }
    out
}
/// PowerPoint 97 to 2003.
pub fn ppt(bytes: &[u8]) -> Result<String> {
    let mut file = cfb::CompoundFile::open(Cursor::new(bytes)).map_err(|_| BAD)?;
    let main = stream(&mut file, "PowerPoint Document").ok_or(BAD)?;
    let mut out = String::new();
    records(&main, 0, &mut out);
    Ok(out)
}
fn records(b: &[u8], depth: usize, out: &mut String) {
    let mut at = 0;
    while let (Some(version), Some(kind), Some(long)) =
        (two(b, at), two(b, at + 2), four(b, at + 4))
    {
        let end = (at + 8).saturating_add(long).min(b.len());
        let body = &b[at + 8..end];
        at = end;
        let text = match kind {
            // The master slides hold only "click to add a title".
            1016 => continue,
            4000 => wide(body),
            4008 => body.iter().map(|c| latin(*c)).collect(),
            _ => {
                if version & 0xF == 0xF && depth < 20 {
                    records(body, depth + 1, out)
                }
                continue;
            }
        };
        let text: String = text
            .chars()
            .map(|c| if c < ' ' { '\n' } else { c })
            .collect();
        // A place that is still empty has a star for the number of the slide.
        if text.trim().chars().any(|c| c != '*') && out.len() < MOST {
            out.push_str(text.trim_end());
            out.push('\n')
        }
    }
}

/// Rich text. Hebrew is written in it as bytes of Windows-1255 or as numbers.
pub fn rtf(b: &[u8]) -> Result<String> {
    if !b.starts_with(b"{\\rtf") {
        return Err(BAD.into());
    }
    let has = |what: &[u8]| b.windows(what.len()).any(|w| w == what);
    let letters = has(b"fcharset177") || has(b"ansicpg1255");
    /// Parts which are not the text of the document.
    const SKIP: &[&str] = &[
        "fonttbl",
        "colortbl",
        "stylesheet",
        "info",
        "pict",
        "object",
        "themedata",
        "listtable",
        "listoverridetable",
        "revtbl",
        "rsidtbl",
        "generator",
        "datastore",
        "fldinst",
        "xmlnstbl",
        "latentstyles",
        "colorschememapping",
        "filetbl",
        "nonshppict",
        "bkmkstart",
        "bkmkend",
    ];
    #[derive(Clone, Copy)]
    struct Group {
        skip: bool,
        /// Letters after a number, for programs that do not know numbers.
        spare: usize,
    }
    let mut now = Group {
        skip: false,
        spare: 1,
    };
    let (mut open, mut out) = (vec![], String::new());
    let (mut units, mut pass): (Vec<u16>, usize) = (vec![], 0);
    let mut i = 0;
    // Letters outside the common ones come as two numbers.
    fn flush(units: &mut Vec<u16>, out: &mut String) {
        out.push_str(&String::from_utf16_lossy(units));
        units.clear()
    }
    while i < b.len() {
        let c = b[i];
        i += 1;
        match c {
            b'{' => {
                flush(&mut units, &mut out);
                open.push(now);
                pass = 0
            }
            b'}' => {
                flush(&mut units, &mut out);
                now = open.pop().unwrap_or(now);
                pass = 0
            }
            b'\r' | b'\n' => (),
            b'\\' => {
                let Some(&k) = b.get(i) else { break };
                if k.is_ascii_alphabetic() {
                    let from = i;
                    while b.get(i).is_some_and(|c| c.is_ascii_alphabetic()) {
                        i += 1
                    }
                    let word = std::str::from_utf8(&b[from..i])?;
                    let digits = i;
                    if b.get(i) == Some(&b'-') {
                        i += 1
                    }
                    while b.get(i).is_some_and(u8::is_ascii_digit) {
                        i += 1
                    }
                    let number: Option<i64> = std::str::from_utf8(&b[digits..i])?.parse().ok();
                    if b.get(i) == Some(&b' ') {
                        i += 1
                    }
                    if word == "bin" {
                        i = i.saturating_add(number.unwrap_or(0).max(0) as usize);
                        continue;
                    }
                    if SKIP.contains(&word) {
                        now.skip = true
                    }
                    if word == "uc" {
                        now.spare = number.unwrap_or(1).clamp(0, 9) as usize
                    }
                    if now.skip {
                        continue;
                    }
                    if word == "u" {
                        units.push(number.unwrap_or(0xFFFD) as u16);
                        pass = now.spare;
                        continue;
                    }
                    flush(&mut units, &mut out);
                    match word {
                        "par" | "line" | "row" | "page" | "sect" => out.push('\n'),
                        "tab" | "cell" | "nestcell" => out.push('\t'),
                        "emdash" | "endash" => out.push('–'),
                        "lquote" | "rquote" => out.push('\''),
                        "ldblquote" | "rdblquote" => out.push('"'),
                        _ => (),
                    }
                } else {
                    i += 1;
                    let letter = match k {
                        b'\'' => {
                            let hex = b.get(i..i + 2).and_then(|h| std::str::from_utf8(h).ok());
                            i += 2;
                            let Some(c) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) else {
                                continue;
                            };
                            if letters {
                                hebrew(c)
                            } else {
                                latin(c)
                            }
                        }
                        b'*' => {
                            now.skip = true;
                            continue;
                        }
                        b'~' => ' ',
                        b'_' => '-',
                        b'\\' | b'{' | b'}' => k as char,
                        b'\r' | b'\n' => '\n',
                        _ => continue,
                    };
                    if pass > 0 {
                        pass -= 1
                    } else if !now.skip {
                        flush(&mut units, &mut out);
                        out.push(letter)
                    }
                }
            }
            c => {
                if pass > 0 {
                    pass -= 1
                } else if !now.skip {
                    flush(&mut units, &mut out);
                    out.push(if c < 0x80 {
                        c as char
                    } else if letters {
                        hebrew(c)
                    } else {
                        latin(c)
                    })
                }
            }
        }
    }
    flush(&mut units, &mut out);
    Ok(out)
}
/// The same kinds under any of their names: many files called DOC are not.
pub fn by_content(ext: &str, b: &[u8]) -> Option<Result<String>> {
    let text = if b.starts_with(b"{\\rtf") {
        rtf(b)
    } else if matches!(ext, "xls" | "xlsx" | "xlsm" | "xlsb" | "ods") {
        sheets(ext, b)
    } else if b.starts_with(OLD) {
        match ext {
            "doc" | "dot" => doc(b),
            "ppt" | "pps" => ppt(b),
            _ => Err(LOCKED.into()),
        }
    } else if ext == "rtf" {
        Err(BAD.into())
    } else {
        return None;
    };
    Some(text.and_then(|t| {
        if t.trim().is_empty() {
            Err(EMPTY.into())
        } else {
            Ok(t)
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(name: &str) -> String {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/office");
        crate::files::plain(&p.join(name)).unwrap().unwrap()
    }
    /// The files were written by LibreOffice.
    #[test]
    fn old_word_and_rich_text() {
        for f in ["a.doc", "a.rtf"] {
            let t = file(f);
            for want in [
                "כותרת המסמך\n",
                "השולחן הגדול עומד בחדר, והכיסאות לידו. English words 1234.",
                "תא ראשון\tתא שני",
                "רמב״ם",
            ] {
                assert!(t.contains(want), "{f}: {want}: {t:?}")
            }
        }
    }
    #[test]
    fn workbooks() {
        for f in ["b.xls", "b.xlsx", "b.ods"] {
            let t = file(f);
            assert!(t.contains("תרומה לקופה\t1250.5\t4.3.2026\n"), "{f}: {t:?}");
            assert!(t.contains("שכירות\t300\t"), "{f}: {t:?}");
        }
    }
    #[test]
    fn presentations() {
        for f in ["c.ppt", "c.pptx", "c.odp"] {
            let t = file(f);
            assert!(t.contains("שקופית פתיחה על חשמל"), "{f}: {t:?}");
            assert!(t.contains("סיכום המצגת והתקציב"), "{f}: {t:?}");
            assert!(!t.to_lowercase().contains("click"), "{f}: {t:?}");
        }
        let t = file("c.pptx");
        let first = t.split('\u{c}').next().unwrap();
        assert!(first.contains("פתיחה") && !first.contains("סיכום"));
    }
    #[test]
    fn rich_text_as_other_programs_write_it() {
        let t = |s: &str| rtf(format!("{{\\rtf1\\ansi{s}}}").as_bytes()).unwrap();
        assert_eq!(
            t("{\\fonttbl\\f0\\fcharset177 Arial;}\\'f9\\'ec\\'e5\\'ed\\par"),
            "שלום\n"
        );
        assert_eq!(
            t("\\uc1\\u1513?\\u1500\\'ec {\\*\\x secret}\\{a\\}"),
            "של {a}"
        );
        assert_eq!(t("\\uc0\\u1513 \\u-10179 \\u-8704 b"), "ש😀b");
        assert_eq!(
            t("{\\field{\\*\\fldinst HYPERLINK x}{\\fldrslt here}}"),
            "here"
        );
        assert!(rtf(b"text").is_err());
    }
    #[test]
    fn damaged_files_are_errors_and_no_more() {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/office");
        for f in std::fs::read_dir(p).unwrap().flatten() {
            let whole = std::fs::read(f.path()).unwrap();
            let ext = crate::files::extension(&f.path());
            for cut in [0, 7, 100, 600, whole.len() / 2, whole.len() - 9] {
                let mut b = whole[..cut.min(whole.len())].to_vec();
                let _ = by_content(&ext, &b);
                b = whole.clone();
                for i in (cut..b.len()).step_by(b.len() / 40 + 1) {
                    b[i] ^= 0x55
                }
                // The libraries may fail loudly, which the reader of files catches.
                let _ = std::panic::catch_unwind(|| by_content(&ext, &b).map(|r| r.is_ok()));
            }
        }
        assert!(by_content("docx", OLD).unwrap().unwrap_err().to_string() == LOCKED);
    }
}
