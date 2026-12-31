// Reading scans: a page of a PDF file is drawn as a picture, and Tesseract
// reads the letters in it. All of it is on this computer.
//
// It is slow, a second or more for a page, so it is done only when the user
// asks for it, after all other files, and what was read is kept: closing the
// program in the middle of a book, or making the index anew, loses nothing.
use crate::{index::Job, Result};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    hash::Hasher,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

const PATIENCE: Duration = Duration::from_secs(120);
/// The size of a drawn page: 300 points to an inch, but not beyond this.
const LONGEST: f32 = 5000.0;

/// The folder of Tesseract and of what it knows of Hebrew, if it is here.
pub fn engine() -> Option<PathBuf> {
    let dir = match std::env::var_os("ITUR_OCR") {
        Some(d) => PathBuf::from(d),
        None => std::env::current_exe().ok()?.parent()?.join("ocr"),
    };
    (dir.join(PROGRAM).is_file() && dir.join("tessdata/heb.traineddata").is_file()).then_some(dir)
}
const PROGRAM: &str = if cfg!(windows) {
    "tesseract.exe"
} else {
    "tesseract"
};

/// `itur --scan-page FILE NUMBER`: writes the page as a picture, in shades of
/// grey. A damaged file ends this run only.
///
/// `itur --draw-page FILE NUMBER SCALE` writes it as it looks, as PNG, and
/// `itur --pages FILE` the sizes of all the pages.
pub fn serve() -> bool {
    let mut args = std::env::args_os().skip(1);
    let what = args.next().unwrap_or_default();
    let what = what.to_string_lossy().into_owned();
    if !matches!(&what[..], "--scan-page" | "--draw-page" | "--pages") {
        return false;
    }
    let path = PathBuf::from(args.next().unwrap_or_default());
    let page = args.next().and_then(|n| n.to_str()?.parse().ok());
    let scale = args.next().and_then(|n| n.to_str()?.parse().ok());
    std::panic::set_hook(Box::new(|_| {}));
    let work = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let pdf = std::fs::read(path).ok()?;
            match &what[..] {
                "--scan-page" => draw(pdf, page?),
                "--draw-page" => render(pdf, page?, scale)?.into_png().ok(),
                _ => sizes(pdf),
            }
        })
        .ok()
        .and_then(|t| t.join().ok())
        .flatten();
    match work {
        Some(p) if std::io::stdout().write_all(&p).is_ok() => (),
        _ => std::process::exit(1),
    }
    true
}
fn sizes(pdf: Vec<u8>) -> Option<Vec<u8>> {
    let pdf = hayro::hayro_syntax::Pdf::new(pdf).ok()?;
    let all: Vec<_> = pdf.pages().iter().map(|p| p.render_dimensions()).collect();
    Some(json!(all).to_string().into_bytes())
}
/// The sizes of the pages of a PDF file, in points.
pub fn pages(file: &Path) -> Result<Vec<(f32, f32)>> {
    let mut c = Command::new(std::env::current_exe()?);
    c.arg("--pages").arg(file);
    let out = run(c, vec![]).ok_or("קובץ ה־PDF פגום")?;
    Ok(serde_json::from_slice(&out)?)
}
/// A page of a PDF file as a PNG picture, so many dots to a point.
pub fn picture(file: &Path, page: usize, scale: f32) -> Result<Vec<u8>> {
    let mut c = Command::new(std::env::current_exe()?);
    c.arg("--draw-page").arg(file);
    c.args([page.to_string(), scale.to_string()]);
    run(c, vec![]).ok_or_else(|| "לא ניתן להציג את העמוד".into())
}
fn render(pdf: Vec<u8>, page: usize, scale: Option<f32>) -> Option<hayro::vello_cpu::Pixmap> {
    use hayro::{
        hayro_interpret::InterpreterSettings, hayro_syntax::Pdf, vello_cpu::color::palette::css,
        PixmapSettings, RenderCache, RenderSettings,
    };
    let pdf = Pdf::new(pdf).ok()?;
    let page = pdf.pages().get(page)?;
    let (w, h) = page.render_dimensions();
    let long = w.max(h).max(1.0);
    let scale = scale.unwrap_or(300.0 / 72.0).min(LONGEST / long);
    Some(hayro::render(
        page,
        &RenderCache::new(),
        &InterpreterSettings::default(),
        &RenderSettings::default(),
        &PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: css::WHITE,
        },
    ))
}
/// A page as a PGM picture.
fn draw(pdf: Vec<u8>, page: usize) -> Option<Vec<u8>> {
    let map = render(pdf, page, None)?;
    let mut out = format!("P5\n{} {}\n255\n", map.width(), map.height()).into_bytes();
    out.extend(
        map.data_as_u8_slice().chunks_exact(4).map(|c| {
            ((c[0] as u32 * 299 + c[1] as u32 * 587 + c[2] as u32 * 114 + 500) / 1000) as u8
        }),
    );
    Some(out)
}
/// Runs a program to its end, or for as long as there is patience.
pub fn run(mut c: Command, input: Vec<u8>) -> Option<Vec<u8>> {
    c.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        // The pages are shared among the processors, and not each page.
        .env("OMP_THREAD_LIMIT", "1");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Without a window, and after whatever else the computer is doing.
        c.creation_flags(0x0800_0000 | 0x4000);
    }
    let mut child = c.spawn().ok()?;
    let mut to = child.stdin.take()?;
    std::thread::spawn(move || to.write_all(&input));
    let mut from = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut b = vec![];
        from.read_to_end(&mut b).map(|_| b)
    });
    let start = Instant::now();
    let done = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s.success(),
            Ok(None) if start.elapsed() < PATIENCE => std::thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let out = reader.join().ok()?.ok()?;
    done.then_some(out)
}
/// The text of one page.
fn page(dir: &Path, file: &Path, n: usize) -> Option<String> {
    let mut c = Command::new(std::env::current_exe().ok()?);
    c.arg("--scan-page").arg(file).arg(n.to_string());
    let picture = run(c, vec![])?;
    let mut c = Command::new(dir.join(PROGRAM));
    // From within its folder: it does not know names in Hebrew letters.
    c.current_dir(dir)
        .args(["stdin", "stdout", "-l", "heb", "--tessdata-dir", "tessdata"])
        .args(["--dpi", "300"]);
    let text = String::from_utf8(run(c, picture)?).ok()?;
    let lines = text.lines().map(|l| l.trim_matches(['\u{c}', ' ']));
    Some(
        lines
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// The place of what was read of a file. It goes by what is in the file, so
/// that a file that was moved or given another name is not read again.
fn place(home: &Path, file: &Path) -> Option<PathBuf> {
    const PART: u64 = 1 << 16;
    let mut f = std::fs::File::open(file).ok()?;
    let long = f.metadata().ok()?.len();
    let mut h = Fnv(0xcbf29ce484222325);
    h.write(&long.to_le_bytes());
    for i in 0..5 {
        f.seek(SeekFrom::Start(long.saturating_sub(PART) / 4 * i))
            .ok()?;
        let mut b = vec![];
        (&mut f).take(PART).read_to_end(&mut b).ok()?;
        h.write(&b)
    }
    Some(home.join("ocr").join(format!("{long:x}-{:016x}.json", h.0)))
}
/// Always the same, unlike the hash of the standard library.
pub struct Fnv(pub u64);
impl Hasher for Fnv {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, b: &[u8]) {
        for b in b {
            self.0 = (self.0 ^ *b as u64).wrapping_mul(1099511628211)
        }
    }
}
fn kept(place: &Path) -> (Vec<String>, bool) {
    let v: Value = std::fs::read(place)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let pages = serde_json::from_value(v["pages"].clone()).unwrap_or_default();
    (pages, v["done"] == true)
}
/// The text of a scan, if all of it was read. It may be empty.
pub fn text(home: &Path, file: &Path) -> Option<String> {
    let (pages, done) = kept(&place(home, file)?);
    done.then(|| {
        if crate::pdf::has_text(&pages) {
            pages.join("\u{c}")
        } else {
            String::new()
        }
    })
}

#[derive(Default, Clone)]
pub struct Reading {
    pub name: String,
    pub page: usize,
    pub pages: usize,
    pub left: usize,
}
/// The thread that reads the scans, one file after another.
pub struct Reader {
    pub on: Arc<AtomicBool>,
    pub now: Arc<Mutex<Reading>>,
    stop: Arc<AtomicBool>,
}
impl Drop for Reader {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed)
    }
}
impl Reader {
    /// `scans` is the list of files without text, as the index knows it.
    pub fn new(
        home: PathBuf,
        on: bool,
        scans: Arc<Mutex<Vec<PathBuf>>>,
        jobs: mpsc::Sender<Job>,
    ) -> Self {
        let me = Self {
            on: Arc::new(AtomicBool::new(on)),
            now: Default::default(),
            stop: Default::default(),
        };
        let (on, now, stop) = (me.on.clone(), me.now.clone(), me.stop.clone());
        std::thread::spawn(move || {
            // Files that could not be read are not tried again until the next time.
            let mut tried = HashSet::new();
            while !stop.load(Relaxed) {
                let next = {
                    let list = scans.lock().unwrap();
                    let mut left = list.iter().filter(|p| !tried.contains(*p));
                    let next = left.next().cloned();
                    now.lock().unwrap().left = next.iter().count() + left.count();
                    next
                };
                let (Some(file), true, Some(dir)) = (next, on.load(Relaxed), engine()) else {
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                };
                let wanted = || {
                    on.load(Relaxed) && !stop.load(Relaxed) && scans.lock().unwrap().contains(&file)
                };
                match book(&home, &dir, &file, &now, wanted) {
                    Ok(true) => {
                        tried.insert(file.clone());
                        let _ = jobs.send(Job::Scanned(file));
                    }
                    Ok(false) => (),
                    Err(_) => {
                        tried.insert(file);
                    }
                }
                *now.lock().unwrap() = Reading::default();
            }
        });
        me
    }
}
/// Reads a whole file, going on from where it was stopped. False when it was
/// stopped again.
fn book(
    home: &Path,
    dir: &Path,
    file: &Path,
    now: &Mutex<Reading>,
    wanted: impl Fn() -> bool,
) -> Result<bool> {
    let place = place(home, file).ok_or("הקובץ אינו במקומו")?;
    std::fs::create_dir_all(place.parent().ok_or("")?)?;
    let count = crate::pdf::text_of(file)?.len();
    let (mut pages, done) = kept(&place);
    if done {
        return Ok(true);
    }
    pages.truncate(count);
    let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
    let together = (cores / 2).clamp(1, 6);
    let keep = |pages: &[String], done: bool| -> Result<()> {
        let new = place.with_extension("new");
        std::fs::write(&new, json!({"pages":pages,"done":done}).to_string())?;
        Ok(std::fs::rename(new, &place)?)
    };
    while pages.len() < count {
        if !wanted() {
            return Ok(false);
        }
        {
            let mut n = now.lock().unwrap();
            n.name = file
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into();
            (n.page, n.pages) = (pages.len() + 1, count);
        }
        let from = pages.len();
        let more: Vec<Option<String>> = std::thread::scope(|s| {
            let all: Vec<_> = (from..count.min(from + together))
                .map(|n| s.spawn(move || page(dir, file, n)))
                .collect();
            all.into_iter().map(|t| t.join().ok().flatten()).collect()
        });
        // One page may be damaged. When all fail, it is the reading that fails,
        // and that is not kept as if the pages were empty.
        if more.iter().all(Option::is_none) {
            return Err("הזיהוי נכשל".into());
        }
        pages.extend(more.into_iter().map(Option::unwrap_or_default));
        keep(&pages, false)?
    }
    keep(&pages, true)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_page_is_drawn() {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/scan.pdf");
        let pdf = std::fs::read(p).unwrap();
        let p = draw(pdf.clone(), 0).unwrap();
        let head = String::from_utf8_lossy(&p[..15]).into_owned();
        assert!(head.starts_with("P5\n"), "{head}");
        let dark = p.iter().filter(|c| **c < 100).count();
        assert!(
            dark > p.len() / 200 && dark < p.len() / 3,
            "{dark} of {}",
            p.len()
        );
        assert!(draw(pdf, 9).is_none() && draw(vec![1, 2], 0).is_none());
    }
}
