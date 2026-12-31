// Reading a scan from end to end, with Tesseract.
// node tests/scan.js [path of itur] [folder of tesseract, when not beside it]
const { spawn } = require("child_process");
const fs = require("fs"), os = require("os"), path = require("path"), assert = require("assert"), readline = require("readline");
const exe = path.resolve(process.argv[2]);
const dir = fs.mkdtempSync(path.join(os.tmpdir(), "itur-סריקה-"));
const docs = path.join(dir, "מסמכים");
fs.mkdirSync(docs);
fs.copyFileSync(path.join(__dirname, "data/scan.pdf"), path.join(docs, "ספר סרוק.pdf"));
const env = { ...process.env, ITUR_DATA: path.join(dir, "data") };
if (process.argv[3]) env.ITUR_OCR = path.resolve(process.argv[3]);
let child, answers;
const start = () => {
  child = spawn(exe, ["--ipc"], { env, stdio: ["pipe", "pipe", "inherit"] });
  answers = readline.createInterface({ input: child.stdout })[Symbol.asyncIterator]();
};
const ask = async (m) => {
  child.stdin.write(JSON.stringify(m) + "\n");
  const r = JSON.parse((await answers.next()).value);
  assert(!r.error, JSON.stringify([m, r]));
  return r;
};
const until = async (what, done) => {
  const end = Date.now() + 90000;
  while (!(await done())) {
    assert(Date.now() < end, what);
    await new Promise((r) => setTimeout(r, 100));
  }
};
const stop = () => new Promise((r) => (child.on("exit", r), child.stdin.end()));
(async () => {
  start();
  const find = async (q, more) => (await ask({ op: "search", q, prefix: true, ...more })).hits;
  try {
    await ask({ op: "add", path: docs });
    await until("indexed", async () => !(await ask({ op: "state" })).busy);
    let s = await ask({ op: "state" });
    assert(s.ocr.there, "tesseract is there");
    assert.equal((await find("המתקין")).length, 0, "not read before it is asked for");
    const from = Date.now();
    await ask({ op: "ocr", on: true });
    await until("read", async () => (await find("המתקין")).length === 1);
    console.log(`2 pages in ${((Date.now() - from) / 1000).toFixed(1)}s`);
    const words = "התחלה מהירה הפעילו לתיקייה מקומית ופתחו המתקין פועל למשתמש הנוכחי".split(" ");
    const good = [];
    for (const w of words) if ((await find(w)).length) good.push(w);
    assert(good.length >= words.length - 1, "found only " + good);
    assert.equal((await find("התחלה מהירה", { how: "phrase" }))[0].page, 1);
    assert.equal((await find("מהמסך"))[0].page, 2, "the second page, in columns");
    const t = await ask({ op: "text", path: path.join(docs, "ספר סרוק.pdf"), q: "המתקין" });
    assert(t.why.includes("זוהה") && t.total >= 1);
    assert.equal((await ask({ op: "problems" })).total, 0);
    // The index is made anew, and the file is moved: it is not read again.
    fs.renameSync(path.join(docs, "ספר סרוק.pdf"), path.join(docs, "שם אחר.pdf"));
    await stop();
    start();
    await ask({ op: "ocr", on: false });
    await ask({ op: "anew" });
    await until("anew", async () => !(await ask({ op: "state" })).busy);
    assert.equal((await find("המתקין"))[0].name, "שם אחר.pdf");
    console.log("scan: ok");
  } catch (e) {
    console.error(e);
    process.exitCode = 1;
  }
  await stop();
  fs.rmSync(dir, { recursive: true, force: true, maxRetries: 5 });
})();
