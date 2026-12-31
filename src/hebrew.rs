// Words: how a text is parted into them, and when one word answers another.
// The rules of prefixes and of spelling are those of Iyun (yya-star/iyun).
use regex::Regex;

/// Letters which attach to the beginning of a word, in the order they join.
const PREFIXES: &[&str] = &[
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
        let letter = |c: char| stars && c == '*' || matches!(sort(c), Sort::Letter);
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
}
/// A word that is searched for.
#[derive(Clone, Debug)]
pub struct Word {
    text: String,
    /// The word with stars in it, as a pattern.
    stars: Option<Regex>,
    /// Longer words which begin with it answer too.
    pub begins: bool,
    loose: Loose,
}
impl Word {
    /// The words of a query. A maqaf or a comma parts two words, as in a text.
    pub fn all(q: &str, loose: Loose) -> Vec<Self> {
        parted(q, true)
            .filter(|t| t.word.chars().any(|c| c != '*'))
            .map(|t| Self {
                stars: t
                    .word
                    .contains('*')
                    .then(|| Regex::new(&format!("^(?:{})$", t.word.replace('*', ".*"))).unwrap()),
                text: t.word,
                begins: false,
                loose,
            })
            .collect()
    }
    fn long(&self, n: usize) -> bool {
        self.text.chars().count() >= n
    }
    fn prefix(&self) -> bool {
        // A single letter is a number, and with another before it another number.
        self.loose.prefix && self.long(2) && !self.text.starts_with('*')
    }
    fn spelling(&self) -> bool {
        self.loose.spelling && self.long(3) && self.stars.is_none()
    }
    fn same(&self, found: &str) -> Option<f32> {
        if let Some(r) = &self.stars {
            return r.is_match(found).then_some(0.9);
        }
        if found == self.text {
            return Some(1.0);
        }
        if self.spelling() && core(found) == core(&self.text) {
            return Some(0.6);
        }
        (self.begins && found.starts_with(&self.text)).then_some(0.4)
    }
    /// Whether a word of a text answers this one, and how well: 1 is the word itself.
    pub fn fits(&self, found: &str) -> Option<f32> {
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
    /// The words to look for one by one in the list of all words, when there
    /// are few enough of them.
    pub fn listed(&self) -> Option<Vec<String>> {
        if self.stars.is_some() || self.begins || self.spelling() {
            return None;
        }
        let mut out = vec![self.text.clone()];
        if self.prefix() {
            out.extend(PREFIXES.iter().map(|p| format!("{p}{}", self.text)))
        }
        Some(out)
    }
    /// A pattern for the list of all words. It may take in more than `fits`
    /// does, and never less, but for a word with four vavs and yods together.
    pub fn pattern(&self) -> String {
        let mut out = String::new();
        if self.prefix() {
            out = format!("({})?", PREFIXES.join("|"))
        }
        let letters = self.text.chars().collect::<Vec<_>>();
        for (i, c) in letters.iter().enumerate() {
            if self.spelling() {
                let inner = i > 0 && i + 1 < letters.len();
                if inner && matches!(c, 'ו' | 'י') {
                    continue;
                }
                if i > 0 {
                    out += "[וי]{0,3}"
                }
            }
            match c {
                '*' => out += ".*",
                c => out.push(*c),
            }
        }
        if self.begins {
            out += ".*"
        }
        out
    }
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
        Word::all(s, Loose { prefix, spelling }).remove(0)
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
    fn a_pattern_takes_in_all_that_fits() {
        let found = "שולחנ שלחנ והשולחנ בשלחנ שולחנות ספר סופר הסיפור ספרימ שילוחינ word";
        for q in ["שולחן", "ספר", "ספר*", "*ר", "ס*ר", "WORD"] {
            for (p, s) in [(false, false), (true, false), (false, true), (true, true)] {
                for begins in [false, true] {
                    let mut w = one(q, p, s);
                    w.begins = begins;
                    let r = Regex::new(&format!("^(?:{})$", w.pattern())).unwrap();
                    for f in found.split(' ').filter(|f| w.fits(f).is_some()) {
                        assert!(r.is_match(f), "{q} {f}");
                        assert!(w.listed().is_none_or(|l| l.iter().any(|x| x == f)));
                    }
                }
            }
        }
    }
}
