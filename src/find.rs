// Searching in the index: from a query to a list of documents, best first.
//
// The index is walked here directly and not through the queries of Tantivy:
// a word stands for all the forms that answer it, each with its own weight,
// and the same rule (`Plan::meet`) says which places in a document count, for
// the list of results and for the marks in the text alike.
use crate::{
    acronyms::{Acronyms, Piece},
    hebrew::{Loose, Word},
    index::{Fields, NAMES},
    Result,
};
use serde_json::Value;
use std::{collections::HashMap, sync::LazyLock};
use tantivy::{
    postings::{Postings, SegmentPostings},
    schema::IndexRecordOption,
    DocAddress, DocId, DocSet, Searcher, SegmentReader, Term, TERMINATED,
};

/// More forms of one word than this are not looked up; the common ones are.
const FORMS: usize = 4000;

#[derive(Clone, Copy, Debug, PartialEq)]
enum How {
    /// Anywhere in the document.
    All,
    /// One after another, as they were written.
    Phrase,
    /// With no more than so many other words between each two.
    Near { gap: u32, ordered: bool },
}
#[derive(Clone, Debug)]
pub struct Plan {
    pub words: Vec<Word>,
    /// Which of the words were written in quotes together.
    quoted: Vec<std::ops::Range<usize>>,
    how: How,
    without: Vec<Plan>,
    only_names: bool,
}
/// A place of a word in a document, and how well it answers.
pub type Place = (u32, f32);

impl Plan {
    /// A plan for every way to write the query: with acronyms opened, and with
    /// words closed into an acronym. The first is the query as it was written.
    pub fn all(msg: &Value, acronyms: &Acronyms) -> Vec<Self> {
        let pieces = pieces(msg["q"].as_str().unwrap_or(""));
        let (no, yes): (Vec<_>, Vec<_>) = pieces.into_iter().partition(|p| p.no);
        let ways = |p: &[Piece]| match msg["acronyms"] == true {
            true => acronyms.ways(p),
            false => vec![p.to_vec()],
        };
        // Each thing to leave out is left out in every way it may be written.
        let mut out = vec![];
        for p in &no {
            for p in ways(std::slice::from_ref(p)).concat() {
                if !out.contains(&p) {
                    out.push(p)
                }
            }
        }
        ways(&yes)
            .into_iter()
            .map(|w| Self::new(msg, &[&w[..], &out[..]].concat()))
            .collect()
    }
    fn new(msg: &Value, pieces: &[Piece]) -> Self {
        let on = |k: &str| msg[k] == true;
        let loose = Loose {
            prefix: on("prefix"),
            spelling: on("spelling"),
            forms: on("forms"),
        };
        let (mut words, mut quoted, mut without) = (vec![], vec![], vec![]);
        for Piece { text, quote, no } in pieces {
            // What is in quotes is searched for as it is written.
            let loose = if *quote { Loose::default() } else { loose };
            let found = if text.contains('|') && !quote {
                Word::any(Word::all(text, loose)).into_iter().collect()
            } else {
                Word::all(text, loose)
            };
            if found.is_empty() {
                continue;
            }
            // Two words joined, as על־כן, stand together too.
            if *no {
                without.push(Plan {
                    words: found,
                    quoted: vec![],
                    how: How::Phrase,
                    without: vec![],
                    only_names: false,
                });
                continue;
            }
            if found.len() > 1 {
                quoted.push(words.len()..words.len() + found.len())
            }
            words.extend(found)
        }
        let how = match msg["how"].as_str() {
            Some("phrase") => How::Phrase,
            Some("near") => How::Near {
                gap: msg["gap"].as_u64().unwrap_or(5).min(200) as u32,
                ordered: on("ordered"),
            },
            _ => How::All,
        };
        Self {
            words,
            quoted,
            how,
            without,
            only_names: on("names"),
        }
    }
    /// The places which count, of those of each word, or none when the document
    /// does not answer. Places come sorted, and go out sorted.
    pub fn meet(&self, mut at: Vec<Vec<Place>>) -> Option<Vec<Vec<Place>>> {
        if self.only_names {
            at.iter_mut().for_each(|w| w.retain(|p| p.0 < NAMES))
        }
        let full = |at: &[Vec<Place>]| !at.is_empty() && at.iter().all(|w| !w.is_empty());
        if !full(&at) {
            return None;
        }
        let whole = 0..at.len();
        let phrases = if self.how == How::Phrase {
            std::slice::from_ref(&whole)
        } else {
            &self.quoted[..]
        };
        for r in phrases {
            let list = &mut at[r.clone()];
            let has = |w: &Vec<Place>, p: u32| w.binary_search_by_key(&p, |x| x.0).is_ok();
            let starts: Vec<u32> = list[0]
                .iter()
                .map(|p| p.0)
                .filter(|p| (1..list.len()).all(|i| has(&list[i], p + i as u32)))
                .collect();
            for (i, w) in list.iter_mut().enumerate() {
                w.retain(|p| {
                    p.0.checked_sub(i as u32)
                        .is_some_and(|s| starts.binary_search(&s).is_ok())
                })
            }
        }
        if let How::Near { gap, ordered } = self.how {
            if ordered {
                for i in (1..at.len()).rev() {
                    let (a, b) = at.split_at_mut(i);
                    a[i - 1].retain(|p| {
                        let k = b[0].partition_point(|q| q.0 <= p.0);
                        b[0].get(k).is_some_and(|q| q.0 - p.0 <= gap + 1)
                    })
                }
                for i in 1..at.len() {
                    let (a, b) = at.split_at_mut(i);
                    b[0].retain(|q| {
                        let k = a[i - 1].partition_point(|p| p.0 < q.0);
                        k > 0 && q.0 - a[i - 1][k - 1].0 <= gap + 1
                    })
                }
            } else {
                near(&mut at, gap + 1)
            }
        }
        full(&at).then_some(at)
    }
}
/// Keeps the places in which all words stand in one run, with no wide gap in it.
fn near(at: &mut [Vec<Place>], step: u32) {
    let mut all: Vec<(u32, usize)> = at
        .iter()
        .enumerate()
        .flat_map(|(i, w)| w.iter().map(move |p| (p.0, i)))
        .collect();
    all.sort_unstable();
    let mut good: Vec<(u32, u32)> = vec![];
    for run in all.chunk_by(|a, b| b.0 - a.0 <= step) {
        let mut seen = vec![false; at.len()];
        run.iter().for_each(|x| seen[x.1] = true);
        // A word asked for twice must stand there twice.
        let mut places: Vec<u32> = run.iter().map(|x| x.0).collect();
        places.dedup();
        if seen.iter().all(|s| *s) && places.len() >= at.len() {
            good.push((run[0].0, run[run.len() - 1].0))
        }
    }
    for w in at {
        w.retain(|p| {
            let k = good.partition_point(|g| g.1 < p.0);
            good.get(k).is_some_and(|g| g.0 <= p.0)
        })
    }
}
/// The query in pieces.
fn pieces(q: &str) -> Vec<Piece> {
    let quote = |c: char| matches!(c, '"' | '״' | '“' | '”' | '„');
    static OR: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\s*\|\s*").unwrap());
    let c: Vec<char> = OR.replace_all(q, "|").chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < c.len() {
        if c[i].is_whitespace() {
            i += 1;
            continue;
        }
        let no = matches!(c[i], '-' | '–') && c.get(i + 1).is_some_and(|x| !x.is_whitespace());
        i += no as usize;
        // A quote inside a word, as in רמב"ם, does not open or close anything.
        let close = quote(c[i])
            .then(|| {
                (i + 1..c.len())
                    .find(|j| quote(c[*j]) && c.get(j + 1).is_none_or(|x| !x.is_alphanumeric()))
            })
            .flatten();
        let (from, to, next) = match close {
            Some(j) => (i + 1, j, j + 1),
            None => {
                let j = (i..c.len()).find(|j| c[*j].is_whitespace());
                (i, j.unwrap_or(c.len()), j.unwrap_or(c.len()))
            }
        };
        out.push(Piece {
            text: c[from..to].iter().collect(),
            quote: close.is_some(),
            no,
        });
        i = next.max(i + 1);
    }
    out
}

pub struct Hit {
    pub at: DocAddress,
    pub score: f32,
    /// The place in the text to show, if a word was found in the text.
    pub place: Option<u32>,
    pub count: u32,
    pub kind: u64,
    pub time: u64,
    /// The same for documents with the same words, or 0.
    pub print: u64,
    /// Others like it that were taken off the list.
    pub copies: u32,
}
#[derive(Default)]
pub struct Found {
    pub hits: Vec<Hit>,
    /// How many documents of each kind answer, whichever kinds were chosen.
    pub kinds: [usize; 8],
}
/// A form of a word in one part of the index.
type Form = (tantivy::postings::TermInfo, f32);

fn forms(r: &SegmentReader, f: &Fields, w: &Word) -> Result<Vec<Form>> {
    let index = r.inverted_index(f.body)?;
    let mut seen = std::collections::BTreeMap::new();
    for one in w.each() {
        if let Some(list) = one.listed() {
            for t in list {
                if let (Some(info), Some(k)) = (index.terms().get(t.as_bytes())?, w.fits(&t)) {
                    seen.insert(t.into_bytes(), (info, k));
                }
            }
            continue;
        }
        for p in one.patterns() {
            let pattern = tantivy_fst::Regex::new(&p).map_err(|e| e.to_string())?;
            let mut s = index.terms().search(&pattern).into_stream()?;
            while s.advance() {
                if let Some(k) = std::str::from_utf8(s.key()).ok().and_then(|t| w.fits(t)) {
                    seen.insert(s.key().to_vec(), (s.value().clone(), k));
                }
            }
        }
    }
    let mut out: Vec<Form> = seen.into_values().collect();
    if out.len() > FORMS {
        out.sort_by_key(|x| std::cmp::Reverse(x.0.doc_freq));
        out.truncate(FORMS)
    }
    Ok(out)
}
fn postings(r: &SegmentReader, f: &Fields, form: &Form, places: bool) -> Result<SegmentPostings> {
    let option = if places {
        IndexRecordOption::WithFreqsAndPositions
    } else {
        IndexRecordOption::Basic
    };
    Ok(r.inverted_index(f.body)?
        .read_postings_from_terminfo(&form.0, option)?)
}
/// The documents which hold all the words, wherever they stand.
fn holding(r: &SegmentReader, f: &Fields, words: &[Vec<Form>]) -> Result<Vec<DocId>> {
    let mut order: Vec<&Vec<Form>> = words.iter().collect();
    order.sort_by_key(|w| w.iter().map(|x| x.0.doc_freq as u64).sum::<u64>());
    let mut docs: Option<Vec<DocId>> = None;
    for w in order {
        let mut seen = vec![false; r.max_doc() as usize];
        for form in w {
            let mut p = postings(r, f, form, false)?;
            match &docs {
                None => {
                    while p.doc() != TERMINATED {
                        seen[p.doc() as usize] = true;
                        p.advance();
                    }
                }
                Some(docs) => {
                    for d in docs {
                        if p.doc() < *d {
                            p.seek(*d);
                        }
                        if p.doc() == *d {
                            seen[*d as usize] = true
                        }
                    }
                }
            }
        }
        docs = Some(match docs {
            None => (0..r.max_doc()).filter(|d| seen[*d as usize]).collect(),
            Some(d) => d.into_iter().filter(|d| seen[*d as usize]).collect(),
        })
    }
    Ok(docs.unwrap_or_default())
}
/// The documents of `docs` that answer the plan, with the places that count.
fn answering(
    r: &SegmentReader,
    f: &Fields,
    plan: &Plan,
    words: &[Vec<Form>],
    docs: &[DocId],
    mut take: impl FnMut(DocId, Vec<Vec<Place>>),
) -> Result<()> {
    // The document by its number in the list, the place, and the weight, in one
    // number, so that they are sorted quickly.
    let mut all: Vec<Vec<u64>> = vec![];
    let mut buf = vec![];
    for w in words {
        let mut list = vec![];
        for form in w {
            let mut p = postings(r, f, form, true)?;
            let weight = (form.1 * 200.0) as u64;
            for (i, d) in docs.iter().enumerate() {
                if p.doc() < *d {
                    p.seek(*d);
                }
                if p.doc() == *d {
                    p.positions(&mut buf);
                    list.extend(
                        buf.iter()
                            .map(|x| (i as u64) << 36 | (*x as u64 & 0xfff_ffff) << 8 | weight),
                    )
                }
            }
        }
        list.sort_unstable();
        all.push(list)
    }
    let mut next = vec![0; all.len()];
    for (i, d) in docs.iter().enumerate() {
        let at = all
            .iter()
            .zip(&mut next)
            .map(|(list, k)| {
                let from = *k;
                while list.get(*k).is_some_and(|x| x >> 36 == i as u64) {
                    *k += 1
                }
                list[from..*k]
                    .iter()
                    .map(|x| ((x >> 8 & 0xfff_ffff) as u32, (x & 0xff) as f32 / 200.0))
                    .collect()
            })
            .collect();
        if let Some(at) = plan.meet(at) {
            take(*d, at)
        }
    }
    Ok(())
}
/// The least stretch of the text with all the words in it: its start and length.
fn closest(at: &[Vec<Place>]) -> Option<(u32, u32)> {
    let mut next: Vec<usize> = at
        .iter()
        .map(|w| w.partition_point(|p| p.0 < NAMES))
        .collect();
    let mut best: Option<(u32, u32)> = None;
    loop {
        let (mut low, mut high, mut which) = (u32::MAX, 0, 0);
        for (i, w) in at.iter().enumerate() {
            let Some(p) = w.get(next[i]) else {
                return best;
            };
            if p.0 < low {
                (low, which) = (p.0, i)
            }
            high = high.max(p.0)
        }
        if best.is_none_or(|b| high - low < b.1) {
            best = Some((low, high - low))
        }
        next[which] += 1
    }
}
/// Which documents may be shown at all.
#[derive(Default, Debug)]
pub struct Limits {
    pub kinds: Vec<u64>,
    pub folder: Option<String>,
    pub since: u64,
}
/// The documents that answer any of the plans.
pub fn search(s: &Searcher, f: &Fields, plans: &[Plan], limits: &Limits) -> Result<Found> {
    let mut all: Vec<Hit> = vec![];
    let mut at: HashMap<DocAddress, usize> = HashMap::new();
    for (i, plan) in plans.iter().enumerate() {
        for mut h in one(s, f, plan, limits)? {
            if i > 0 {
                h.score *= 0.95
            }
            if plans.len() == 1 {
                all.push(h);
                continue;
            }
            match at.get(&h.at) {
                Some(k) => {
                    let old = &mut all[*k];
                    let count = old.count + h.count;
                    if h.score > old.score {
                        *old = h
                    }
                    old.count = count
                }
                None => {
                    at.insert(h.at, all.len());
                    all.push(h)
                }
            }
        }
    }
    let mut kinds = [0; 8];
    all.iter().for_each(|h| kinds[h.kind.min(7) as usize] += 1);
    all.retain(|h| limits.kinds.is_empty() || limits.kinds.contains(&h.kind));
    Ok(Found { hits: all, kinds })
}
fn one(s: &Searcher, f: &Fields, plan: &Plan, limits: &Limits) -> Result<Vec<Hit>> {
    if plan.words.is_empty() {
        return Ok(vec![]);
    }
    let parts = s.segment_readers();
    // First how common each word is in all, and then the documents.
    let found = each(parts, |_, r| {
        plan.words
            .iter()
            .map(|w| forms(r, f, w))
            .collect::<Result<Vec<_>>>()
    })?;
    let docs = s.num_docs().max(1) as f32;
    let rare: Vec<f32> = (0..plan.words.len())
        .map(|i| {
            let n: u64 = found
                .iter()
                .flat_map(|p| p[i].iter().map(|x| x.0.doc_freq as u64))
                .sum();
            let n = (n as f32).min(docs);
            (1.0 + (docs - n + 0.5) / (n + 0.5)).ln().max(0.05)
        })
        .collect();
    let mut tokens = 0;
    for r in parts {
        tokens += r.inverted_index(f.body)?.total_num_tokens()
    }
    let mean = (tokens as f32 / docs).max(1.0);
    let lists = each(parts, |n, r| {
        part(n, r, f, plan, limits, &found[n], &rare, mean)
    })?;
    Ok(lists.into_iter().flatten().collect())
}
/// The same work on every part of the index at once.
fn each<T: Send>(
    parts: &[SegmentReader],
    work: impl Fn(usize, &SegmentReader) -> Result<T> + Sync,
) -> Result<Vec<T>> {
    let work = &work;
    std::thread::scope(|s| {
        let all: Vec<_> = parts
            .iter()
            .enumerate()
            .map(|(n, r)| s.spawn(move || work(n, r).map_err(|e| e.to_string())))
            .collect();
        all.into_iter()
            .map(|t| {
                t.join()
                    .map_err(|_| "החיפוש נכשל".to_string())
                    .flatten()
                    .map_err(Into::into)
            })
            .collect()
    })
}
#[allow(clippy::too_many_arguments)]
fn part(
    n: usize,
    r: &SegmentReader,
    f: &Fields,
    plan: &Plan,
    limits: &Limits,
    words: &[Vec<Form>],
    rare: &[f32],
    mean: f32,
) -> Result<Vec<Hit>> {
    let mut docs = holding(r, f, words)?;
    docs.retain(|d| !r.is_deleted(*d));
    let times = r.fast_fields().u64("mtime")?;
    let kinds = r.fast_fields().u64("kind")?;
    let prints = r.fast_fields().u64("print")?;
    let get = |c: &tantivy::columnar::Column<u64>, d: DocId| c.first(d).unwrap_or(0);
    if limits.since > 0 {
        docs.retain(|d| get(&times, *d) >= limits.since)
    }
    if let Some(folder) = &limits.folder {
        let mut inside = vec![false; r.max_doc() as usize];
        let term = Term::from_field_text(f.under, folder);
        let p = r
            .inverted_index(f.under)?
            .read_postings(&term, IndexRecordOption::Basic)?;
        if let Some(mut p) = p {
            while p.doc() != TERMINATED {
                inside[p.doc() as usize] = true;
                p.advance();
            }
        }
        docs.retain(|d| inside[*d as usize])
    }
    for no in &plan.without {
        let words = no
            .words
            .iter()
            .map(|w| forms(r, f, w))
            .collect::<Result<Vec<_>>>()?;
        let holding = holding(r, f, &words)?;
        let mut out = std::collections::HashSet::new();
        answering(r, f, no, &words, &holding, |d, _| {
            out.insert(d);
        })?;
        docs.retain(|d| !out.contains(d))
    }
    let lengths = r.get_fieldnorms_reader(f.body)?;
    let mut all = vec![];
    answering(r, f, plan, words, &docs, |d, at| {
        let kind = get(&kinds, d);
        let long = 0.4 + 0.6 * lengths.fieldnorm(d) as f32 / mean;
        let mut score = 0.0;
        for (w, rare) in at.iter().zip(rare) {
            let names = w.partition_point(|p| p.0 < NAMES);
            let name = w[..names].iter().map(|p| p.1).fold(0.0, f32::max);
            let often: f32 = w[names..].iter().map(|p| p.1).sum();
            // One place of the word itself is worth more than many of its forms.
            let best = w[names..].iter().map(|p| p.1).fold(0.0, f32::max);
            score += rare * (best * 2.2 * often / (often + 1.2 * long) + 3.0 * name)
        }
        let near = closest(&at);
        if let (Some((_, wide)), true) = (near, at.len() > 1) {
            let extra = (wide as f32 + 1.0 - at.len() as f32).max(0.0);
            score += 1.5 * rare.iter().sum::<f32>() / (1.0 + extra / 4.0)
        }
        // A single word is shown where it stands as it was asked for.
        let place = if let [w] = &at[..] {
            let text = &w[w.partition_point(|p| p.0 < NAMES)..];
            let best = text.iter().map(|p| p.1).fold(0.0, f32::max);
            text.iter().find(|p| p.1 == best).map(|p| p.0)
        } else {
            let first = at
                .iter()
                .flat_map(|w| w.iter().map(|p| p.0).find(|p| *p >= NAMES))
                .min();
            near.map(|x| x.0).or(first)
        };
        all.push(Hit {
            at: DocAddress::new(n as u32, d),
            score,
            place,
            count: at.iter().map(|w| w.len() as u32).sum(),
            kind,
            time: get(&times, d),
            print: get(&prints, d),
            copies: 0,
        })
    })?;
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn plan(msg: Value) -> Plan {
        Plan::all(&msg, &Acronyms::default()).remove(0)
    }
    fn meet(msg: Value, text: &str) -> Option<Vec<Vec<u32>>> {
        let plan = plan(msg);
        let places = crate::index::places(&plan, text);
        plan.meet(places).map(|w| {
            w.iter()
                .map(|w| w.iter().map(|p| p.0 - NAMES).collect())
                .collect()
        })
    }
    #[test]
    fn a_query_in_pieces() {
        let p = |q| pieces(q);
        let s = |t: &str, a, b| Piece {
            text: t.to_string(),
            quote: a,
            no: b,
        };
        assert_eq!(
            p("רמב\"ם הלכות"),
            [s("רמב\"ם", false, false), s("הלכות", false, false)]
        );
        assert_eq!(
            p("\"דיני ש\"ס\" -שבת -\"על כן\""),
            [
                s("דיני ש\"ס", true, false),
                s("שבת", false, true),
                s("על כן", true, true)
            ]
        );
        assert_eq!(
            p(" - \"אמר"),
            [s("-", false, false), s("\"אמר", false, false)]
        );
        assert!(p("").is_empty() && plan(json!({"q":"\" - *"})).words.is_empty());
    }
    #[test]
    fn together_and_near() {
        let t = "אמר רבא אמר רב נחמן הלכה כרבא";
        assert_eq!(
            meet(json!({"q":"אמר רב","how":"phrase"}), t),
            Some(vec![vec![2], vec![3]])
        );
        assert_eq!(
            meet(json!({"q":"\"אמר רב\""}), t),
            Some(vec![vec![2], vec![3]])
        );
        assert_eq!(meet(json!({"q":"רב אמר","how":"phrase"}), t), None);
        assert!(meet(json!({"q":"הלכה רבא","how":"near","gap":3}), t).is_some());
        assert!(meet(json!({"q":"הלכה רבא","how":"near","gap":2}), t).is_none());
        assert!(meet(
            json!({"q":"הלכה רבא","how":"near","gap":3,"ordered":true}),
            t
        )
        .is_none());
        assert_eq!(
            meet(
                json!({"q":"אמר נחמן","how":"near","gap":1,"ordered":true}),
                t
            ),
            Some(vec![vec![2], vec![4]])
        );
        assert!(meet(json!({"q":"רבא רבא","how":"near","gap":9}), t).is_none());
        assert!(meet(json!({"q":"אמר אמר","how":"near","gap":1}), t).is_some());
    }
    #[test]
    fn one_word_or_another() {
        let t = "אמר רבא אמר רב נחמן הלכה כרבא";
        assert_eq!(meet(json!({"q":"רבא | נחמן"}), t), Some(vec![vec![1, 4]]));
        assert_eq!(
            meet(json!({"q":"אביי|נחמן הלכה","how":"phrase"}), t),
            Some(vec![vec![4], vec![5]])
        );
        assert_eq!(meet(json!({"q":"אביי|רבינא"}), t), None);
        assert!(plan(json!({"q":"|"})).words.is_empty());
    }
    #[test]
    fn the_closest_stretch() {
        let at = |v: &[u32]| v.iter().map(|x| (x + NAMES, 1.0)).collect::<Vec<_>>();
        let got = closest(&[at(&[1, 50, 90]), at(&[20, 53])]);
        assert_eq!(got, Some((NAMES + 50, 3)));
        assert_eq!(closest(&[at(&[1]), vec![(2, 1.0)]]), None);
    }
}
