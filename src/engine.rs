// What the page asks for, and the answers. One request and one answer, in JSON.
use crate::{
    acronyms::Acronyms,
    files,
    files::Kind,
    find::{self, Found, Hit, Limits, Plan},
    hebrew,
    index::{self, Job, Places, Store, NAMES},
    look::{self, Look},
    ocr, Result,
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{atomic::Ordering::Relaxed, Arc, Mutex},
};
use tantivy::{schema::Value as _, Searcher, TantivyDocument};

/// Results in one answer.
const PAGE: usize = 30;
/// About so many letters of a document are shown at once.
const SHOWN: usize = 120_000;

/// The last search, so that more of it can be shown, in the same order.
struct Last {
    asked: Value,
    searcher: Searcher,
    found: Found,
    begins: bool,
    took: f64,
}
pub struct Engine {
    dir: PathBuf,
    settings: Mutex<Value>,
    store: Store,
    last: Mutex<Option<Last>>,
    acronyms: Mutex<Arc<Acronyms>>,
    look: Mutex<Option<Look>>,
}
/// Where the program keeps its own files.
pub fn home() -> PathBuf {
    let var = |k| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    var("ITUR_DATA")
        .or_else(|| Some(var("LOCALAPPDATA")?.join("Itur")))
        .or_else(|| Some(var("HOME")?.join(".itur")))
        .unwrap_or_else(|| "itur-data".into())
}
impl Engine {
    pub fn open(dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&dir)?;
        let file = dir.join("settings.json");
        let settings = match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice::<Value>(&b)
                .ok()
                .filter(Value::is_object)
                .unwrap_or_else(|| {
                    // Kept aside, and not written over.
                    let _ = std::fs::rename(&file, dir.join("settings.damaged.json"));
                    json!({})
                }),
            Err(_) => json!({}),
        };
        let store = Store::open(&dir, places(&settings), settings["ocr"] == true)?;
        Ok(Self {
            dir,
            acronyms: Mutex::new(Arc::new(own_acronyms(&settings))),
            settings: Mutex::new(settings),
            look: Mutex::new(None),
            store,
            last: Mutex::new(None),
        })
    }
    pub fn answer(&self, msg: &Value) -> Value {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.request(msg)));
        let mut v = match r {
            Ok(Ok(v)) => v,
            Ok(Err(e)) => json!({ "error": e.to_string() }),
            Err(_) => json!({"error":"הפעולה נכשלה"}),
        };
        v["seq"] = msg["seq"].clone();
        v
    }
    fn request(&self, msg: &Value) -> Result<Value> {
        let path = || msg["path"].as_str().ok_or("חסר נתיב");
        match msg["op"].as_str().unwrap_or("") {
            "state" => self.state(),
            "search" => self.search(msg),
            "text" => self.text(msg),
            "look" => self.look(msg),
            "page" => self.page(msg),
            "add" => self.add(Path::new(path()?)),
            "remove" => {
                let gone = Path::new(path()?);
                let mut p = places(&self.settings.lock().unwrap());
                p.folders.retain(|f| f != gone);
                // What was left out of a folder goes with it.
                p.skip
                    .retain(|s| s != gone && p.folders.iter().any(|f| s.starts_with(f)));
                self.keep(p)
            }
            "skip" => {
                let gone: PathBuf = Path::new(path()?).components().collect();
                let mut p = places(&self.settings.lock().unwrap());
                if p.folders.contains(&gone) {
                    return Err("זו תיקייה מהרשימה עצמה. אפשר להסיר אותה".into());
                }
                if !p.folders.iter().any(|f| gone.starts_with(f)) {
                    return Err("התיקייה אינה בתוך אחת התיקיות שברשימה".into());
                }
                p.skip.retain(|s| !s.starts_with(&gone));
                if !p.skip.iter().any(|s| gone.starts_with(s)) {
                    p.skip.push(gone)
                }
                self.keep(p)
            }
            "list" => self.list(msg),
            "refresh" => {
                self.store.ask(Job::All);
                self.state()
            }
            "anew" => {
                self.store.ask(Job::Anew);
                self.state()
            }
            "prefs" => {
                self.set("prefs", msg["prefs"].clone())?;
                Ok(json!({}))
            }
            "ocr" => {
                let on = msg["on"] == true;
                self.set("ocr", json!(on))?;
                self.store.reading.on.store(on, Relaxed);
                self.state()
            }
            "acronyms" => {
                self.set("acronyms", json!(msg["text"].as_str().unwrap_or("")))?;
                let new = own_acronyms(&self.settings.lock().unwrap());
                *self.acronyms.lock().unwrap() = Arc::new(new);
                *self.last.lock().unwrap() = None;
                self.state()
            }
            "copies" => self.copies(),
            "problems" => self.problems(),
            "open" | "show" => {
                // Only what was indexed is given to another program.
                let p = path()?;
                self.store.document(p)?;
                if !Path::new(p).is_file() {
                    return Err("הקובץ אינו במקומו".into());
                }
                crate::outside(Path::new(p), msg["op"] == "show")?;
                Ok(json!({}))
            }
            op => Err(format!("פעולה לא מוכרת: {op}").into()),
        }
    }
    fn state(&self) -> Result<Value> {
        let p = self.store.progress.lock().unwrap().clone();
        let s = self.settings.lock().unwrap();
        let r = self.store.reading.now.lock().unwrap().clone();
        Ok(json!({
            "ocr": {
                "there": crate::ocr::engine().is_some(),
                "on": self.store.reading.on.load(Relaxed),
                "name": r.name, "page": r.page, "pages": r.pages, "left": r.left,
            },
            "acronyms": s["acronyms"].as_str().unwrap_or(""),
            "folders": s["folders"].as_array().cloned().unwrap_or_default(),
            "skip": s["skip"].as_array().cloned().unwrap_or_default(),
            "prefs": s["prefs"],
            "documents": self.store.reader.searcher().num_docs(),
            "busy": p.busy || p.asked > 0, "done": p.done, "total": p.total, "now": p.now,
            "problem": p.error,
            "missing": p.missing,
            "version": env!("CARGO_PKG_VERSION"),
        }))
    }
    fn set(&self, key: &str, v: Value) -> Result<()> {
        let mut s = self.settings.lock().unwrap();
        let mut new = s.clone();
        new[key] = v;
        self.write(&new)?;
        *s = new;
        Ok(())
    }
    fn write(&self, v: &Value) -> Result<()> {
        let file = self.dir.join("settings.json");
        let new = self.dir.join("settings.new");
        std::fs::write(&new, serde_json::to_vec_pretty(v)?)?;
        std::fs::rename(new, file)?;
        Ok(())
    }
    fn add(&self, p: &Path) -> Result<Value> {
        if !p.is_absolute() || !p.is_dir() {
            return Err("התיקייה לא נמצאה".into());
        }
        // The same folder written in another way is the same.
        let p: PathBuf = p.components().collect();
        if p.starts_with(&self.dir) {
            return Err("זו התיקייה של איתור עצמה".into());
        }
        let mut all = places(&self.settings.lock().unwrap());
        let list = &mut all.folders;
        if all.skip.contains(&p) {
            // Chosen again after it was left out.
            all.skip.retain(|s| *s != p);
            return self.keep(all);
        }
        if let Some(up) = list.iter().find(|f| p.starts_with(f)) {
            return Err(format!("התיקייה כבר כלולה ב־{}", up.display()).into());
        }
        list.retain(|f| !f.starts_with(&p));
        list.push(p);
        self.keep(all)
    }
    fn keep(&self, p: Places) -> Result<Value> {
        {
            let mut s = self.settings.lock().unwrap();
            let mut new = s.clone();
            new["folders"] = json!(p.folders);
            new["skip"] = json!(p.skip);
            self.write(&new)?;
            *s = new;
        }
        self.store.set_roots(p);
        self.state()
    }
    /// The files that are found by their names only, and why.
    fn problems(&self) -> Result<Value> {
        const MOST: usize = 500;
        let s = self.store.reader.searcher();
        let (mut list, mut total) = (vec![], 0);
        for (n, r) in s.segment_readers().iter().enumerate() {
            let state = r.fast_fields().u64("state")?;
            for d in r.doc_ids_alive() {
                if matches!(state.first(d).unwrap_or(0), 0 | 5) {
                    continue;
                }
                total += 1;
                if list.len() < MOST {
                    let d: TantivyDocument = s.doc(tantivy::DocAddress::new(n as u32, d))?;
                    let f = &self.store.fields;
                    list.push(json!({"path":text(&d, f.path),"name":text(&d, f.name),"why":text(&d, f.why)}))
                }
            }
        }
        Ok(json!({"list":list,"total":total}))
    }
    /// Groups of documents with the same words in them.
    fn copies(&self) -> Result<Value> {
        const MOST: usize = 200;
        let s = self.store.reader.searcher();
        let mut all: HashMap<u64, Vec<tantivy::DocAddress>> = HashMap::new();
        for (n, r) in s.segment_readers().iter().enumerate() {
            let print = r.fast_fields().u64("print")?;
            for d in r.doc_ids_alive() {
                match print.first(d).unwrap_or(0) {
                    0 => (),
                    p => all
                        .entry(p)
                        .or_default()
                        .push(tantivy::DocAddress::new(n as u32, d)),
                }
            }
        }
        all.retain(|_, l| l.len() > 1);
        let (total, files) = (all.len(), all.values().map(Vec::len).sum::<usize>());
        let mut list = vec![];
        for group in all.values().take(MOST) {
            let mut paths = vec![];
            for at in group {
                let d: TantivyDocument = s.doc(*at)?;
                paths.push(text(&d, self.store.fields.path).to_string())
            }
            paths.sort();
            list.push(paths)
        }
        list.sort();
        Ok(json!({"list":list,"total":total,"files":files}))
    }
    fn plans(&self, msg: &Value, begins: bool) -> Vec<Plan> {
        let acronyms = self.acronyms.lock().unwrap().clone();
        let mut plans = Plan::all(msg, &acronyms);
        for w in plans.iter_mut().filter_map(|p| p.words.last_mut()) {
            w.begins = begins
        }
        plans
    }
    fn search(&self, msg: &Value) -> Result<Value> {
        let start = std::time::Instant::now();
        let f = &self.store.fields;
        let from = msg["from"].as_u64().unwrap_or(0) as usize;
        let mut asked = msg.clone();
        for k in ["seq", "from", "op"] {
            asked.as_object_mut().ok_or("בקשה פגומה")?.remove(k);
        }
        let mut last = self.last.lock().unwrap();
        if from == 0 || last.as_ref().is_none_or(|l| l.asked != asked) {
            let limits = Limits {
                kinds: msg["kinds"]
                    .as_array()
                    .map(|a| a.iter().filter_map(Value::as_u64).collect())
                    .unwrap_or_default(),
                folder: msg["folder"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(Into::into),
                since: msg["since"].as_u64().unwrap_or(0),
            };
            let searcher = self.store.reader.searcher();
            let plans = self.plans(msg, false);
            let mut found = find::search(&searcher, f, &plans, &limits)?;
            // Nothing: perhaps the last word is still being written.
            let mut begins = false;
            if found.kinds.iter().sum::<usize>() == 0 && !plans[0].words.is_empty() {
                found = find::search(&searcher, f, &self.plans(msg, true), &limits)?;
                begins = !found.hits.is_empty();
            }
            order(&mut found, &searcher, msg["sort"].as_str().unwrap_or(""))?;
            if msg["once"] == true {
                once(&mut found.hits)
            }
            *last = Some(Last {
                asked,
                searcher,
                found,
                begins,
                took: start.elapsed().as_secs_f64() * 1000.0,
            });
        }
        let l = last.as_ref().unwrap();
        let plans = self.plans(msg, l.begins);
        let mut hits = vec![];
        for h in l.found.hits.iter().skip(from).take(PAGE) {
            let d: TantivyDocument = l.searcher.doc(h.at)?;
            let body = text(&d, f.text);
            let mut hit = json!({
                "path": text(&d, f.path),
                "name": text(&d, f.name),
                "kind": h.kind,
                "time": h.time,
                "size": number(&d, f.size),
                "count": h.count,
                "copies": h.copies,
                "why": text(&d, f.why),
            });
            if let Some(p) = h.place {
                let (pieces, at) = snippet(&plans, body, p - NAMES);
                hit["snippet"] = pieces;
                if h.kind == Kind::Pdf as u64 || h.kind == Kind::Slides as u64 {
                    hit["page"] = json!(1 + body[..at].matches('\u{c}').count())
                }
            }
            hits.push(hit)
        }
        Ok(json!({
            "hits": hits,
            "total": l.found.hits.len(),
            "kinds": l.found.kinds,
            "from": from,
            "begins": l.begins,
            "took": l.took,
        }))
    }
    /// The paths of all that the last search found, for copying.
    fn list(&self, msg: &Value) -> Result<Value> {
        const MOST: usize = 5000;
        self.search(msg)?;
        let last = self.last.lock().unwrap();
        let l = last.as_ref().ok_or("אין תוצאות")?;
        let mut paths = vec![];
        for h in l.found.hits.iter().take(MOST) {
            let d: TantivyDocument = l.searcher.doc(h.at)?;
            paths.push(text(&d, self.store.fields.path).to_string())
        }
        Ok(json!({"paths":paths,"total":l.found.hits.len()}))
    }
    /// The pages of a document as they look, with the places that were found.
    fn look(&self, msg: &Value) -> Result<Value> {
        let f = &self.store.fields;
        let d = self.store.document(msg["path"].as_str().unwrap_or(""))?;
        let path = PathBuf::from(text(&d, f.path));
        let plans = self.plans(msg, msg["begins"] == true);
        let ext = files::extension(&path);
        let mut out = if ext == "pdf" {
            let body = text(&d, f.text);
            let marks = marks(&plans, body);
            let lines = lines(body, &marks);
            let page = |at: usize| body[..at].matches('\u{c}').count();
            let hits: Vec<_> = marks
                .iter()
                .map(|m| json!({"page":page(m.0),"rects":[]}))
                .collect();
            let pages = ocr::pages(&path)?;
            json!({"pages":pages,"hits":hits,"lines":lines,"total":marks.len()})
        } else if look::can(&ext) {
            let mut last = self.look.lock().unwrap();
            let mark = stamp(&path)?;
            if last
                .as_ref()
                .is_none_or(|l| l.path != path || l.mark != mark)
            {
                *last = None;
                *last = Some(Look::open(&path, mark)?)
            }
            last.as_ref().ok_or("")?.found(&plans)
        } else {
            return Err("אין תצוגה כמו במקור לסוג הזה".into());
        };
        out["name"] = json!(text(&d, f.name));
        out["kind"] = json!(number(&d, f.kind));
        out["why"] = json!(text(&d, f.why));
        Ok(out)
    }
    /// One page as a picture.
    fn page(&self, msg: &Value) -> Result<Value> {
        use base64::Engine as _;
        let path = msg["path"].as_str().unwrap_or("");
        let n = msg["n"].as_u64().unwrap_or(0) as usize;
        let scale = msg["scale"].as_f64().unwrap_or(1.5).clamp(0.3, 5.0) as f32;
        let png = if files::extension(Path::new(path)) == "pdf" {
            self.store.document(path)?;
            ocr::picture(Path::new(path), n, scale)?
        } else {
            let last = self.look.lock().unwrap();
            let look = last.as_ref().filter(|l| l.path == Path::new(path));
            look.ok_or("המסמך הוחלף")?.page(n, scale)?
        };
        Ok(json!({"png": base64::engine::general_purpose::STANDARD.encode(png)}))
    }
    /// The text of a document with the places that were found in it, or a part
    /// of a long one around place number `hit`.
    fn text(&self, msg: &Value) -> Result<Value> {
        let f = &self.store.fields;
        let d = self.store.document(msg["path"].as_str().unwrap_or(""))?;
        let body = text(&d, f.text);
        let marks = marks(&self.plans(msg, msg["begins"] == true), body);
        let hit = (msg["hit"].as_u64().unwrap_or(0) as usize).min(marks.len().saturating_sub(1));
        let (mut a, mut b) = (0, body.len());
        if body.len() > SHOWN * 2 {
            let at = marks.get(hit).map_or(0, |m| m.0);
            a = edge(body, at.saturating_sub(SHOWN));
            b = edge(body, (at + SHOWN).min(body.len()));
        }
        let first = marks.partition_point(|m| m.0 < a);
        let within = &marks[first..marks.partition_point(|m| m.1 <= b).max(first)];
        let lines = if msg["lines"] == true {
            lines(body, &marks)
        } else {
            Value::Null
        };
        Ok(json!({
            "lines": lines,
            "name": text(&d, f.name),
            "kind": number(&d, f.kind),
            "why": text(&d, f.why),
            "pieces": cut(body, a, b, within),
            "first": first,
            "total": marks.len(),
            "hit": hit,
            "page": 1 + body[..a].matches('\u{c}').count(),
            "before": a > 0,
            "after": b < body.len(),
        }))
    }
}
fn own_acronyms(settings: &Value) -> Acronyms {
    Acronyms::new(settings["acronyms"].as_str().unwrap_or(""))
}
fn places(settings: &Value) -> Places {
    let get = |k: &str| {
        settings[k]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).map(Into::into).collect())
            .unwrap_or_default()
    };
    Places {
        folders: get("folders"),
        skip: get("skip"),
    }
}
fn text(d: &TantivyDocument, f: tantivy::schema::Field) -> &str {
    d.get_first(f).and_then(|v| v.as_str()).unwrap_or("")
}
fn number(d: &TantivyDocument, f: tantivy::schema::Field) -> u64 {
    d.get_first(f).and_then(|v| v.as_u64()).unwrap_or(0)
}
fn order(found: &mut Found, s: &Searcher, by: &str) -> Result<()> {
    let hits = &mut found.hits;
    match by {
        "new" => hits.sort_by_key(|h| (std::cmp::Reverse(h.time), h.at)),
        "old" => hits.sort_by_key(|h| (h.time, h.at)),
        "name" => {
            // The names of one part of the index are read in their order there,
            // which is much faster than one by one.
            let mut parts: Vec<Vec<(u64, Hit)>> = vec![];
            let mut columns = vec![];
            for r in s.segment_readers() {
                columns.push(r.fast_fields().str("path")?.ok_or("האינדקס פגום")?);
                parts.push(vec![])
            }
            for h in hits.drain(..) {
                let n = h.at.segment_ord as usize;
                let ord = columns[n].term_ords(h.at.doc_id).next().unwrap_or(0);
                parts[n].push((ord, h))
            }
            let mut names = vec![];
            for (mut part, c) in parts.into_iter().zip(columns) {
                part.sort_by_key(|x| x.0);
                let mut paths = vec![];
                let ords: Vec<u64> = part.iter().map(|x| x.0).collect();
                c.dictionary()
                    .sorted_ords_to_term_cb(ords.into_iter(), |b| {
                        let path = String::from_utf8_lossy(b).into_owned();
                        let name = Path::new(&path)
                            .file_name()
                            .map(|n| n.to_string_lossy().to_lowercase());
                        paths.push((name, path));
                        Ok(())
                    })?;
                if paths.len() != part.len() {
                    return Err("האינדקס פגום".into());
                }
                names.extend(paths.into_iter().zip(part.into_iter().map(|x| x.1)))
            }
            names.sort_by(|a, b| a.0.cmp(&b.0));
            hits.extend(names.into_iter().map(|x| x.1))
        }
        _ => hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then(b.time.cmp(&a.time))
                .then(a.at.cmp(&b.at))
        }),
    }
    Ok(())
}
/// The size and the time of a file.
fn stamp(p: &Path) -> Result<(u64, u64)> {
    let m = std::fs::metadata(p)?;
    let time = m.modified()?.duration_since(std::time::UNIX_EPOCH)?;
    Ok((m.len(), time.as_millis() as u64))
}
/// The nearest place at which a letter begins.
fn edge(s: &str, mut i: usize) -> usize {
    while !s.is_char_boundary(i) {
        i -= 1
    }
    i
}
/// Leaves one of each group of documents with the same words: the first.
fn once(hits: &mut Vec<Hit>) {
    let mut seen: HashMap<u64, u32> = HashMap::new();
    hits.retain(|h| {
        let n = seen.entry(h.print).or_default();
        *n += 1;
        h.print == 0 || *n == 1
    });
    for h in hits.iter_mut().filter(|h| h.print != 0) {
        h.copies = seen[&h.print] - 1
    }
}
/// The places in a text that answer any of the plans, in bytes. Words that
/// stand one after the other are one place.
pub fn marks(plans: &[Plan], body: &str) -> Vec<(usize, usize)> {
    let mut at: Vec<u32> = vec![];
    let mut add = |l: Vec<Vec<find::Place>>| at.extend(l.into_iter().flatten().map(|p| p.0));
    let all: Vec<_> = plans.iter().map(|p| index::places(p, body)).collect();
    let mut found = false;
    for (plan, places) in plans.iter().zip(&all) {
        if let Some(l) = plan.meet(places.clone()) {
            found = true;
            add(l)
        }
    }
    // Found by the name together with the text: the words that are here are marked.
    if !found {
        all.into_iter()
            .filter(|p| p.iter().any(Vec::is_empty))
            .for_each(add)
    }
    at.sort_unstable();
    at.dedup();
    let mut next = at.into_iter().peekable();
    let mut out: Vec<(usize, usize)> = vec![];
    let mut before = None;
    for (p, t) in (NAMES..).zip(hebrew::tokens(body)) {
        let Some(want) = next.peek() else { break };
        if *want == p {
            next.next();
            match out.last_mut() {
                Some(m) if before.is_some_and(|b: u32| b + 1 == p) => m.1 = t.end,
                _ => out.push((t.start, t.end)),
            }
            before = Some(p)
        }
    }
    out
}
/// A part of a text as pieces, marked and not marked, by turns: the first is
/// not marked, and may be empty.
fn cut(body: &str, a: usize, b: usize, marks: &[(usize, usize)]) -> Value {
    let mut out = vec![];
    let mut at = a;
    for (x, y) in marks {
        out.push(&body[at..*x]);
        out.push(&body[*x..*y]);
        at = *y
    }
    out.push(&body[at..b]);
    json!(out)
}
/// The places in a text, each with a few words around it. Places that are close
/// to one another are in one line. `hit` is the number of the first of them.
pub fn lines(body: &str, marks: &[(usize, usize)]) -> Value {
    const MOST: usize = 400;
    const BEFORE: usize = 90;
    const AFTER: usize = 170;
    let space = |c: char| c.is_whitespace();
    let (mut out, mut i, mut last) = (vec![], 0, 0);
    while i < marks.len() && out.len() < MOST {
        let (x, y) = marks[i];
        // Not into the words of the line before, and not in the middle of a word.
        let mut a = edge(body, x.saturating_sub(BEFORE)).max(last);
        if a > last {
            a += body[a..x].find(space).unwrap_or(0)
        }
        let mut b = edge(body, (y + AFTER).min(body.len()));
        if b < body.len() {
            b = y + body[y..b].rfind(space).unwrap_or(b - y)
        }
        // One line is not of two pages.
        if let Some(p) = body[a..x].rfind('\u{c}') {
            a += p + 1
        }
        if let Some(p) = body[y..b].find('\u{c}') {
            b = y + p
        }
        let n = marks[i..].partition_point(|m| m.1 <= b).max(1);
        out.push(json!({
            "hit": i,
            "page": 1 + body[..x].matches('\u{c}').count(),
            "pieces": cut(body, a, b, &marks[i..i + n]),
        }));
        last = b;
        i += n
    }
    json!(out)
}
/// A few lines around a word, by its number in the text, and where they begin.
fn snippet(plans: &[Plan], body: &str, place: u32) -> (Value, usize) {
    let Some(t) = hebrew::tokens(body).nth(place as usize) else {
        return (json!([""]), 0);
    };
    let space = |c: char| c.is_whitespace();
    let mut a = edge(body, t.start.saturating_sub(140));
    if a > 0 {
        a += body[a..t.start].find(space).unwrap_or(0)
    }
    let mut b = edge(body, (t.end + 420).min(body.len()));
    if b < body.len() {
        b = t.end + body[t.end..b].rfind(space).unwrap_or(b - t.end)
    }
    let part = &body[a..b];
    (cut(part, 0, part.len(), &marks(plans, part)), t.start)
}
