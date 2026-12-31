// Words: how a text is parted into them, and when one word answers another.
// The rules of prefixes and of spelling are those of Iyun (yya-star/iyun).
use regex::Regex;
use std::collections::HashMap;

/// Letters which attach to the beginning of a word, in the order they join.
pub const PREFIXES: &[&str] = &[
    "ו", "ה", "ב", "ל", "מ", "ש", "כ", "ד", "וה", "וב", "ול", "ומ", "וש", "וכ", "וד", "שה", "שב",
    "של", "שמ", "שכ", "דה", "דב", "דל", "דמ", "דכ", "מה", "בה", "לה", "כה", "כש", "מש", "לכש",
    "כשה", "מהש", "ושה", "ושב", "ושל", "ושמ", "וכש", "ומה", "ובה", "ולה", "וכה", "ודה", "ודב",
    "ודל", "ודמ", "שבה", "שלה", "שמה", "דבה", "וכשה",
];
/// Longer runs of letters are not words, and are not kept.
const LONGEST: usize = 60;

/// A word of a text: where it stands, in bytes, and its letters for comparison.
#[derive(Debug, PartialEq)]
pub struct Token {
    pub start: usize,
    pub end: usize,
    pub word: String,
}
enum Sort {
    Letter,
    /// Vowels and signs of direction, which belong to the word and are not compared.
    Silent,
    /// A quote is a part of a word only between two letters, as in רמב"ם.
    Quote,
    Between,
}
fn sort(c: char) -> Sort {
    match c {
        '\u{591}'..='\u{5bd}'
        | '\u{5bf}'
        | '\u{5c1}'
        | '\u{5c2}'
        | '\u{5c4}'
        | '\u{5c5}'
        | '\u{5c7}'
        | '\u{fb1e}'
        | '\u{300}'..='\u{36f}'
        | '\u{ad}'
        | '\u{200b}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{2069}'
        | '\u{feff}' => Sort::Silent,
        '"' | '\'' | '״' | '׳' | '’' | '‘' | '”' | '“' | '„' | '`' | '´' => {
            Sort::Quote
        }
        c if c.is_alphanumeric() => Sort::Letter,
        _ => Sort::Between,
    }
}
/// A letter for comparison: no final letters, no joined signs, no capitals.
fn fold(c: char, out: &mut String) {
    out.push(match c {
        'ך' => 'כ',
        'ם' => 'מ',
        'ן' => 'נ',
        'ף' => 'פ',
        'ץ' => 'צ',
        'א'..='ת' => c,
        'װ' => return out.push_str("וו"),
        'ױ' => return out.push_str("וי"),
        'ײ' | '\u{fb1f}' => return out.push_str("יי"),
        '\u{fb4f}' => return out.push_str("אל"),
        '\u{fb1d}' | '\u{fb39}' => 'י',
        '\u{fb20}' => 'ע',
        '\u{fb21}' | '\u{fb2e}'..='\u{fb30}' => 'א',
        '\u{fb22}' | '\u{fb33}' => 'ד',
        '\u{fb23}' | '\u{fb34}' => 'ה',
        '\u{fb24}' | '\u{fb3a}' | '\u{fb3b}' | '\u{fb4d}' => 'כ',
        '\u{fb25}' | '\u{fb3c}' => 'ל',
        '\u{fb26}' | '\u{fb3e}' => 'מ',
        '\u{fb27}' | '\u{fb48}' => 'ר',
        '\u{fb28}' | '\u{fb4a}' => 'ת',
        '\u{fb2a}'..='\u{fb2d}' | '\u{fb49}' => 'ש',
        '\u{fb31}' | '\u{fb4c}' => 'ב',
        '\u{fb32}' => 'ג',
        '\u{fb35}' | '\u{fb4b}' => 'ו',
        '\u{fb36}' => 'ז',
        '\u{fb38}' => 'ט',
        '\u{fb40}' => 'נ',
        '\u{fb41}' => 'ס',
        '\u{fb43}' | '\u{fb44}' | '\u{fb4e}' => 'פ',
        '\u{fb46}' => 'צ',
        '\u{fb47}' => 'ק',
        c => return out.extend(c.to_lowercase()),
    })
}
/// The words of a text, in their order. The place of a word in the index is
/// its number here, so the index is made anew whenever this changes.
pub fn tokens(text: &str) -> impl Iterator<Item = Token> + '_ {
    parted(text, false)
}
fn parted(text: &str, stars: bool) -> impl Iterator<Item = Token> + '_ {
    let mut at = 0;
    std::iter::from_fn(move || loop {
        // Signs of a query: a star, and a wave after a word.
        let letter = |c: char| stars && matches!(c, '*' | '~') || matches!(sort(c), Sort::Letter);
        let start = at + text[at..].find(letter)?;
        let (mut end, mut word) = (start, String::new());
        at = text.len();
        for (i, c) in text[start..].char_indices() {
            if letter(c) {
                fold(c, &mut word);
                end = start + i + c.len_utf8();
            } else {
                match sort(c) {
                    Sort::Silent if end == start + i => end += c.len_utf8(),
                    Sort::Silent => (),
                    // Two single quotes are also written for a double one.
                    Sort::Quote if text[end..start + i].chars().count() < 2 => (),
                    _ => {
                        at = start + i;
                        break;
                    }
                }
            }
            // A quote which no letter follows ends the word.
            if end < start + i && !matches!(sort(c), Sort::Quote | Sort::Silent) {
                at = start + i;
                break;
            }
        }
        if word.chars().count() <= LONGEST {
            return Some(Token { start, end, word });
        }
    })
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Loose {
    /// With letters which attach before the word.
    pub prefix: bool,
    /// A vav or yod inside the word may be written or left out.
    pub spelling: bool,
    /// Many, and of someone: ספר, ספרים, ספרו.
    pub forms: bool,
}
/// Endings of a noun, and of a verb in the past, after which nothing changes
/// in the letters of the word.
const ENDINGS: &[&str] = &[
    "ימ",
    "ות",
    "י",
    "ו",
    "ה",
    "ית",
    "יו",
    "נו",
    "ינו",
    "כמ",
    "כנ",
    "יכ",
    "יה",
    "יכמ",
    "יכנ",
    "יהמ",
    "יהנ",
    "תי",
    "תמ",
    "תנ",
    "ותי",
    "ותיו",
    "ותיכ",
    "ותיה",
    "ותינו",
    "ותיכמ",
    "ותיהמ",
    "ותיהנ",
];
/// Endings of one letter, which make another word of a short one.
const SHORT: &[&str] = &["כ", "מ", "נ", "ת"];
/// Endings that are taken off a word, to come to the word itself.
const TAKEN: &[&str] = &[
    "ותיהמ",
    "ותיהנ",
    "ותיכמ",
    "ותינו",
    "ותיו",
    "ותיה",
    "ותיכ",
    "ותי",
    "יהמ",
    "יהנ",
    "יכמ",
    "ינו",
    "ימ",
    "ות",
    "יו",
];
/// The forms of a word, by the endings of nouns. It goes by the letters only,
/// and knows no words: some of what it makes does not exist, which does no
/// harm, and forms that change inside the word are not made.
fn forms(word: &str) -> Vec<String> {
    let long = |s: &str| s.chars().count();
    if long(word) < 2 || !word.chars().all(|c| ('א'..='ת').contains(&c)) {
        return vec![];
    }
    let mut stems = vec![word.to_string()];
    if let Some(s) = TAKEN.iter().find_map(|e| word.strip_suffix(e)) {
        if long(s) >= 2 {
            stems.push(s.into());
            stems.push(format!("{s}ה"))
        }
    }
    let mut out = vec![];
    for stem in &stems {
        out.push(stem.clone());
        let add = |s: &str, out: &mut Vec<String>| {
            out.extend(ENDINGS.iter().map(|e| format!("{s}{e}")));
            if long(s) >= 3 {
                out.extend(SHORT.iter().map(|e| format!("{s}{e}")))
            }
        };
        match stem.strip_suffix('ה').filter(|s| long(s) >= 2) {
            // תורה: תורות, תורת, תורתו
            Some(s) => {
                out.push(format!("{s}ת"));
                for e in [
                    "ימ",
                    "ות",
                    "י",
                    "ותי",
                    "ותיו",
                    "ותיה",
                    "ותיכ",
                    "ותינו",
                    "ותיהמ",
                ] {
                    out.push(format!("{s}{e}"))
                }
                add(&format!("{s}ת"), &mut out)
            }
            None => add(stem, &mut out),
        }
        // יהודי: יהודים, יהודית
        if let Some(s) = stem.strip_suffix('י').filter(|s| long(s) >= 3) {
            out.extend(["ימ", "ית", "יות"].iter().map(|e| format!("{s}{e}")))
        }
    }
    out.sort();
    out.dedup();
    out.retain(|f| f != word);
    out
}
/// A word that is searched for.
#[derive(Clone, Debug, Default)]
pub struct Word {
    text: String,
    /// Other forms of it.
    forms: HashMap<String, f32>,
    /// The word and its forms without their inner vavs and yods.
    cores: HashMap<String, f32>,
    /// The word with stars in it, as a pattern.
    stars: Option<Regex>,
    /// One letter may be wrong, missing or added.
    near: Option<Regex>,
    /// Longer words which begin with it answer too.
    pub begins: bool,
    loose: Loose,
    /// Other words, any of which will do.
    or: Vec<Word>,
}
impl Word {
    /// The words of a query. A maqaf or a comma parts two words, as in a text.
    pub fn all(q: &str, loose: Loose) -> Vec<Self> {
        parted(q, true)
            .filter_map(|t| {
                let wave = t.word.ends_with('~');
                let text = t.word.replace('~', "");
                if text.chars().all(|c| c == '*') {
                    return None;
                }
                let stars = text
                    .contains('*')
                    .then(|| Regex::new(&format!("^(?:{})$", text.replace('*', ".*"))).unwrap());
                let mut w = Self {
                    stars,
                    loose,
                    text,
                    ..Default::default()
                };
                if w.stars.is_some() {
                    return Some(w);
                }
                // In a short word a letter more or less is another word.
                if wave && w.long(3) {
                    w.near = Some(Regex::new(&format!("^(?:{})$", mistaken(&w.text))).unwrap())
                }
                if loose.forms {
                    w.forms = forms(&w.text).into_iter().map(|f| (f, 0.7)).collect()
                }
                if loose.spelling {
                    for (f, k) in w.forms.iter().filter(|f| f.0.chars().count() > 2) {
                        w.cores.insert(core(f), k * 0.6);
                    }
                    if w.long(3) {
                        w.cores.insert(core(&w.text), 0.6);
                    }
                }
                Some(w)
            })
            .collect()
    }
    /// Any one of some words.
    pub fn any(mut words: Vec<Self>) -> Option<Self> {
        if words.is_empty() {
            return None;
        }
        let mut first = words.remove(0);
        first.or = words;
        Some(first)
    }
    fn long(&self, n: usize) -> bool {
        self.text.chars().count() >= n
    }
    fn prefix(&self) -> bool {
        // A single letter is a number, and with another before it another number.
        self.loose.prefix && self.long(2) && !self.text.starts_with('*')
    }
    fn same(&self, found: &str) -> Option<f32> {
        if let Some(r) = &self.stars {
            return r.is_match(found).then_some(0.9);
        }
        if found == self.text {
            return Some(1.0);
        }
        if let Some(k) = self.forms.get(found) {
            return Some(*k);
        }
        if !self.cores.is_empty() && found.chars().nth(1).is_some() {
            if let Some(k) = self.cores.get(&core(found)) {
                return Some(*k);
            }
        }
        if self.near.as_ref().is_some_and(|r| r.is_match(found)) {
            return Some(0.5);
        }
        (self.begins && found.starts_with(&self.text)).then_some(0.4)
    }
    /// Whether a word of a text answers this one, and how well: 1 is the word itself.
    pub fn fits(&self, found: &str) -> Option<f32> {
        std::iter::once(self.alone(found))
            .chain(self.or.iter().map(|w| w.alone(found)))
            .flatten()
            .max_by(f32::total_cmp)
    }
    fn alone(&self, found: &str) -> Option<f32> {
        let same = self.same(found);
        if same.is_some() || !self.prefix() {
            return same;
        }
        PREFIXES
            .iter()
            .filter_map(|p| self.same(found.strip_prefix(p)?))
            .max_by(f32::total_cmp)
            .map(|w| w * 0.8)
    }
    /// The word and its alternatives, each to be looked up by itself.
    pub fn each(&self) -> impl Iterator<Item = &Word> {
        std::iter::once(self).chain(&self.or)
    }
    /// The words to look for one by one in the list of all words, when there
    /// are few enough of them. Without the alternatives.
    pub fn listed(&self) -> Option<Vec<String>> {
        if self.stars.is_some() || self.begins || self.near.is_some() || !self.cores.is_empty() {
            return None;
        }
        let mut out: Vec<String> = vec![self.text.clone()];
        out.extend(self.forms.keys().cloned());
        if self.prefix() {
            for i in 0..out.len() {
                for p in PREFIXES {
                    out.push(format!("{p}{}", out[i]))
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        Some(out)
    }
    /// Patterns for the list of all words, without the alternatives. They may
    /// take in more than `fits` does, and never less, but for a word with four
    /// vavs and yods together.
    pub fn patterns(&self) -> Vec<String> {
        let before = if self.prefix() {
            format!("({})?", PREFIXES.join("|"))
        } else {
            String::new()
        };
        if self.stars.is_some() {
            return vec![before + &self.text.replace('*', ".*")];
        }
        let mut all = vec![self.text.clone()];
        all.extend(self.forms.keys().cloned());
        if self.near.is_some() {
            all.push(mistaken(&self.text))
        }
        if self.begins {
            all.push(format!("{}.*", self.text))
        }
        for c in self.cores.keys() {
            let letters: Vec<String> = c.chars().map(String::from).collect();
            all.push(letters.join("[וי]{0,3}"))
        }
        all.sort();
        all.dedup();
        // One pattern of all of them would be too large for the library.
        all.chunks(12)
            .map(|c| format!("{before}({})", c.join("|")))
            .collect()
    }
}
/// A pattern for a word in which one letter is wrong, missing or added, or two
/// changed places.
fn mistaken(word: &str) -> String {
    let c: Vec<char> = word.chars().collect();
    let text = |c: &[char]| c.iter().collect::<String>();
    let mut out = vec![];
    for i in 0..=c.len() {
        out.push(format!("{}.{}", text(&c[..i]), text(&c[i..])));
        if i < c.len() {
            out.push(format!("{}.?{}", text(&c[..i]), text(&c[i + 1..])))
        }
        if i + 1 < c.len() {
            let turned = [c[i + 1], c[i]];
            out.push(format!(
                "{}{}{}",
                text(&c[..i]),
                text(&turned),
                text(&c[i + 2..])
            ))
        }
    }
    out.join("|")
}
/// A word without the vavs and yods inside it.
fn core(s: &str) -> String {
    let n = s.chars().count();
    s.chars()
        .enumerate()
        .filter(|(i, c)| *i == 0 || i + 1 == n || !matches!(c, 'ו' | 'י'))
        .map(|x| x.1)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn words(s: &str) -> Vec<String> {
        tokens(s).map(|t| t.word).collect()
    }
    fn one(s: &str, prefix: bool, spelling: bool) -> Word {
        let forms = false;
        Word::all(
            s,
            Loose {
                prefix,
                spelling,
                forms,
            },
        )
        .remove(0)
    }
    #[test]
    fn a_text_in_words() {
        assert_eq!(words("הָרַמְבַּ\"ם כָּתַב, וכו'"), ["הרמבמ", "כתב", "וכו"]);
        assert_eq!(
            words("על־כן בית-דין רש''י"),
            ["על", "כנ", "בית", "דינ", "רשי"]
        );
        assert_eq!(words("אמר \"שלום\" והלך"), ["אמר", "שלומ", "והלכ"]);
        assert_eq!(words("סי' ב' Word 2.5"), ["סי", "ב", "word", "2", "5"]);
        assert_eq!(words("\u{fb2a}ל\u{fb35}ם ש\u{200f}בת"), ["שלומ", "שבת"]);
        assert_eq!(words("' \" - *"), Vec::<String>::new());
        assert_eq!(words(&"א".repeat(100)), Vec::<String>::new());
    }
    #[test]
    fn places_cover_the_word_as_written() {
        let s = "כי שָׁלוֹם, רמב\"ם' א";
        let got = tokens(s).map(|t| &s[t.start..t.end]).collect::<Vec<_>>();
        assert_eq!(got, ["כי", "שָׁלוֹם", "רמב\"ם", "א"]);
    }
    #[test]
    fn prefixes() {
        let w = one("שולחן", true, false);
        assert_eq!(w.fits("שולחנ"), Some(1.0));
        assert!(w.fits("והשולחנ").unwrap() < 1.0);
        assert!(w.fits("שלחנ").is_none() && w.fits("שולחנות").is_none());
        assert!(one("שולחן", false, false).fits("השולחנ").is_none());
        assert!(one("ב", true, false).fits("וב").is_none());
    }
    #[test]
    fn spelling_and_stars() {
        let w = one("שולחן", true, true);
        assert!(w.fits("שלחנ").unwrap() > w.fits("בשלחנ").unwrap());
        assert!(one("ספר*", true, false).fits("הספרימ").is_some());
        assert!(one("*ספר", true, false).fits("כשמהספר").is_some());
        assert!(one("ס*ר", false, false).fits("סיפור").is_some());
        assert!(one("ס*ר", false, false).fits("סיפורימ").is_none());
    }
    #[test]
    fn forms_of_a_word() {
        let has = |q: &str, found: &str| {
            let loose = Loose {
                prefix: true,
                spelling: false,
                forms: true,
            };
            let found = words(found).remove(0);
            Word::all(q, loose)[0].fits(&found).is_some()
        };
        for (q, all) in [
            ("ספר", "ספרים ספרו ספרי ספריהם בספרו והספרים ספרנו"),
            ("ספרים", "ספר ספרו הספר ספריו"),
            ("תורה", "תורות תורת תורתו בתורתו תורותיו"),
            ("מצוה", "מצוות מצות מצותיו"),
            ("הלכות", "הלכה הלכת הלכותיו"),
            ("יהודי", "יהודים יהודית יהודיות"),
            ("כתב", "כתבו כתבתי כתבנו כתבה"),
            ("יד", "ידו ידיו ידות"),
        ] {
            for f in all.split(' ') {
                assert!(has(q, f), "{q} {f}")
            }
        }
        for (q, f) in [
            ("ספר", "מספרה1"),
            ("שלום", "שלו"),
            ("תורה", "תור"),
            ("יד", "ידע"),
            ("א", "אות"),
        ] {
            assert!(!has(q, f), "{q} {f}")
        }
    }
    #[test]
    fn a_mistake_in_a_word() {
        let w = one("שולחן~", false, false);
        for f in ["שלחנ", "שולחמ", "שוולחנ", "שלוחנ", "שולחנ"] {
            assert!(w.fits(f).is_some(), "{f}")
        }
        assert!(w.fits("שלחמ").is_none() && w.fits("שולחנות").is_none());
        assert!(one("שולחן", false, false).fits("שולחמ").is_none());
    }
    #[test]
    fn a_pattern_takes_in_all_that_fits() {
        let found = "שולחנ שלחנ והשולחנ בשלחנ שולחנות ספר סופר הסיפור ספרימ שילוחינ word ובספריהמ שולחנימ סיפורימ שלוחנ שוללחנ והשולן";
        for q in [
            "שולחן",
            "ספר",
            "ספר*",
            "*ר",
            "ס*ר",
            "WORD",
            "שולחן~",
            "ספרים",
            "סיפור",
        ] {
            for n in 0..8 {
                for begins in [false, true] {
                    let loose = Loose {
                        prefix: n & 1 > 0,
                        spelling: n & 2 > 0,
                        forms: n & 4 > 0,
                    };
                    let mut w = Word::all(q, loose).remove(0);
                    w.begins = begins;
                    let r = Regex::new(&format!("^(?:{})$", w.patterns().join("|"))).unwrap();
                    for f in found.split(' ').filter(|f| w.fits(f).is_some()) {
                        assert!(r.is_match(f), "{q} {f}");
                        assert!(w.listed().is_none_or(|l| l.iter().any(|x| x == f)));
                    }
                }
            }
        }
    }
}
