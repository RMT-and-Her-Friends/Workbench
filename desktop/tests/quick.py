"""Start a wait-only test macro from the wheel and control it from the island."""
from pathlib import Path
import json
import sqlite3
import subprocess
import uuid

here=Path(__file__).resolve().parent
nonce=str(uuid.uuid4())
root=here.parent/"target"/("task-"+nonce)
root.mkdir()
items=[dict(kind="folder",name="测试",parent=None,id="root",steps=[],wheel=["m"],panel=["m"]),
    dict(kind="macro",parent="root",id="m",name="等待示例",rules=[dict(id="phrase",kind="string",action="press",sequence="开始",enabled=True)],steps=[dict(kind="wait",id="hold",value="60000")])]
db=sqlite3.connect(root/"library.sqlite3")
db.execute("CREATE TABLE library(id INTEGER PRIMARY KEY,revision INTEGER,document TEXT)")
db.execute("CREATE TABLE runs(id TEXT PRIMARY KEY,macro_id TEXT,started INTEGER,status TEXT,snapshot TEXT,details TEXT)")
db.execute("INSERT INTO library VALUES(1,0,?)",(json.dumps(dict(version=1,items=items,workspace=dict(tabs=["root"],active="root"))),))
db.execute("PRAGMA user_version=1")
db.commit()
db.close()
subprocess.run(["pwsh","-NoProfile","-File",str(here/"workspace.ps1"),"-Fixture",nonce,"-Quick"],check=True)
db=sqlite3.connect(root/"library.sqlite3")
assert list(db.execute("SELECT macro_id,status FROM runs"))==[("m","stopped")]*2
assert [json.loads(row[0])["source"] for row in db.execute("SELECT details FROM runs ORDER BY rowid")]==["轮盘","字串"]
db.close()
print("Wheel, panel, minimize, island resume/stop and shutdown passed.")
