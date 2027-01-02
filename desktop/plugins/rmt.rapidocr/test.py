"""Use an isolated portable library. Neither macro sends desktop input."""
from pathlib import Path
import hashlib
import io
import json
import shutil
import sqlite3
import subprocess
import tempfile
import time
import zipfile
from PIL import Image, ImageDraw, ImageFont

target = Path(__file__).resolve().parents[2] / "target"
with tempfile.TemporaryDirectory(dir=target, prefix="插件测试-") as tmp:
    root = Path(tmp)
    exe = root / "rmt-desktop.exe"
    shutil.copyfile(target / "debug/rmt-desktop.exe", exe)
    plugins = root / "plugins"
    plugins.mkdir()
    probe = plugins / "test.probe"
    probe.mkdir()
    code = root / "probe.rs"
    code.write_text(r'''
use std::io::Read;
fn main() {
    let mut data = Vec::new();
    std::io::stdin().read_to_end(&mut data).unwrap();
    let width = u32::from_be_bytes(data[16..20].try_into().unwrap());
    println!("{{\"value\":{width}}}");
}
''', encoding="utf8")
    subprocess.run(["rustc", "--edition=2024", code, "-o", probe / "probe.exe"], check=True)
    image = Image.new("RGBA", (760, 220), "white")
    ImageDraw.Draw(image).text((35, 31), "若梦兔工作台 12345678", fill="black",
                               font=ImageFont.truetype("msyh.ttc", 53))
    buf = io.BytesIO()
    image.save(buf, "PNG")
    digest = hashlib.sha256(buf.getvalue()).hexdigest()
    (root / "resources").mkdir()
    (root / "resources" / (digest + ".png")).write_bytes(buf.getvalue())
    steps = [
        dict(id="read",kind="extension",instruction="rmt.rapidocr:recognize",
             value="",source=digest,region="10,10,680,135",variable="结果"),
        dict(id="width",kind="extension",instruction="test.probe:width",
             value="",source=digest,region="10,10,680,135",variable="宽度")
    ]
    item = dict(id="m",name="图片处理",kind="macro",parent=None,steps=steps,
                variables=[dict(name="结果",type="text",value=""),dict(name="宽度",type="number",value="0")],
                rules=[dict(id="period",kind="period",interval=1,action="press",enabled=True)])
    doc = dict(version=1,items=[item],workspace=dict(tabs=[],active=None))
    db = sqlite3.connect(root / "library.sqlite3")
    db.execute("CREATE TABLE library(id INTEGER PRIMARY KEY,revision INTEGER,document TEXT)")
    db.execute("CREATE TABLE runs(id TEXT PRIMARY KEY,macro_id TEXT,started INTEGER,status TEXT,snapshot TEXT,details TEXT)")
    db.execute("INSERT INTO library VALUES(1,0,?)",(json.dumps(doc),))
    db.execute("PRAGMA user_version=1")
    db.commit()
    db.close()
    hidden = subprocess.STARTUPINFO()
    hidden.dwFlags |= subprocess.STARTF_USESHOWWINDOW
    hidden.wShowWindow = subprocess.SW_HIDE
    proc = subprocess.Popen([str(exe),"--portable",str(root)],startupinfo=hidden)
    try:
        time.sleep(2)
        db = sqlite3.connect(root / "library.sqlite3")
        def count():
            return db.execute("SELECT count(*) FROM runs").fetchone()[0]
        assert count()==0, "Missing plugin should block execution"
        with zipfile.ZipFile(target / "rmt.rapidocr-win-x64.zip") as z:
            assert z.testzip() is None
            assert not any(Path(name).name in ("node.exe", "main.mjs") for name in z.namelist())
            z.extractall(plugins)
        package = plugins / "rmt.rapidocr"
        entry = dict(id="width",label="测试宽度",section="测试",input="image",output="number")
        (probe / "plugin.json").write_text(json.dumps(dict(id="test.probe",api=1,executable="probe.exe",
            contributes=dict(instructions=[entry]))),encoding="utf8")
        deadline = time.monotonic()+18
        while True:
            row = db.execute("SELECT status,details FROM runs WHERE status!='running' LIMIT 1").fetchone()
            if row:
                break
            assert proc.poll() is None and time.monotonic()<deadline, (proc.poll(),count())
            time.sleep(.1)
        assert row[0]=="success",row
        trace = json.loads(row[1])["trace"]
        text = trace[0]["output"]["结果"]
        assert text.replace(" ","")=="若梦兔工作台12345678",text
        assert trace[1]["output"]["宽度"]==680,trace[1]
        (package / "plugin.json").rename(package / "plugin.disabled")
        time.sleep(1)
        n = count()
        time.sleep(2.2)
        assert count()==n,"Missing plugin still ran"
        saved = json.loads(db.execute("SELECT document FROM library").fetchone()[0])
        assert saved["items"][0]["steps"]==steps
        print("OK: runtime install, crop, text, integer, removal and preserved steps",text)
    finally:
        db.close()
        if proc.poll() is None:
            proc.terminate()
        proc.wait(timeout=5)
