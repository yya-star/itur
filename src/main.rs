// איתור: a fast search in the text of documents on the computer.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod acronyms;
mod engine;
mod files;
mod find;
mod hebrew;
mod index;
mod look;
mod ocr;
mod office;
mod pdf;
#[cfg(windows)]
mod window;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[allow(dead_code)]
const PAGE: &str = include_str!("page.html");

/// Opens a document in its own program, or shows it in its folder.
fn outside(path: &std::path::Path, folder: bool) -> Result<()> {
    #[cfg(windows)]
    return window::outside(path, folder);
    #[cfg(not(windows))]
    {
        let _ = (path, folder);
        Err("פתיחת קבצים פועלת ב־Windows בלבד".into())
    }
}
/// `itur --ipc`: requests from the input and answers to the output, a line
/// for each, for the tests and for other programs.
fn serve() -> bool {
    if std::env::args().nth(1).as_deref() != Some("--ipc") {
        return false;
    }
    let engine = match engine::Engine::open(engine::home()) {
        Ok(e) => e,
        Err(e) => {
            println!("{}", serde_json::json!({"error":e.to_string()}));
            return true;
        }
    };
    use std::io::BufRead;
    for line in std::io::stdin()
        .lock()
        .lines()
        .map_while(std::result::Result::ok)
    {
        let msg = serde_json::from_str(&line).unwrap_or_default();
        println!("{}", engine.answer(&msg))
    }
    true
}
fn main() {
    if pdf::serve() || ocr::serve() || serve() {
        return;
    }
    #[cfg(windows)]
    window::run();
    #[cfg(not(windows))]
    eprintln!("החלון פועל ב־Windows בלבד. לבדיקות: itur --ipc")
}
#[cfg(test)]
mod tests;
