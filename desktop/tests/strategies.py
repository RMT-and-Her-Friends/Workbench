"""Desktop smoke test with an isolated portable library and wait-only macros."""
import json
import shutil
import sqlite3
import subprocess
import tempfile
import time
from pathlib import Path

desktop = Path(__file__).resolve().parents[1]
with tempfile.TemporaryDirectory(dir=desktop / "target", prefix="strategy-") as temp:
    root = Path(temp)
    exe = root / "rmt-desktop.exe"
    shutil.copyfile(desktop / "target/debug/rmt-desktop.exe", exe)
    plugins = root / "strategy-plugins"
    plugins.mkdir()
    (plugins / "twice.json").write_text(json.dumps({
        "id": "example.twice", "label": "执行两次",
        "actions": [{"kind": "count", "count": 2}]
    }), encoding="utf-8")
    items = [dict(id=k, name=k, kind="macro", parent=None,
                  steps=[dict(id="wait", kind="wait", value="15")])
             for k in ("owner", "a", "b", "c")]
    items[0]["rules"] = [dict(id="onBoot", kind="startup", enabled=True, action="press",
        actions=[dict(kind="count", target="a", count=3),
                 dict(kind="example.twice", target="b"),
                 dict(kind="continuous", target="c"),
                 dict(kind="pause", target="c"),
                 dict(kind="resume", target="c"),
                 dict(kind="stop", target="c")])]
    db = sqlite3.connect(root / "library.sqlite3")
    db.execute("CREATE TABLE library(id INTEGER PRIMARY KEY,revision INTEGER,document TEXT)")
    db.execute("CREATE TABLE runs(id TEXT PRIMARY KEY,macro_id TEXT,started INTEGER,status TEXT,snapshot TEXT,details TEXT)")
    doc = dict(version=1, items=items, workspace=dict(tabs=[], active=None))
    db.execute("INSERT INTO library VALUES(1,0,?)", (json.dumps(doc),))
    db.execute("PRAGMA user_version=1")
    db.commit()
    db.close()
    hidden = subprocess.STARTUPINFO()
    hidden.dwFlags |= subprocess.STARTF_USESHOWWINDOW
    hidden.wShowWindow = subprocess.SW_HIDE
    proc = subprocess.Popen([str(exe), "--portable", str(root)], startupinfo=hidden)
    try:
        db = sqlite3.connect(root / "library.sqlite3")
        deadline = time.monotonic() + 12
        while True:
            rows = db.execute("SELECT macro_id,status,details FROM runs").fetchall()
            if len(rows) >= 3 and all(s != "running" for _,s,_ in rows):
                break
            assert time.monotonic() < deadline and proc.poll() is None, (proc.poll(), rows)
            time.sleep(.1)
        assert sorted((k,s) for k,s,_ in rows) == [("a","success"),("b","success"),("c","stopped")],rows
        counts = {k:len(json.loads(d)["trace"]) for k,s,d in rows}
        assert counts["a"] == 3 and counts["b"] == 2, counts
        print("OK: startup combo, three waits, two plugin waits, continuous run stopped", counts)
    finally:
        db.close()
        if proc.poll() is None:
            proc.terminate()
        proc.wait(timeout=5)
