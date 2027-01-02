"""No system input injection. Only our temporary receiver and recorder are addressed."""
from pathlib import Path
import ctypes as c
from ctypes import wintypes as w
import json,runpy,sqlite3,subprocess,sys,time,uuid

here=Path(__file__).resolve().parent
api=runpy.run_path(str(here/"receiver.py"))
user=api["user"]
nonce=str(uuid.uuid4())
root=here.parent/"target"/("task-"+nonce)
root.mkdir()
name="record-"+nonce
target=api["receiver"](name,100)
other=api["receiver"]("other-"+nonce,460)
user.MoveWindow.argtypes=[w.HWND,c.c_int,c.c_int,c.c_int,c.c_int,w.BOOL]
user.SetForegroundWindow.argtypes=[w.HWND]
user.GetForegroundWindow.restype=w.HWND
try:
    item=dict(id="demo",kind="macro",name="录制验证",parent=None,steps=[dict(id="s",kind="wait",value="200")],
        target={"title":name,"process":Path(sys.executable).name,"class":"Static"})
    db=sqlite3.connect(root/"library.sqlite3")
    db.execute("CREATE TABLE library(id INTEGER PRIMARY KEY,revision INTEGER,document TEXT)")
    db.execute("CREATE TABLE runs(id TEXT PRIMARY KEY,macro_id TEXT,started INTEGER,status TEXT,snapshot TEXT,details TEXT)")
    db.execute("INSERT INTO library VALUES(1,0,?)",(json.dumps(dict(version=1,items=[item],workspace=dict(tabs=["demo"],active="demo"))),))
    db.execute("PRAGMA user_version=1")
    db.commit()
    db.close()
    proc=subprocess.Popen(["pwsh","-NoProfile","-File",str(here/"workspace.ps1"),"-Fixture",nonce,"-Recorder"])
    moved=False
    switched=False
    returned=False
    focused=set()
    while proc.poll() is None:
        msg=w.MSG()
        while user.PeekMessageW(c.byref(msg),None,0,0,1):
            user.DispatchMessageW(c.byref(msg))
        if (root/"back").exists() and not returned:
            assert user.SetForegroundWindow(target)
            returned=True
        for step in ("pause","resize","switch"):
            if step not in focused and (root/("focus-"+step)).exists():
                focused.add(step)
                if user.GetForegroundWindow()!=target:
                    user.SetForegroundWindow(target)
        if not moved and (root/"resize").exists():
            assert user.MoveWindow(target,100,80,320,180,True)
            moved=True
        if not switched and (root/"switch").exists():
            switched=bool(user.SetForegroundWindow(other))
        time.sleep(.005)
    assert proc.returncode==0 and moved and switched
    db=sqlite3.connect(root/"library.sqlite3")
    assert json.loads(db.execute("SELECT document FROM library").fetchone()[0])["items"]==[item]
    assert db.execute("SELECT value FROM controls WHERE name='paused'").fetchone()==(1,)
    db.close()
    print("Verified foreground binding, badge pause, resize, focus loss, emergency and unchanged macro.")
finally:
    user.DestroyWindow(target)
    user.DestroyWindow(other)
