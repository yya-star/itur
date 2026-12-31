// The engine as a whole, on real files in a folder of the test.
use crate::{engine::Engine, files::tests::zip};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

struct Place(PathBuf);
impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
impl Place {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("itur-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(p.join("docs/sub")).unwrap();
        Self(p)
    }
    fn docs(&self) -> PathBuf {
        self.0.join("docs")
    }
    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.docs().join(name), text).unwrap()
    }
    fn open(&self) -> Engine {
        Engine::open(self.0.join("data")).unwrap()
    }
}
fn ask(e: &Engine, v: Value) -> Value {
    let r = e.answer(&v);
    assert!(r["error"].is_null(), "{v} {r}");
    r
}
fn rest(e: &Engine) {
    let start = Instant::now();
    while ask(e, json!({"op":"state"}))["busy"] == true {
        assert!(start.elapsed() < Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(20))
    }
}
fn names(e: &Engine, mut v: Value) -> Vec<String> {
    v["op"] = json!("search");
    let r = ask(e, v);
    r["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["name"].as_str().unwrap().to_string())
        .collect()
}
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(100))
    }
}
fn begin(p: &Place) -> Engine {
    let e = p.open();
    ask(&e, json!({"op":"add","path":p.docs()}));
    rest(&e);
    e
}

#[test]
fn documents_of_every_kind() {
    let p = Place::new("kinds");
    p.write("א.txt", "הלכות שבת");
    p.write("sub/ב.html", "<p>דיני <b>שבת</b></p>");
    let w = r#"<w:document><w:body><w:p><w:r><w:t>סדר שַׁבָּת</w:t></w:r></w:p></w:body></w:document>"#;
    std::fs::write(p.docs().join("ג.docx"), zip(&[("word/document.xml", w)])).unwrap();
    let pdf = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/pdf");
    std::fs::copy(pdf.join("scanned.pdf"), p.docs().join("סריקה.pdf")).unwrap();
    std::fs::copy(pdf.join("mixed.pdf"), p.docs().join("mixed.pdf")).unwrap();
    p.write("ד.docx", "שבת, ולא מסמך");
    p.write("~$ג.docx", "שבת");
    p.write("ה.exe", "שבת");
    let e = begin(&p);
    let mut got = names(&e, json!({"q":"שבת"}));
    got.sort();
    assert_eq!(got, ["א.txt", "ב.html", "ג.docx"]);
    assert_eq!(
        names(&e, json!({"q":"סריקה"})),
        ["סריקה.pdf"],
        "by the name"
    );
    let bad = ask(&e, json!({"op":"problems"}));
    assert_eq!(bad["total"], 2, "{bad}");
    let r = ask(&e, json!({"op":"search","q":"שבת","kinds":[0]}));
    assert_eq!(
        (&r["total"], &r["kinds"][0], &r["kinds"][2]),
        (&json!(1), &json!(1), &json!(1))
    );
    let text = ask(
        &e,
        json!({"op":"text","path":p.docs().join("ג.docx"),"q":"שבת"}),
    );
    assert_eq!(text["pieces"], json!(["סדר ", "שַׁבָּת", "\n"]));
}
#[test]
fn a_page_of_a_pdf_file() {
    let p = Place::new("pages");
    let pdf = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/pdf/mixed.pdf");
    std::fs::copy(&pdf, p.docs().join("m.pdf")).unwrap();
    let pages = crate::pdf::text_of(&pdf).unwrap();
    let (n, page) = pages.iter().enumerate().rfind(|x| x.1.len() > 5).unwrap();
    let word = crate::hebrew::tokens(page)
        .find(|t| {
            t.word.chars().count() > 2
                && !pages[..n].iter().any(|p| p.contains(&page[t.start..t.end]))
        })
        .map(|t| page[t.start..t.end].to_string())
        .unwrap();
    let e = begin(&p);
    let r = ask(&e, json!({"op":"search","q":word}));
    assert_eq!(r["hits"][0]["page"], n + 1, "{word} {r}");
}
#[test]
fn the_best_come_first() {
    let p = Place::new("order");
    p.write("1.txt", "והשולחן ערוך. ועוד דברים רבים");
    p.write("2.txt", "כאן שולחן אחד. ועוד דברים רבים");
    p.write("3.txt", "שלחן ישן. ועוד דברים רבים");
    p.write("שולחן.txt", "דבר אחר לגמרי, בלי המילה");
    let e = begin(&p);
    assert_eq!(names(&e, json!({"q":"שולחן"})), ["שולחן.txt", "2.txt"]);
    assert_eq!(
        names(&e, json!({"q":"שולחן","prefix":true,"spelling":true})),
        ["שולחן.txt", "2.txt", "1.txt", "3.txt"]
    );
    assert_eq!(names(&e, json!({"q":"שולחן","names":true})), ["שולחן.txt"]);
    // A word that is not there: those which begin with it.
    let r = ask(&e, json!({"op":"search","q":"לגמ"}));
    assert_eq!((&r["begins"], &r["total"]), (&json!(true), &json!(1)));
    assert_eq!(r["hits"][0]["snippet"][1], "לגמרי");
}
#[test]
fn words_together_and_without() {
    let p = Place::new("words");
    p.write("near.txt", "אמר רבא הלכה");
    p.write("far.txt", &format!("רבא {} הלכה", "מילה ".repeat(300)));
    let e = begin(&p);
    assert_eq!(names(&e, json!({"q":"הלכה רבא"})), ["near.txt", "far.txt"]);
    assert_eq!(names(&e, json!({"q":"\"רבא הלכה\""})), ["near.txt"]);
    assert_eq!(
        names(&e, json!({"q":"רבא הלכה","how":"near","gap":3})),
        ["near.txt"]
    );
    assert_eq!(names(&e, json!({"q":"רבא -אמר"})), ["far.txt"]);
    assert_eq!(names(&e, json!({"q":"רבא -\"הלכה אמר\""})).len(), 2);
    // The words of a snippet are marked, and found also in a long text.
    let r = ask(&e, json!({"op":"search","q":"הלכה -אמר"}));
    assert_eq!(r["hits"][0]["snippet"][1], "הלכה");
}
#[test]
fn folders_and_dates() {
    let p = Place::new("limits");
    p.write("a.txt", "דבר");
    p.write("sub/b.txt", "דבר");
    let old = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    let f = std::fs::File::options()
        .write(true)
        .open(p.docs().join("a.txt"))
        .unwrap();
    f.set_modified(old).unwrap();
    drop(f);
    let e = begin(&p);
    assert_eq!(
        names(&e, json!({"q":"דבר","folder":p.docs().join("sub")})),
        ["b.txt"]
    );
    assert_eq!(
        names(&e, json!({"q":"דבר","since":1_100_000_000_000u64})),
        ["b.txt"]
    );
    assert_eq!(
        names(&e, json!({"q":"דבר","sort":"old"})),
        ["a.txt", "b.txt"]
    );
    assert_eq!(
        names(&e, json!({"q":"דבר","sort":"new"})),
        ["b.txt", "a.txt"]
    );
    assert_eq!(
        names(&e, json!({"q":"דבר","sort":"name"})),
        ["a.txt", "b.txt"]
    );
}
#[test]
fn changes_are_followed() {
    let p = Place::new("changes");
    p.write("a.txt", "ראשון");
    let e = begin(&p);
    p.write("b.txt", "שני");
    until("a new file", || names(&e, json!({"q":"שני"})) == ["b.txt"]);
    p.write("a.txt", "שלישי, במקום מה שהיה");
    until("a changed file", || {
        names(&e, json!({"q":"שלישי"})) == ["a.txt"]
    });
    assert!(names(&e, json!({"q":"ראשון"})).is_empty());
    std::fs::rename(p.docs().join("b.txt"), p.docs().join("sub/c.txt")).unwrap();
    until("a moved file", || {
        names(&e, json!({"q":"שני"})) == ["c.txt"]
    });
    std::fs::remove_dir_all(p.docs().join("sub")).unwrap();
    until("a deleted folder", || {
        names(&e, json!({"q":"שני"})).is_empty()
    });
}
#[test]
fn what_is_kept_from_one_time_to_the_next() {
    let p = Place::new("again");
    p.write("a.txt", "ראשון");
    p.write("b.txt", "שני");
    let e = begin(&p);
    ask(&e, json!({"op":"prefs","prefs":{"x":1}}));
    assert!(Engine::open(p.0.join("data")).is_err(), "one at a time");
    drop(e);
    std::fs::remove_file(p.docs().join("a.txt")).unwrap();
    p.write("c.txt", "רביעי");
    let mut e = None;
    until("closed", || {
        e = Engine::open(p.0.join("data")).ok();
        e.is_some()
    });
    let e = e.unwrap();
    rest(&e);
    let s = ask(&e, json!({"op":"state"}));
    assert_eq!((&s["documents"], &s["prefs"]["x"]), (&json!(2), &json!(1)));
    assert_eq!(names(&e, json!({"q":"רביעי"})), ["c.txt"]);
    // A folder that is not there now, as on a disk that was taken out.
    let aside = p.0.join("aside");
    std::fs::rename(p.docs(), &aside).unwrap();
    ask(&e, json!({"op":"refresh"}));
    rest(&e);
    assert_eq!(names(&e, json!({"q":"רביעי"})), ["c.txt"]);
    assert_eq!(
        ask(&e, json!({"op":"state"}))["missing"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    std::fs::rename(&aside, p.docs()).unwrap();
    // Taken off by the user: nothing of it is left, and the files stay.
    ask(&e, json!({"op":"remove","path":p.docs()}));
    rest(&e);
    assert_eq!(ask(&e, json!({"op":"state"}))["documents"], 0);
    assert!(p.docs().join("c.txt").is_file());
}
#[test]
fn folders_one_inside_the_other() {
    let p = Place::new("inside");
    p.write("sub/a.txt", "דבר");
    p.write("b.txt", "דבר");
    let e = p.open();
    ask(&e, json!({"op":"add","path":p.docs().join("sub")}));
    ask(&e, json!({"op":"add","path":p.docs()}));
    rest(&e);
    assert_eq!(ask(&e, json!({"op":"state"}))["folders"], json!([p.docs()]));
    assert_eq!(names(&e, json!({"q":"דבר"})).len(), 2);
    let again = e.answer(&json!({"op":"add","path":p.docs().join("sub")}));
    assert!(again["error"].as_str().unwrap().contains("כבר כלולה"));
    assert!(e.answer(&json!({"op":"add","path":p.0.join("data")}))["error"].is_string());
}
#[test]
fn long_documents_are_shown_in_parts() {
    let p = Place::new("long");
    let far = "מילה ".repeat(60_000);
    p.write("a.txt", &format!("מטרה {far} מטרה {far} מטרה סוף"));
    let e = begin(&p);
    let get = |hit| {
        ask(
            &e,
            json!({"op":"text","path":p.docs().join("a.txt"),"q":"מטרה","hit":hit}),
        )
    };
    let (a, c) = (get(0), get(2));
    let all = ask(
        &e,
        json!({"op":"text","path":p.docs().join("a.txt"),"q":"מטרה","lines":true}),
    );
    let lines = all["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 3);
    for (i, l) in lines.iter().enumerate() {
        assert_eq!((&l["hit"], &l["pieces"][1]), (&json!(i), &json!("מטרה")));
        assert!(l["pieces"][2].as_str().unwrap().len() < 400);
    }
    assert_eq!(
        (&a["total"], &a["first"], &a["before"]),
        (&json!(3), &json!(0), &json!(false))
    );
    assert_eq!(
        (&c["first"], &c["after"], &c["pieces"][1]),
        (&json!(2), &json!(false), &json!("מטרה"))
    );
    assert_eq!(c["pieces"][2], " סוף\n");
}

#[test]
fn folders_that_are_left_out() {
    let p = Place::new("skip");
    p.write("a.txt", "דבר");
    p.write("sub/b.txt", "דבר");
    let e = begin(&p);
    let sub = p.docs().join("sub");
    ask(&e, json!({"op":"skip","path":sub}));
    rest(&e);
    assert_eq!(names(&e, json!({"q":"דבר"})), ["a.txt"]);
    // A change inside it, or a new look at everything, does not bring it back.
    p.write("sub/c.txt", "דבר");
    p.write("d.txt", "דבר");
    until("a new file", || names(&e, json!({"q":"דבר"})).len() == 2);
    ask(&e, json!({"op":"refresh"}));
    rest(&e);
    assert_eq!(
        names(&e, json!({"q":"דבר","sort":"name"})),
        ["a.txt", "d.txt"]
    );
    ask(&e, json!({"op":"remove","path":sub}));
    rest(&e);
    assert_eq!(names(&e, json!({"q":"דבר"})).len(), 4);
    for bad in [p.docs(), p.0.clone()] {
        assert!(e.answer(&json!({"op":"skip","path":bad}))["error"].is_string());
    }
}
#[test]
fn forms_mistakes_and_a_list() {
    let p = Place::new("forms");
    p.write("1.txt", "בספריו הרבים");
    p.write("2.txt", "ספר אחד");
    p.write("3.txt", "מכונית");
    let e = begin(&p);
    let find = |q: &str, forms: bool| {
        names(
            &e,
            json!({"q":q,"prefix":true,"spelling":true,"forms":forms}),
        )
    };
    assert_eq!(find("ספר", true), ["2.txt", "1.txt"]);
    assert_eq!(find("ספר", false), ["2.txt"]);
    assert_eq!(find("ספרים", true).len(), 2);
    assert_eq!(find("מכנוית~", false), ["3.txt"]);
    assert_eq!(find("אחד|מכונית", false).len(), 2);
    let r = ask(&e, json!({"op":"list","q":"אחד|מכונית","sort":"name"}));
    assert_eq!(
        r["paths"],
        json!([p.docs().join("2.txt"), p.docs().join("3.txt")])
    );
}
#[test]
fn acronyms_both_ways() {
    let p = Place::new("acronyms");
    p.write("1.txt", "כתב השו\"ע בהלכות שבת");
    p.write("2.txt", "כתב השולחן ערוך בהלכות שבת");
    p.write("3.txt", "ערוך על השולחן");
    let e = begin(&p);
    let find = |q: &str| {
        let mut n = names(&e, json!({"q":q,"prefix":true,"acronyms":true}));
        n.sort();
        n
    };
    assert_eq!(find("שו\"ע"), ["1.txt", "2.txt"]);
    assert_eq!(find("שבת -שו\"ע"), Vec::<String>::new());
    assert_eq!(find("שולחן ערוך"), ["1.txt", "2.txt", "3.txt"]);
    let r = ask(
        &e,
        json!({"op":"search","q":"שולחן ערוך","prefix":true,"acronyms":true,"how":"phrase"}),
    );
    assert_eq!(r["total"], 2);
    for h in r["hits"].as_array().unwrap() {
        let m = h["snippet"][1].as_str().unwrap();
        assert!(["השו\"ע", "השולחן ערוך"].contains(&m), "{m}");
    }
    assert_eq!(
        names(&e, json!({"q":"שו\"ע","prefix":true})),
        ["1.txt"],
        "turned off"
    );
    ask(&e, json!({"op":"acronyms","text":"כה\"ש = כתב השולחן"}));
    assert_eq!(find("כה\"ש"), ["2.txt"]);
}
#[test]
fn documents_that_are_the_same() {
    let p = Place::new("copies");
    let text = "אחת שתיים שלוש ארבע חמש שש שבע שמונה תשע";
    p.write("a.txt", text);
    p.write("sub/b.html", &format!("<p>{text}</p>"));
    p.write("c.txt", &format!("{text} עשר"));
    p.write("d.txt", "שבע");
    p.write("e.txt", "שבע");
    let e = begin(&p);
    let r = ask(&e, json!({"op":"copies"}));
    assert_eq!((&r["total"], &r["files"]), (&json!(1), &json!(2)));
    assert_eq!(
        r["list"][0],
        json!([p.docs().join("a.txt"), p.docs().join("sub").join("b.html")])
    );
    assert_eq!(names(&e, json!({"q":"שבע"})).len(), 5);
    let r = ask(&e, json!({"op":"search","q":"חמש","once":true}));
    assert_eq!(r["total"], 2);
    let copies: Vec<_> = r["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| &h["copies"])
        .collect();
    assert!(copies.contains(&&json!(1)) && copies.contains(&&json!(0)));
}
