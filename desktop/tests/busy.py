"""Delay painting inside a disposable target. Verify cancellation before the paint returns."""
import ctypes as c
from ctypes import wintypes as w
import json, runpy, sqlite3, subprocess, sys, time, uuid
from pathlib import Path

here = Path(__file__).resolve().parent
api = runpy.run_path(str(here/"receiver.py"))
user = api["user"]
nonce = str(uuid.uuid4())
root = here.parent/"target"/("task-"+nonce)
root.mkdir()
(root/"unfocused").touch()
name = "busy-"+nonce
item = dict(id="demo",kind="macro",name="繁忙窗口",parent=None,limit="400",
    target={"title":name,"class":"Static","process":Path(sys.executable).name},
    variables=[dict(id="frame",name="画面",type="image",value="")],
    steps=[dict(id="down",kind="press",keyMode="down",value="F"),
           dict(id="delay",kind="wait",value="100"),
           dict(id="paint",kind="capture",value="",variable="画面"),
           dict(id="after",kind="press",value="G")])
doc = dict(version=1,items=[item],workspace=dict(tabs=["demo"],active="demo"))
path = root/"library.sqlite3"
db = sqlite3.connect(path)
db.execute("CREATE TABLE library(id INTEGER PRIMARY KEY,revision INTEGER,document TEXT)")
db.execute("CREATE TABLE runs(id TEXT PRIMARY KEY,macro_id TEXT,started INTEGER,status TEXT,snapshot TEXT,details TEXT)")
db.execute("INSERT INTO library VALUES(1,0,?)",(json.dumps(doc),))
db.execute("PRAGMA user_version=1")
db.commit()
db.close()

target = api["receiver"](name,100)
other = api["receiver"]("other-"+nonce,460)
events, observed = [], []
callback = c.WINFUNCTYPE(c.c_ssize_t,w.HWND,w.UINT,w.WPARAM,w.LPARAM)
user.SetWindowLongPtrW.argtypes = [w.HWND,c.c_int,c.c_void_p]
user.SetWindowLongPtrW.restype = c.c_void_p
user.CallWindowProcW.argtypes = [c.c_void_p,w.HWND,w.UINT,w.WPARAM,w.LPARAM]
user.CallWindowProcW.restype = c.c_ssize_t

@callback
def delay(hwnd,msg,wp,lp):
    if len(events)==1 and msg in (0xf,0x317,0x318) and not observed:
        time.sleep(1)
        with sqlite3.connect(path.as_uri()+"?mode=ro",uri=True) as reader:
            observed.append(reader.execute("SELECT status FROM runs").fetchall())
        reader.close()
        time.sleep(1)
    return user.CallWindowProcW(old,hwnd,msg,wp,lp)

old = user.SetWindowLongPtrW(target,-4,c.cast(delay,c.c_void_p))
assert old
try:
    with subprocess.Popen(["pwsh","-NoProfile","-File",str(here/"workspace.ps1"),"-Fixture",nonce,"-Focus"]) as proc:
        msg = w.MSG()
        while True:
            done = proc.poll() is not None
            while user.PeekMessageW(c.byref(msg),None,0,0,1):
                if msg.hWnd in (target,other) and msg.message in (256,257) and msg.wParam in (70,71):
                    events.append((msg.hWnd,msg.message,msg.wParam,msg.time))
                user.DispatchMessageW(c.byref(msg))
            if done:
                break
            time.sleep(.003)
    assert proc.returncode==0
    assert [e[:3] for e in events]==[(target,256,70),(target,257,70)],events
    elapsed = (events[1][3]-events[0][3]) % 2**32
    print("Status during paint:",observed,"release queued after (ms):",elapsed)
    assert observed==[[("stopped",)]] and 250<=elapsed<800
    db=sqlite3.connect(path)
    [(status,raw)]=db.execute("SELECT status,details FROM runs").fetchall()
    assert status=="stopped" and "最长运行时间" in json.loads(raw)["error"],raw
    assert [e["id"] for e in json.loads(raw)["trace"]]==["down","delay","paint"]
    assert not list((root/"resources").glob("*.png"))
    db.close()
finally:
    user.SetWindowLongPtrW(target,-4,old)
    user.DestroyWindow(target)
    user.DestroyWindow(other)
