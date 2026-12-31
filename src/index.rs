// The index of the documents, and keeping it as the files are now.
//
// The documents are only read. Everything that is written is in the folder of
// the program itself, and can be made anew from the documents at any time.
use crate::{
    files::{self, Kind},
    find::{Place, Plan},
    hebrew,
    ocr::{Fnv, Reader},
    Result,
};
use std::{
    collections::{HashMap, HashSet},
    hash::Hasher,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        mpsc, Arc, Mutex, RwLock,
    },
    time::{Duration, Instant, UNIX_EPOCH},
};
use tantivy::{
    collector::TopDocs,
    directory::MmapDirectory,
    query::TermQuery,
    schema::*,
    store::{Compressor, ZstdCompressor},
    tokenizer::{PreTokenizedString, Token},
    Index, IndexReader, IndexSettings, IndexWriter, ReloadPolicy, TantivyDocument, Term,
};

/// Raised when what is kept in the index changes, or the parting into words.
/// An index of another number is put aside and made anew.
const VERSION: u32 = 2; // also in installer.nsi
/// The words of the name of a file come before the words of its text, which
/// begin at this place.
pub const NAMES: u32 = 1000;

#[derive(Clone, Copy)]
pub struct Fields {
    pub path: Field,
    pub name: Field,
    /// Every folder above the file.
    pub under: Field,
    pub body: Field,
    pub text: Field,
    pub why: Field,
    pub kind: Field,
    pub mtime: Field,
    pub size: Field,
    pub state: Field,
    /// Of all the words, to know documents that are the same.
    pub print: Field,
}
/// What became of the text of a file. The numbers are written in the index.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    Read = 0,
    /// A scan, or an empty file. Found by its name.
    NoText = 1,
    Damaged = 2,
    /// Kept in the cloud and not on this computer. Reading would download it.
    Away = 3,
    /// Held by another program, perhaps. Tried again.
    Busy = 4,
    /// A scan whose letters were read.
    Scanned = 5,
}
fn schema() -> (Schema, Fields) {
    let mut b = Schema::builder();
    let number = NumericOptions::default().set_fast().set_stored();
    let body = TextOptions::default().set_indexing_options(
        TextFieldIndexing::default().set_index_option(IndexRecordOption::WithFreqsAndPositions),
    );
    let f = Fields {
        path: b.add_text_field("path", STRING | STORED | FAST),
        name: b.add_text_field("name", STORED),
        under: b.add_text_field("under", STRING),
        body: b.add_text_field("body", body),
        text: b.add_text_field("text", STORED),
        why: b.add_text_field("why", STORED),
        kind: b.add_u64_field("kind", number.clone()),
        mtime: b.add_u64_field("mtime", number.clone()),
        size: b.add_u64_field("size", number.clone()),
        state: b.add_u64_field("state", number.clone()),
        print: b.add_u64_field("print", number),
    };
    (b.build(), f)
}
/// The words of a document, by their places in the index.
pub fn numbered(name: &str, text: &str) -> impl Iterator<Item = (u32, hebrew::Token)> {
    let name: Vec<_> = hebrew::tokens(name).take(NAMES as usize / 2).collect();
    let text: Vec<_> = hebrew::tokens(text).collect();
    (0..).zip(name).chain((NAMES..).zip(text))
}
/// The places of the words of a plan in a text.
pub fn places(plan: &Plan, text: &str) -> Vec<Vec<Place>> {
    let mut out = vec![vec![]; plan.words.len()];
    for (p, t) in (NAMES..).zip(hebrew::tokens(text)) {
        for (w, list) in plan.words.iter().zip(&mut out) {
            if let Some(k) = w.fits(&t.word) {
                list.push((p, k))
            }
        }
    }
    out
}

/// A file as it was when it was read.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Mark {
    size: u64,
    time: u64,
    state: u64,
}
/// A file as it is now.
struct Seen {
    path: PathBuf,
    size: u64,
    time: u64,
    away: bool,
}
#[derive(Default, Clone)]
pub struct Progress {
    /// Requests that were not yet done.
    pub asked: usize,
    pub busy: bool,
    pub done: usize,
    pub total: usize,
    pub now: String,
    pub error: String,
    /// Folders that were chosen and are not there now.
    pub missing: Vec<PathBuf>,
}
/// The folders to read, and those inside them that are not to be read.
#[derive(Default, Clone)]
pub struct Places {
    pub folders: Vec<PathBuf>,
    pub skip: Vec<PathBuf>,
}
impl Places {
    fn wanted(&self, p: &Path) -> bool {
        self.folders.iter().any(|r| p.starts_with(r)) && !self.skip.iter().any(|r| p.starts_with(r))
    }
}
pub enum Job {
    /// See that all the folders are as in the index.
    All,
    Touched(PathBuf),
    /// The letters of a scan were read.
    Scanned(PathBuf),
    Anew,
    Stop,
}
pub struct Store {
    pub fields: Fields,
    pub reader: IndexReader,
    pub progress: Arc<Mutex<Progress>>,
    roots: Arc<RwLock<Places>>,
    jobs: mpsc::Sender<Job>,
    pub reading: Reader,
}
impl Store {
    /// Opens the index in a folder, and begins to bring it up to date.
    pub fn open(dir: &Path, roots: Places, ocr: bool) -> Result<Self> {
        let (schema, fields) = schema();
        std::fs::create_dir_all(dir)?;
        let here = dir.join(format!("index-{VERSION}"));
        for old in std::fs::read_dir(dir)?.flatten() {
            let name = old.file_name().to_string_lossy().into_owned();
            if name.starts_with("index-") && old.path() != here {
                let _ = std::fs::remove_dir_all(old.path());
            }
        }
        let open = || -> Result<Index> {
            std::fs::create_dir_all(&here)?;
            let settings = IndexSettings {
                docstore_compression: Compressor::Zstd(ZstdCompressor::default()),
                ..Default::default()
            };
            let d = MmapDirectory::open(&here)?;
            Ok(if Index::exists(&d)? {
                Index::open(d)?
            } else {
                Index::create(d, schema.clone(), settings)?
            })
        };
        let writer = |i: &Index| i.writer::<TantivyDocument>(160 << 20);
        let start = || -> Result<(IndexWriter, IndexReader)> {
            let i = open()?;
            if i.schema() != schema {
                return Err("schema".into());
            }
            let w = writer(&i)?;
            let r = i
                .reader_builder()
                .reload_policy(ReloadPolicy::Manual)
                .try_into()?;
            Ok((w, r))
        };
        let (writer, reader) = match start() {
            Ok(x) => x,
            Err(e) if e.to_string().contains("Lock") => {
                return Err("איתור כבר פתוחה".into());
            }
            Err(_) => {
                // Damaged: nothing in it is lost, for the documents are there.
                std::fs::remove_dir_all(&here)?;
                start()?
            }
        };
        let (tx, rx) = mpsc::channel();
        let roots = Arc::new(RwLock::new(roots));
        let progress = Arc::new(Mutex::new(Progress {
            asked: 1,
            ..Default::default()
        }));
        let scans = Arc::new(Mutex::new(vec![]));
        let keeper = Keeper {
            own: dir.into(),
            f: fields,
            writer,
            reader: reader.clone(),
            progress: progress.clone(),
            roots: roots.clone(),
            known: HashMap::new(),
            watcher: None,
            watched: vec![],
            jobs: tx.clone(),
            scans: scans.clone(),
        };
        let reading = Reader::new(dir.into(), ocr, scans, tx.clone());
        std::thread::spawn(move || keeper.run(rx));
        let _ = tx.send(Job::All);
        Ok(Self {
            fields,
            reader,
            progress,
            roots,
            jobs: tx,
            reading,
        })
    }
    pub fn ask(&self, job: Job) {
        self.progress.lock().unwrap().asked += 1;
        let _ = self.jobs.send(job);
    }
    pub fn set_roots(&self, roots: Places) {
        *self.roots.write().unwrap() = roots;
        self.ask(Job::All)
    }
    pub fn document(&self, path: &str) -> Result<TantivyDocument> {
        let s = self.reader.searcher();
        let term = Term::from_field_text(self.fields.path, path);
        let q = TermQuery::new(term, IndexRecordOption::Basic);
        let found = s.search(&q, &TopDocs::with_limit(1).order_by_score())?;
        let at = found.first().ok_or("המסמך אינו באינדקס")?.1;
        Ok(s.doc(at)?)
    }
}
impl Drop for Store {
    fn drop(&mut self) {
        let _ = self.jobs.send(Job::Stop);
    }
}

struct Keeper {
    own: PathBuf,
    f: Fields,
    writer: IndexWriter,
    reader: IndexReader,
    progress: Arc<Mutex<Progress>>,
    roots: Arc<RwLock<Places>>,
    known: HashMap<String, Mark>,
    watcher: Option<notify::RecommendedWatcher>,
    watched: Vec<PathBuf>,
    jobs: mpsc::Sender<Job>,
    /// The files that wait for their letters to be read.
    scans: Arc<Mutex<Vec<PathBuf>>>,
}
impl Keeper {
    fn run(mut self, rx: mpsc::Receiver<Job>) {
        const QUIET: Duration = Duration::from_millis(1200);
        const LATEST: Duration = Duration::from_secs(15);
        const AGAIN: Duration = Duration::from_secs(3600);
        self.guard(|k| k.recall());
        let mut touched = HashSet::new();
        let mut since: Option<Instant> = None;
        loop {
            // A document that is being saved is read when it is quiet again.
            let first = rx.recv_timeout(if since.is_some() { QUIET } else { AGAIN });
            let (mut all, mut anew, mut asked) = (false, false, 0);
            let quiet = match first {
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    all = since.is_none();
                    true
                }
                Ok(job) => {
                    for job in std::iter::once(job).chain(rx.try_iter()) {
                        match job {
                            Job::All => (all, asked) = (true, asked + 1),
                            Job::Anew => (anew, asked) = (true, asked + 1),
                            Job::Stop => return,
                            Job::Scanned(p) => {
                                if let Some(m) = self.known.get_mut(&*p.to_string_lossy()) {
                                    m.state = State::Busy as u64;
                                    touched.insert(p);
                                    since.get_or_insert_with(Instant::now);
                                }
                            }
                            Job::Touched(p) => {
                                touched.insert(p);
                                since.get_or_insert_with(Instant::now);
                            }
                        }
                    }
                    false
                }
            };
            if anew {
                self.guard(|k| {
                    k.writer.delete_all_documents()?;
                    k.known.clear();
                    k.commit()
                })
            }
            if all || anew {
                touched.clear();
                since = None;
                self.guard(|k| k.all())
            } else if quiet || since.is_some_and(|t| t.elapsed() > LATEST) {
                since = None;
                let paths = touched.drain().collect();
                self.guard(|k| k.sync(paths))
            }
            self.waiting();
            self.progress.lock().unwrap().asked -= asked;
        }
    }
    /// Tells which files are scans that were not read, the newest first.
    fn waiting(&self) {
        let mut list: Vec<_> = self
            .known
            .iter()
            .filter(|(p, m)| {
                m.state == State::NoText as u64 && files::extension(Path::new(p)) == "pdf"
            })
            .map(|(p, m)| (std::cmp::Reverse(m.time), PathBuf::from(p)))
            .collect();
        list.sort();
        *self.scans.lock().unwrap() = list.into_iter().map(|x| x.1).collect()
    }
    /// Does a part of the work. A failure is told, and the thread goes on.
    fn guard(&mut self, work: impl FnOnce(&mut Self) -> Result<()>) {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(self)));
        let error = match r {
            Ok(Ok(())) => String::new(),
            Ok(Err(e)) => format!("עדכון האינדקס נכשל: {e}"),
            Err(_) => "עדכון האינדקס נכשל".into(),
        };
        let mut p = self.progress.lock().unwrap();
        *p = Progress {
            error,
            asked: p.asked,
            missing: std::mem::take(&mut p.missing),
            ..Default::default()
        };
    }
    /// What the index holds from the last time.
    fn recall(&mut self) -> Result<()> {
        for r in self.reader.searcher().segment_readers() {
            let c = r.fast_fields();
            let Some(paths) = c.str("path")? else {
                continue;
            };
            let (size, time, state) = (c.u64("size")?, c.u64("mtime")?, c.u64("state")?);
            for d in r.doc_ids_alive() {
                let Some(ord) = paths.term_ords(d).next() else {
                    continue;
                };
                let mut path = String::new();
                paths.ord_to_str(ord, &mut path)?;
                let get = |c: &tantivy::columnar::Column<u64>| c.first(d).unwrap_or(0);
                let mark = Mark {
                    size: get(&size),
                    time: get(&time),
                    state: get(&state),
                };
                self.known.insert(path, mark);
            }
        }
        Ok(())
    }
    fn all(&mut self) -> Result<()> {
        let wanted = self.roots.read().unwrap().clone();
        let roots = wanted.folders.clone();
        // Watched before they are read, so that no change falls between.
        self.watch(&roots);
        let missing = roots.iter().filter(|r| !r.is_dir()).cloned().collect();
        self.progress.lock().unwrap().missing = missing;
        let gone: Vec<String> = self
            .known
            .keys()
            .filter(|p| !wanted.wanted(Path::new(p)))
            .cloned()
            .collect();
        self.forget(&gone);
        if !gone.is_empty() {
            self.commit()?
        }
        self.sync(roots)
    }
    fn watch(&mut self, roots: &[PathBuf]) {
        use notify::{EventKind, RecursiveMode, Watcher};
        let there: Vec<PathBuf> = roots.iter().filter(|r| r.is_dir()).cloned().collect();
        if self.watched == there {
            return;
        }
        let (jobs, again) = (self.jobs.clone(), self.progress.clone());
        let tell = move |e: notify::Result<notify::Event>| {
            let Ok(e) = e else {
                return;
            };
            if e.need_rescan() {
                again.lock().unwrap().asked += 1;
                let _ = jobs.send(Job::All);
            }
            // Reading a file is also told, and would never end.
            if !matches!(e.kind, EventKind::Access(_)) {
                for p in e.paths {
                    let _ = jobs.send(Job::Touched(p));
                }
            }
        };
        // Without a watcher the changes are found in the next full look.
        self.watcher = notify::recommended_watcher(tell).ok();
        if let Some(w) = &mut self.watcher {
            for r in &there {
                let _ = w.watch(r, RecursiveMode::Recursive);
            }
        }
        self.watched = there
    }
    fn forget(&mut self, paths: &[String]) {
        for p in paths {
            self.writer
                .delete_term(Term::from_field_text(self.f.path, p));
            self.known.remove(p);
        }
    }
    fn commit(&mut self) -> Result<()> {
        self.writer.commit()?;
        self.reader.reload()?;
        Ok(())
    }
    /// Brings the index to what the files in some places are now.
    fn sync(&mut self, places: Vec<PathBuf>) -> Result<()> {
        let wanted = self.roots.read().unwrap().clone();
        let roots = &wanted.folders;
        let mut skip = wanted.skip.clone();
        // The files of the program itself change with every search.
        skip.push(self.own.clone());
        let mut seen = vec![];
        let mut unread = vec![];
        let mut looked = vec![];
        for p in places {
            let Some(root) = roots.iter().find(|r| p.starts_with(r)) else {
                continue;
            };
            // A disk that was taken out is not a deleted folder.
            if !root.is_dir()
                || (p != *root
                    && (hidden_between(root, &p) || skip.iter().any(|s| p.starts_with(s))))
            {
                continue;
            }
            walk(&p, &skip, &mut seen, &mut unread);
            looked.push(p)
        }
        let mut now = HashMap::new();
        for s in seen {
            now.insert(s.path.to_string_lossy().into_owned(), s);
        }
        let gone: Vec<String> = self
            .known
            .keys()
            .filter(|k| {
                let p = Path::new(k);
                !now.contains_key(*k)
                    && looked.iter().any(|l| p.starts_with(l))
                    && !unread.iter().any(|u| p.starts_with(u))
            })
            .cloned()
            .collect();
        self.forget(&gone);
        let mut work: Vec<(String, Seen)> = now
            .into_iter()
            .filter(|(k, s)| {
                self.known.get(k).is_none_or(|m| {
                    m.size != s.size
                        || m.time != s.time
                        || m.state == State::Busy as u64
                        || (m.state == State::Away as u64) != s.away
                })
            })
            .collect();
        // The newest are wanted first.
        work.sort_by(|a, b| b.1.time.cmp(&a.1.time).then_with(|| a.0.cmp(&b.0)));
        if work.is_empty() {
            return if gone.is_empty() {
                Ok(())
            } else {
                self.commit()
            };
        }
        {
            let mut p = self.progress.lock().unwrap();
            (p.busy, p.total, p.done) = (true, work.len(), 0);
        }
        let next = AtomicUsize::new(0);
        let broken = AtomicBool::new(false);
        let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
        // A small part first, so that there is something to find at once.
        let mut patience = Duration::from_secs(2);
        while next.load(Relaxed) < work.len() {
            let until = Instant::now() + patience;
            patience = Duration::from_secs(15);
            let done = Mutex::new(vec![]);
            let me = &*self;
            std::thread::scope(|s| {
                for _ in 0..(cores / 2).clamp(1, 6).min(work.len()) {
                    s.spawn(|| {
                        while Instant::now() < until && !broken.load(Relaxed) {
                            let Some((key, seen)) = work.get(next.fetch_add(1, Relaxed)) else {
                                return;
                            };
                            me.progress.lock().unwrap().now = key.clone();
                            // The folder may have been taken off meanwhile.
                            let wanted = {
                                let roots = me.roots.read().unwrap();
                                roots.wanted(&seen.path)
                            };
                            if wanted {
                                match me.take(key, seen) {
                                    Ok(mark) => done.lock().unwrap().push((key.clone(), mark)),
                                    Err(_) => broken.store(true, Relaxed),
                                }
                            }
                            me.progress.lock().unwrap().done += 1;
                        }
                    });
                }
            });
            self.known.extend(done.into_inner().unwrap());
            self.commit()?;
            if broken.load(Relaxed) {
                return Err("אין אפשרות לכתוב. ייתכן שהדיסק מלא".into());
            }
        }
        Ok(())
    }
    /// Reads one file into the index, in place of what was there of it.
    fn take(&self, key: &str, seen: &Seen) -> Result<Mark> {
        let (state, text, why) = if seen.away {
            (
                State::Away,
                String::new(),
                "הקובץ שמור בענן ולא במחשב".into(),
            )
        } else {
            read(&seen.path, &self.own)
        };
        let name = seen
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let stem = Path::new(&name)
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut print = Fnv(0xcbf29ce484222325);
        let mut count = 0;
        let tokens = numbered(&stem, &text)
            .inspect(|(p, t)| {
                if *p >= NAMES {
                    count += 1;
                    print.write(t.word.as_bytes());
                    print.write(b" ")
                }
            })
            .map(|(p, t)| Token {
                offset_from: 0,
                offset_to: 0,
                position: p as usize,
                text: t.word,
                position_length: 1,
            })
            .collect();
        let f = &self.f;
        let mut d = TantivyDocument::new();
        d.add_text(f.path, key);
        d.add_text(f.name, &name);
        for up in seen.path.ancestors().skip(1) {
            d.add_text(f.under, up.to_string_lossy())
        }
        let words = PreTokenizedString {
            text: String::new(),
            tokens,
        };
        d.add_pre_tokenized_text(f.body, words);
        d.add_text(f.text, &text);
        if !why.is_empty() {
            d.add_text(f.why, &why)
        }
        let kind = files::kind(&files::extension(&seen.path)).unwrap_or(Kind::Text);
        d.add_u64(f.kind, kind as u64);
        d.add_u64(f.mtime, seen.time);
        d.add_u64(f.size, seen.size);
        d.add_u64(f.state, state as u64);
        // A few words may be the same by chance.
        d.add_u64(f.print, if count < 8 { 0 } else { print.finish() });
        self.writer.delete_term(Term::from_field_text(f.path, key));
        self.writer.add_document(d)?;
        Ok(Mark {
            size: seen.size,
            time: seen.time,
            state: state as u64,
        })
    }
}
/// The text of a file, or why there is none.
fn read(path: &Path, home: &Path) -> (State, String, String) {
    let r = std::panic::catch_unwind(|| files::plain(path));
    match r {
        Ok(Ok(Some(t))) => (State::Read, t, String::new()),
        Ok(Ok(None)) => match crate::ocr::text(home, path) {
            Some(t) if !t.is_empty() => (
                State::Scanned,
                t,
                "הטקסט זוהה מתוך סריקה, וייתכנו בו שגיאות".into(),
            ),
            Some(_) => (
                State::NoText,
                String::new(),
                "סריקה שלא זוהה בה טקסט".into(),
            ),
            None => (State::NoText, String::new(), "סריקה בלי טקסט".into()),
        },
        Ok(Err(e)) if e.is::<std::io::Error>() => {
            (State::Busy, String::new(), format!("הקובץ לא נפתח: {e}"))
        }
        Ok(Err(e)) if e.to_string() == files::EMPTY => {
            (State::NoText, String::new(), e.to_string())
        }
        Ok(Err(e)) => (State::Damaged, String::new(), e.to_string()),
        Err(_) => (State::Damaged, String::new(), "הקובץ פגום".into()),
    }
}
/// The files that can be read, in a place and below it.
fn walk(place: &Path, skip: &[PathBuf], out: &mut Vec<Seen>, unread: &mut Vec<PathBuf>) {
    let Ok(m) = std::fs::symlink_metadata(place) else {
        return;
    };
    if !m.is_dir() {
        if m.is_file() && !hidden(place, &m) {
            file(place.into(), &m, out)
        }
        return;
    }
    let mut rest = vec![place.to_path_buf()];
    while let Some(dir) = rest.pop() {
        let Ok(list) = std::fs::read_dir(&dir) else {
            unread.push(dir);
            continue;
        };
        for e in list {
            let Ok(e) = e else {
                unread.push(dir.clone());
                break;
            };
            // Links are not followed, so a folder can not lead back to itself.
            let Ok(m) = e.metadata() else { continue };
            let path = e.path();
            if hidden(&path, &m) {
                continue;
            }
            if m.is_dir() {
                if !skip.contains(&path) {
                    rest.push(path)
                }
            } else if m.is_file() {
                file(path, &m, out)
            }
        }
    }
}
fn file(path: PathBuf, m: &std::fs::Metadata, out: &mut Vec<Seen>) {
    if files::kind(&files::extension(&path)).is_none() {
        return;
    }
    let time = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |t| t.as_millis() as u64);
    out.push(Seen {
        path,
        size: m.len(),
        time,
        away: away(m),
    })
}
/// Hidden files and folders, and the files Word keeps beside an open document.
fn hidden(path: &Path, m: &std::fs::Metadata) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x2 != 0 {
            return true;
        }
    }
    let _ = m;
    name.starts_with('.') || name.starts_with("~$")
}
/// Whether a change is inside a hidden folder, which is not looked into.
fn hidden_between(root: &Path, p: &Path) -> bool {
    p.ancestors()
        .take_while(|a| *a != root)
        .any(|a| std::fs::symlink_metadata(a).is_ok_and(|m| hidden(a, &m)))
}
#[cfg(windows)]
fn away(m: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    // Offline, recalled when opened, recalled when read.
    m.file_attributes() & (0x1000 | 0x4_0000 | 0x40_0000) != 0
}
#[cfg(not(windows))]
fn away(_: &std::fs::Metadata) -> bool {
    false
}
