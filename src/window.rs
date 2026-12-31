// The window, on Windows: a page in WebView2, and the engine behind it.
use crate::{engine, Result, PAGE};
use serde_json::{json, Value};
use std::{
    os::windows::process::CommandExt,
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering::SeqCst},
        mpsc, Arc,
    },
};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::WindowBuilder,
};

pub fn outside(path: &Path, folder: bool) -> Result<()> {
    let mut c = std::process::Command::new("explorer.exe");
    // A name can not hold a quote on Windows, so nothing gets out of these.
    let path = path.display();
    c.raw_arg(if folder {
        format!("/select,\"{path}\"")
    } else {
        format!("\"{path}\"")
    });
    c.spawn()?;
    Ok(())
}
fn tell(text: &str) {
    rfd::MessageDialog::new()
        .set_title("איתור")
        .set_description(text)
        .show();
}
pub fn run() {
    // The check on GitHub opens the window and ends when the page has spoken.
    let trying = std::env::args().nth(1).as_deref() == Some("--try-window");
    let home = engine::home();
    let engine = match engine::Engine::open(home.clone()) {
        Ok(e) => Arc::new(e),
        Err(e) if trying => {
            eprintln!("{e}");
            std::process::exit(3)
        }
        Err(e) => return tell(&e.to_string()),
    };
    let events = EventLoopBuilder::<String>::with_user_event().build();
    let send = |rx: mpsc::Receiver<Value>, newest: Option<Arc<AtomicU64>>| {
        let (engine, out) = (engine.clone(), events.create_proxy());
        std::thread::spawn(move || {
            for mut msg in rx {
                // A search that was already replaced by another is not done.
                let old = newest.as_ref().is_some_and(|n| {
                    msg["op"] == "search" && msg["seq"].as_u64() < Some(n.load(SeqCst))
                });
                let answer = if old {
                    json!({"seq":msg["seq"],"old":true})
                } else if msg["op"] == "pick" || msg["op"] == "pickskip" {
                    let op = if msg["op"] == "pick" { "add" } else { "skip" };
                    match rfd::FileDialog::new()
                        .set_title("בחירת תיקייה")
                        .pick_folder()
                    {
                        Some(p) => {
                            msg["op"] = json!(op);
                            msg["path"] = json!(p);
                            engine.answer(&msg)
                        }
                        None => json!({"seq":msg["seq"],"cancel":true}),
                    }
                } else {
                    engine.answer(&msg)
                };
                if out.send_event(answer.to_string()).is_err() {
                    return;
                }
            }
        });
    };
    // Searching has a thread of its own, so that nothing else holds it.
    let newest = Arc::new(AtomicU64::new(0));
    let (search, rx) = mpsc::channel();
    send(rx, Some(newest.clone()));
    let (other, rx) = mpsc::channel();
    send(rx, None);
    let (pick, rx) = mpsc::channel();
    send(rx, None);

    let window = WindowBuilder::new()
        .with_title("איתור")
        .with_inner_size(LogicalSize::new(1180., 760.))
        .with_min_inner_size(LogicalSize::new(640., 420.))
        .build(&events)
        .expect("window");
    let ready = events.create_proxy();
    let context = Box::leak(Box::new(wry::WebContext::new(Some(home.join("WebView")))));
    let web = wry::WebViewBuilder::new_with_web_context(context)
        .with_html(PAGE)
        .with_navigation_handler(|u| u == "about:blank" || u.starts_with("data:text/html"))
        .with_ipc_handler(move |req| {
            let Ok(msg) = serde_json::from_str::<Value>(req.body()) else {
                return;
            };
            if trying {
                let _ = ready.send_event("ready".into());
            }
            let _ = match msg["op"].as_str() {
                Some("search") => {
                    newest.store(msg["seq"].as_u64().unwrap_or(0), SeqCst);
                    search.send(msg)
                }
                Some("pick" | "pickskip") => pick.send(msg),
                _ => other.send(msg),
            };
        })
        .build(&window);
    let web = match web {
        Ok(w) => w,
        Err(e) if trying => {
            eprintln!("{e}");
            std::process::exit(4)
        }
        Err(e) => return tell(&format!("נדרשת סביבת Microsoft Edge WebView2\n{e}")),
    };
    let _ = web.focus();
    events.run(move |ev, _, flow| {
        *flow = ControlFlow::Wait;
        match ev {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *flow = ControlFlow::Exit,
            Event::UserEvent(s) if s == "ready" => *flow = ControlFlow::Exit,
            Event::UserEvent(s) => {
                let _ = web.evaluate_script(&format!("window.receive({s})"));
            }
            _ => (),
        }
    })
}
