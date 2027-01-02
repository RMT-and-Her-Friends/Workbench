"""Run only wait actions in a fresh portable library."""
from pathlib import Path
import json
import sqlite3
import subprocess
import time
import uuid

here = Path(__file__).resolve().parent
nonce = str(uuid.uuid4())
root = here.parent / "target" / ("task-" + nonce)
root.mkdir()
items=[dict(id="folder",kind="folder",parent=None,name="停用文件夹",steps=[],enabled=False)]
for name,kind in [("启动","startup"),("单次","once"),("周期","period"),("被停用","startup"),("手动测试",None)]:
    items.append(dict(id=name,name=name,kind="macro",parent="folder" if name=="被停用" else None,
        steps=[dict(id="wait",value="50",kind="wait")],
        rules=[dict(id=name,kind=kind,at=int(time.time()*1000),interval=1,action="press",enabled=True)] if kind else []))
doc=dict(version=1,items=items,workspace=dict(tabs=[],active=None))
db=sqlite3.connect(root/"library.sqlite3")
db.execute("CREATE TABLE library(id INTEGER PRIMARY KEY,revision INTEGER,document TEXT)")
db.execute("CREATE TABLE runs(id TEXT PRIMARY KEY,macro_id TEXT,started INTEGER,status TEXT,snapshot TEXT,details TEXT)")
db.execute("INSERT INTO library VALUES(1,0,?)",(json.dumps(doc),))
db.execute("PRAGMA user_version=1")
db.commit()
db.close()
subprocess.run(["pwsh","-NoProfile","-File",str(here/"workspace.ps1"),"-Fixture",nonce,"-Schedule"],check=True)
db=sqlite3.connect(root/"library.sqlite3")
rows=list(db.execute("SELECT macro_id,status,started FROM runs ORDER BY rowid"))
print(rows)
ids=[row[0] for row in rows]
assert all(row[1]=="success" for row in rows)
assert ids.count("启动")==2 and ids.count("单次")==1 and ids.count("被停用")==0
assert ids.count("手动测试")==2 and ids.count("周期")>=2
for name,_,start in rows:
    if name=="手动测试":
        assert not any(k=="周期" and start<=t<start+1100 for k,_,t in rows)
db.close()
