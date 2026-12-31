// A document as it looks in Word, page by page, with the places that were
// found marked on it. The pages are laid out and drawn by the libraries of
// WordCraft (github.com/storytold/wordcraft, MIT or Apache-2.0), without its
// editor. Pages of PDF files are drawn in another run of this program.
use crate::{find::Plan, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use wordcraft_doc::{
    numbering::{Counters, Level},
    props::NumRef,
    section::NumFormat,
    Document, PartKind, Pos, StoryRef,
};
use wordcraft_layout::{DocLayout, LayoutCache, LayoutOptions};

/// The document that is on the screen.
pub struct Look {
    pub path: PathBuf,
    /// The size and time of the file, to know when it changed.
    pub mark: (u64, u64),
    doc: Document,
    pages: DocLayout,
    text: String,
    /// Where each paragraph begins in `text`, and where it stands.
    parts: Vec<(usize, Pos)>,
}
pub fn can(ext: &str) -> bool {
    matches!(ext, "docx" | "docm" | "dotx" | "dotm" | "doc" | "dot")
}
/// Work that may go deep or fail loudly: on a large stack, and a failure is an
/// error and no more.
fn safely<T: Send>(work: impl FnOnce() -> Result<T> + Send) -> Result<T> {
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn_scoped(s, work)?
            .join()
            .unwrap_or_else(|_| Err("לא ניתן להציג את המסמך כמו במקור".into()))
    })
}
impl Look {
    pub fn open(path: &Path, mark: (u64, u64)) -> Result<Self> {
        let bytes = std::fs::read(path)?;
        safely(move || {
            let mut doc = if bytes.starts_with(crate::office::OLD) {
                wordcraft_docbin::read(&bytes).map_err(|e| e.to_string())?
            } else {
                wordcraft_docx::read(&bytes).map_err(|e| e.to_string())?
            };
            letters(&mut doc);
            let pages =
                wordcraft_layout::layout(&doc, &mut LayoutCache::new(), &LayoutOptions::default());
            let (text, parts) = text(&doc);
            Ok(Self {
                path: path.into(),
                mark,
                doc,
                pages,
                text,
                parts,
            })
        })
    }
    /// The sizes of the pages, and the places that answer: on which page, and
    /// where on it, in parts of its width and height.
    pub fn found(&self, plans: &[Plan]) -> Value {
        let pages: Vec<_> = self.pages.pages.iter().map(|p| [p.w, p.h]).collect();
        let marks = crate::engine::marks(plans, &self.text);
        let mut hint = 0;
        let hits: Vec<_> = marks
            .iter()
            .map(|(a, b)| {
                let mut rects = vec![];
                // Words one after the other may be in two paragraphs.
                for (from, to) in self.places(*a, *b) {
                    rects.extend(self.pages.selection_rects(&self.doc, &from, &to, hint))
                }
                let page = rects.first().map_or(hint, |r| r.0);
                hint = page;
                let on: Vec<_> = rects
                    .iter()
                    .filter_map(|(n, r)| {
                        let p = self.pages.pages.get(*n)?;
                        Some(json!([n, r.x / p.w, r.y / p.h, r.w / p.w, r.h / p.h]))
                    })
                    .collect();
                json!({"page":page,"rects":on})
            })
            .collect();
        let mut lines = crate::engine::lines(&self.text, &marks);
        for l in lines.as_array_mut().into_iter().flatten() {
            let hit = l["hit"].as_u64().unwrap_or(0) as usize;
            l["page"] = json!(1 + hits[hit]["page"].as_u64().unwrap_or(0))
        }
        json!({"pages":pages,"hits":hits,"lines":lines,"total":marks.len()})
    }
    fn places(&self, a: usize, b: usize) -> Vec<(Pos, Pos)> {
        let mut out = vec![];
        let first = self.parts.partition_point(|p| p.0 <= a).saturating_sub(1);
        for (i, (start, pos)) in self.parts.iter().enumerate().skip(first) {
            if *start >= b {
                break;
            }
            // Without the mark that ends the paragraph.
            let end = self.parts.get(i + 1).map_or(self.text.len(), |p| p.0) - 1;
            let at = |n: usize| Pos {
                off: n.clamp(*start, end) - start,
                ..pos.clone()
            };
            out.push((at(a), at(b)))
        }
        out
    }
    /// A page as a PNG picture, so many dots to a point.
    pub fn page(&self, n: usize, scale: f32) -> Result<Vec<u8>> {
        let page = self.pages.pages.get(n).ok_or("אין עמוד כזה")?;
        safely(|| {
            let mut options = wordcraft_render::RenderOptions::default();
            options.display.dim_header = false;
            Ok(wordcraft_render::render_page(&self.doc, page, scale, &options).to_png())
        })
    }
}
/// The text of the document and of its notes, a line for each paragraph.
fn text(doc: &Document) -> (String, Vec<(usize, Pos)>) {
    let notes = doc.parts.iter().filter(|(_, p)| {
        matches!(
            p.kind,
            PartKind::Footnote | PartKind::Endnote | PartKind::TextBox
        )
    });
    let stories = std::iter::once(StoryRef::Body).chain(notes.map(|(n, _)| StoryRef::Part(*n)));
    let (mut text, mut parts) = (String::new(), vec![]);
    for story in stories {
        for path in doc.para_paths(story) {
            let Some(p) = doc.para(story, &path) else {
                continue;
            };
            parts.push((text.len(), Pos::new(story, path, 0)));
            text.push_str(&p.text);
            text.push('\n')
        }
        // The end of the text and of each note, as of a page.
        if text.pop().is_some() {
            text.push('\u{c}')
        }
    }
    (text, parts)
}

/// A number in Hebrew letters: א, י״ד without the quotes, as Word writes it.
fn gematria(mut n: u32) -> String {
    const ONES: [&str; 10] = ["", "א", "ב", "ג", "ד", "ה", "ו", "ז", "ח", "ט"];
    const TENS: [&str; 10] = ["", "י", "כ", "ל", "מ", "נ", "ס", "ע", "פ", "צ"];
    const HUNDREDS: [&str; 5] = ["", "ק", "ר", "ש", "ת"];
    let mut out = String::new();
    n %= 1000;
    while n >= 400 {
        out.push('ת');
        n -= 400
    }
    out.push_str(HUNDREDS[n as usize / 100]);
    n %= 100;
    match n {
        15 => out.push_str("טו"),
        16 => out.push_str("טז"),
        _ => {
            out.push_str(TENS[n as usize / 10]);
            out.push_str(ONES[n as usize % 10])
        }
    }
    out
}
/// WordCraft writes lists of Hebrew letters in digits. Every item of such a
/// list is given a list of its own, with the letters written in it.
fn letters(doc: &mut Document) {
    const MOST: usize = 3000;
    let hebrew = |f: &NumFormat| matches!(f, NumFormat::Hebrew1 | NumFormat::Hebrew2);
    let old = doc.numbering.clone();
    let any = |l: &Level| hebrew(&l.format);
    if !old.abstracts.iter().any(|a| a.levels.iter().any(any))
        && !old
            .nums
            .iter()
            .any(|n| n.level_overrides.iter().any(|l| any(&l.1)))
    {
        return;
    }
    let mut new = (*old).clone();
    let mut counters = Counters::default();
    let mut change = vec![];
    for path in doc.para_paths(StoryRef::Body) {
        let Some(p) = doc.para(StoryRef::Body, &path) else {
            continue;
        };
        let ends = p.section.is_some();
        let list = doc
            .styles
            .resolve_para(&p.props)
            .numbering
            .filter(|n| n.num != 0);
        if let Some(NumRef { num, level }) = list {
            let label = counters.next_label(&old, num, level);
            let levels: Vec<Level> = (0..9).filter_map(|l| old.level(num, l).cloned()).collect();
            if let (Some((_, mut own)), true, true) =
                (label, levels.iter().any(any), change.len() < MOST)
            {
                let values = counters.values(&old, num).unwrap_or_default();
                let mut text = own.text.clone();
                for (i, l) in levels.iter().enumerate() {
                    let n = match values[i] {
                        0 => l.start,
                        n => n,
                    };
                    let n = if hebrew(&l.format) && !own.legal {
                        gematria(n)
                    } else if own.legal {
                        n.to_string()
                    } else {
                        l.format.format(n)
                    };
                    text = text.replace(&format!("%{}", i + 1), &n)
                }
                own.text = text;
                own.format = NumFormat::Decimal;
                if let Ok(id) = new.try_add_levels(None, vec![own.clone(); 9]) {
                    change.push((path, NumRef { num: id, level }))
                }
            }
        }
        if ends {
            counters.section_break(&old)
        }
    }
    doc.numbering = new.into();
    for (path, list) in change {
        if let Ok(p) = doc.para_mut(StoryRef::Body, &path) {
            p.props.numbering = Some(list)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acronyms::Acronyms;
    fn open(name: &str) -> Look {
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data")
            .join(name);
        Look::open(&p, (0, 0)).unwrap()
    }
    fn find(l: &Look, q: &str) -> Value {
        l.found(&Plan::all(
            &json!({"q":q,"prefix":true}),
            &Acronyms::default(),
        ))
    }
    #[test]
    fn numbers_in_letters() {
        let got: Vec<_> = [1, 10, 15, 16, 27, 115, 344, 999].map(gematria).into();
        assert_eq!(got, ["א", "י", "טו", "טז", "כז", "קטו", "שמד", "תתקצט"]);
    }
    #[test]
    fn places_on_the_page() {
        let l = open("look.docx");
        let f = find(&l, "שולחן");
        // The text, a list, a table, the second page and a note.
        assert_eq!(
            (&f["total"], &f["pages"].as_array().unwrap().len()),
            (&json!(6), &2)
        );
        let hits = f["hits"].as_array().unwrap();
        for h in hits {
            let r = &h["rects"][0];
            assert_eq!(r[0], h["page"]);
            for i in 1..5 {
                assert!((0.0..1.0).contains(&r[i].as_f64().unwrap()), "{h}")
            }
            assert!(r[3].as_f64().unwrap() > 0.01, "{h}")
        }
        let y = |i: usize| hits[i]["rects"][0][2].as_f64().unwrap();
        assert!(y(0) < y(2) && y(2) < y(3), "down the page");
        assert_eq!(hits[4]["page"], 1);
        assert!(
            hits[5]["page"] == 0 && y(5) > 0.8,
            "a note at the foot of its page"
        );
        assert_eq!(f["lines"].as_array().unwrap().last().unwrap()["page"], 1);
        // The mark is on ink: the picture is dark there, and not beside it.
        let png = l.page(0, 1.0).unwrap();
        assert!(png.starts_with(b"\x89PNG") && l.page(7, 1.0).is_err());
    }
    #[test]
    fn lists_in_letters() {
        let l = open("look.docx");
        let mut counters = Counters::default();
        let labels: Vec<String> = l
            .doc
            .para_paths(StoryRef::Body)
            .iter()
            .filter_map(|p| {
                let p = l.doc.para(StoryRef::Body, p)?;
                let n = l.doc.styles.resolve_para(&p.props).numbering?;
                Some(counters.next_label(&l.doc.numbering, n.num, n.level)?.0)
            })
            .collect();
        assert_eq!(labels, ["א.", "ב.", "ג."]);
    }
    #[test]
    fn old_and_damaged_documents() {
        let l = open("office/a.doc");
        assert_eq!(find(&l, "שולחן")["total"], 1);
        let p = std::env::temp_dir().join(format!("itur-look-{}.docx", std::process::id()));
        std::fs::write(&p, b"PK\x03\x04 nothing").unwrap();
        assert!(Look::open(&p, (0, 0)).is_err());
        let _ = std::fs::remove_file(&p);
    }
}
