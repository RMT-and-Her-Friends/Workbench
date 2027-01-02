"""Crash during a wait, with and without a key held only in a disposable receiver."""
from pathlib import Path
import ctypes as c
from ctypes import wintypes as w
import json
import runpy
import sqlite3
import subprocess
import sys
import time
import uuid

here=Path(__file__).resolve().parent
if len(sys.argv)==1:
    for mode in ("wait","hold"):
        subprocess.run([sys.executable,"-I","-B","-X","utf8",__file__,mode],check=True)
    sys.exit()
hold=sys.argv[1]=="hold"
nonce=str(uuid.uuid4())
root=here.parent/"target"/("task-"+nonce)
root.mkdir()
items=[dict(kind="macro",name="中断验证",parent=None,id="root",steps=[dict(kind="wait",value="60000",id="wait")],
            rules=[dict(id="start",kind="startup",action="press",enabled=True)])]
if hold:
    name="hold-"+nonce
    items[0]["target"]={"title":name,"class":"Static","process":Path(sys.executable).name}
    items[0]["steps"].insert(0,dict(id="down",kind="press",keyMode="down",value="H"))
    items[0]["steps"].append(dict(id="up",kind="press",keyMode="up",value="H"))
    (root/"hold").touch()
db=sqlite3.connect(root/"library.sqlite3")
db.execute("CREATE TABLE library(id INTEGER PRIMARY KEY,revision INTEGER,document TEXT)")
db.execute("CREATE TABLE runs(id TEXT PRIMARY KEY,macro_id TEXT,started INTEGER,status TEXT,snapshot TEXT,details TEXT)")
db.execute("INSERT INTO library VALUES(1,0,?)",(json.dumps(dict(version=1,items=items,workspace=dict(tabs=["root"],active="root"))),))
db.execute("PRAGMA user_version=1")
db.commit()
db.close()
cmd=["pwsh","-NoProfile","-File",str(here/"workspace.ps1"),"-Fixture",nonce,"-Crash"]
if hold:
    api=runpy.run_path(str(here/"receiver.py"))
    user=api["user"]
    target=api["receiver"](name,100)
    other=api["receiver"]("other-"+nonce,460)
    events=[]
    try:
        with subprocess.Popen(cmd) as proc:
            msg=w.MSG()
            while True:
                done=proc.poll() is not None
                while user.PeekMessageW(c.byref(msg),None,0,0,1):
                    if msg.hWnd in (target,other) and msg.message in (256,257):
                        events.append((msg.hWnd,msg.message,msg.wParam))
                        if events==[(target,256,72)]:
                            (root/"received").touch()
                    user.DispatchMessageW(c.byref(msg))
                if done:
                    break
                time.sleep(.005)
        assert proc.returncode==0
        assert events in ([(target,256,72)],[(target,256,72),(target,257,72)]),events
        print("Target received H release after process termination:",len(events)==2)
    finally:
        user.DestroyWindow(target)
        user.DestroyWindow(other)
else:
    subprocess.run(cmd,check=True)
db=sqlite3.connect(root/"library.sqlite3")
assert list(db.execute("SELECT macro_id,status FROM runs"))==[("root","interrupted")]
assert db.execute("SELECT value FROM controls WHERE name='paused'").fetchone()==(1,)
assert json.loads(db.execute("SELECT document FROM library").fetchone()[0])["items"]==items
db.close()
print("Interrupted instance recorded, no startup replay, automatic triggers paused.")
