// Acronyms and the words they stand for, both ways: whoever searches for
// שו"ע finds שולחן ערוך too, and the other way.
use crate::hebrew::{self, PREFIXES};
use std::collections::HashMap;

const COMMON: &str = include_str!("acronyms.txt");
/// So many ways to write one query are tried, and no more.
const WAYS: usize = 12;

#[derive(Default)]
pub struct Acronyms {
    /// By its letters: the words, and whether it must be written with quotes.
    full: HashMap<String, Vec<(String, bool)>>,
    /// By the first of the words: all of them, and the acronym.
    short: HashMap<String, Vec<(Vec<String>, String)>>,
}
/// A part of a query, before it is made into words.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub text: String,
    /// In quotes: together, and as it is written.
    pub quote: bool,
    pub no: bool,
}
fn words(s: &str) -> Vec<String> {
    hebrew::tokens(s).map(|t| t.word).collect()
}
impl Acronyms {
    /// The common ones, and those of the user, in the same form.
    pub fn new(own: &str) -> Self {
        let mut all = Self::default();
        for line in own.lines().chain(COMMON.lines()) {
            let line = line.trim();
            let (must, line) = match line.strip_prefix('?') {
                Some(l) => (true, l),
                None => (false, line),
            };
            let Some((a, b)) = line.split_once('=').filter(|_| !line.starts_with('#')) else {
                continue;
            };
            let (a, full) = (words(a), words(b));
            let ([a], true) = (&a[..], !full.is_empty()) else {
                continue;
            };
            let list = all.full.entry(a.clone()).or_default();
            if list.iter().all(|x| x.0 != full.join(" ")) {
                list.push((full.join(" "), must));
            }
            if !must && full.len() > 1 {
                let list = all.short.entry(full[0].clone()).or_default();
                list.push((full, a.clone()))
            }
        }
        all
    }
    /// What an acronym stands for, also with letters attached before it.
    fn open(&self, text: &str) -> Vec<String> {
        let w = words(text);
        let [w] = &w[..] else { return vec![] };
        if text.contains(['*', '~', '|']) {
            return vec![];
        }
        let quotes = |c: char| matches!(c, '"' | '״' | '\'' | '׳' | '”' | '“' | '’');
        let written = text.contains(quotes);
        let get = |w: &str, before: &str| -> Vec<String> {
            self.full
                .get(w)
                .into_iter()
                .flatten()
                .filter(|x| written || !x.1)
                .map(|x| format!("{before}{}", x.0))
                .collect()
        };
        let found = get(w, "");
        if !found.is_empty() {
            return found;
        }
        PREFIXES
            .iter()
            .filter_map(|p| Some(get(w.strip_prefix(p)?, p)))
            .find(|f| !f.is_empty())
            .unwrap_or_default()
    }
    /// All the ways to write a query, beginning with the way it was written.
    pub fn ways(&self, pieces: &[Piece]) -> Vec<Vec<Piece>> {
        let mut all = vec![vec![]];
        let mut i = 0;
        while i < pieces.len() {
            let p = &pieces[i];
            // What stands in place of how many pieces.
            let mut or: Vec<(usize, Piece)> = vec![];
            if !p.quote {
                let new = |text: String| Piece { text, ..p.clone() };
                or.extend(self.open(&p.text).into_iter().map(|t| (1, new(t))));
                let first = words(&p.text);
                let first = first.first().and_then(|w| self.short.get(w));
                for (full, short) in first.into_iter().flatten() {
                    let n = pieces[i..]
                        .iter()
                        .take_while(|x| !x.quote && x.no == p.no)
                        .scan(vec![], |all: &mut Vec<String>, x| {
                            all.extend(words(&x.text));
                            Some(all.clone())
                        })
                        .position(|x| x == *full);
                    if let Some(n) = n {
                        or.push((n + 1, new(short.clone())))
                    }
                }
            }
            // The longest stands for all: the pieces it takes are not opened alone.
            let most = or.iter().map(|x| x.0).max().unwrap_or(1);
            or.retain(|x| x.0 == most);
            let mut next: Vec<Vec<Piece>> = all
                .iter()
                .map(|w: &Vec<Piece>| [&w[..], &pieces[i..i + most]].concat())
                .collect();
            for (_, p) in &or {
                for w in &all {
                    if next.len() < WAYS {
                        next.push([&w[..], std::slice::from_ref(p)].concat())
                    }
                }
            }
            all = next;
            i += most
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ways(q: &[&str]) -> Vec<String> {
        let pieces: Vec<Piece> = q
            .iter()
            .map(|t| Piece {
                text: t.to_string(),
                quote: false,
                no: false,
            })
            .collect();
        Acronyms::new("קל\"ק = קפה לפני קימה")
            .ways(&pieces)
            .into_iter()
            .map(|w| w.into_iter().map(|p| p.text).collect::<Vec<_>>().join("/"))
            .collect()
    }
    #[test]
    fn both_ways() {
        assert_eq!(ways(&["שו\"ע"]), ["שו\"ע", "שולחנ ערוכ"]);
        assert_eq!(ways(&["שוע"]), ["שוע", "שולחנ ערוכ"], "without quotes too");
        assert_eq!(
            ways(&["הלכות", "בשו״ע"]),
            ["הלכות/בשו״ע", "הלכות/בשולחנ ערוכ"]
        );
        assert_eq!(
            ways(&["שולחן", "ערוך", "סימן"]),
            ["שולחן/ערוך/סימן", "שוע/סימן"]
        );
        assert_eq!(ways(&["קלק"]), ["קלק", "קפה לפני קימה"], "of the user");
        assert_eq!(ways(&["ע\"י"]), ["ע\"י", "על ידי"]);
        for alone in ["עי", "שולחן", "ערוך"] {
            assert_eq!(ways(&[alone]), [alone]);
        }
        assert_eq!(
            ways(&["על", "ידי"]),
            ["על/ידי"],
            "not to a word that is a word"
        );
        assert!(ways(&["חו\"מ"]).len() == 3, "all it may stand for");
        assert!(ways(&["שו\"ע"; 9]).len() <= WAYS);
    }
    #[test]
    fn the_list_is_well_written() {
        for l in COMMON
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        {
            let (a, b) = l.split_once('=').expect(l);
            assert_eq!(words(a.trim_start_matches('?')).len(), 1, "{l}");
            assert!(!words(b).is_empty(), "{l}");
        }
    }
}
