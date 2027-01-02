"""Overlapping pause causes. Only deliver F to the bound disposable window."""
import ctypes as c
from ctypes import wintypes as w
import json, runpy, sqlite3, subprocess, sys, time, uuid
from pathlib import Path

here = Path(__file__).resolve().parent
if len(sys.argv)==1:
    for order in ("focus-first","manual-first","stop","continue","switch","limit-key","limit-drag","switch-key"):
        subprocess.run([sys.executable,"-I","-B","-X","utf8",__file__,order],check=True)
    sys.exit()
resume = sys.argv[1]=="manual-first"
policy = sys.argv[1] if sys.argv[1] in ("stop","continue") else "pause"
mid_key = sys.argv[1]=="switch-key"
switch = mid_key or sys.argv[1]=="switch"
limited = sys.argv[1] in ("limit-key","limit-drag")
drag = sys.argv[1]=="limit-drag"
api = runpy.run_path(str(here/"receiver.py"))
user = api["user"]
user.SetForegroundWindow.argtypes = [w.HWND]
user.GetForegroundWindow.restype = w.HWND
nonce = str(uuid.uuid4())
root = here.parent/"target"/("task-"+nonce)
root.mkdir()
name = "focus-"+nonce
item = dict(id="demo", kind="macro", name="暂停验证", parent=None, focus=policy,
            steps=[dict(id="a", kind="wait", value="300"), dict(id="b", kind="press", value="F")],
            target={"title":name, "class":"Static", "process":Path(sys.executable).name})
if limited:
    action = dict(kind="drag",value="10,10",end="90,30") if drag else dict(kind="press",value="F")
    item.update(focus="continue",limit="300",steps=[
        dict(id="long",duration="3000",**action), dict(id="after",kind="press",value="F")])
if switch:
    item.update(focus="stop", rules=[dict(id="once",kind="once",enabled=True,
        at=int(time.time()*1000)+4000,action="press")], steps=[
        dict(id="down",kind="press",keyMode="down",value="F"),
        dict(id="wait",kind="wait",value="5000"),
        dict(id="up",kind="press",keyMode="up",value="F"),
        dict(id="after",kind="press",value="F")])
    (root/"switch").touch()
    if mid_key:
        item["steps"]=[dict(id="long",kind="press",value="F",duration="3000"),item["steps"][-1]]
doc = dict(version=1, items=[item], workspace=dict(tabs=["demo"], active="demo"))
db = sqlite3.connect(root/"library.sqlite3")
db.execute("CREATE TABLE library(id INTEGER PRIMARY KEY,revision INTEGER,document TEXT)")
db.execute("CREATE TABLE runs(id TEXT PRIMARY KEY,macro_id TEXT,started INTEGER,status TEXT,snapshot TEXT,details TEXT)")
db.execute("INSERT INTO library VALUES(1,0,?)", (json.dumps(doc),))
db.execute("PRAGMA user_version=1")
db.commit()
db.close()
target = api["receiver"](name,100)
if resume:
    (root/"manual-first").touch()
if policy!="pause" or limited:
    (root/"unfocused").touch()
other = api["receiver"]("other-"+nonce,460)
events = []
stage = None
start = time.monotonic()
try:
    with subprocess.Popen(["pwsh","-NoProfile","-File",str(here/"workspace.ps1"),"-Fixture",nonce,"-Focus"]) as proc:
        msg = w.MSG()
        while proc.poll() is None:
            while user.PeekMessageW(c.byref(msg),None,0,0,1):
                if msg.hWnd in (target,other) and (
                    (msg.message in (256,257) and msg.wParam==70) or (drag and msg.message in (513,514))
                ):
                    events.append((stage,msg.hWnd,msg.message,msg.wParam,time.monotonic()-start))
                    if switch and len(events)==1 and user.GetForegroundWindow()==target:
                        time.sleep(.15)
                        stage = "lost"
                        start = time.monotonic()
                        user.SetForegroundWindow(other)
                        if user.GetForegroundWindow()!=other:
                            stage = "switch-failed"
                user.DispatchMessageW(c.byref(msg))
            if switch and stage in ("lost","switch-failed"):
                time.sleep(.005)
                continue
            for step in ("resume","other","target"):
                if (root/step).exists():
                    if step != stage:
                        stage = step
                        window = other if step=="other" else target
                        user.SetForegroundWindow(window)
                        start = time.monotonic()
                    current = user.GetForegroundWindow()
                    ready = root/(step+"-ok")
                    if ready.exists():
                        break
                    if current!=window:
                        start = time.monotonic()
                        user.SetForegroundWindow(window)
                        time.sleep(.05)
                    if time.monotonic()-start >= (.55 if step=="target" else .1):
                        ready.touch()
                    break
            time.sleep(.005)
    assert proc.returncode==0,events
    if limited:
        expected = [(513,1),(514,0)] if drag else [(256,70),(257,70)]
        assert [e[1:4] for e in events]==[(target,msg,key) for msg,key in expected],events
        elapsed = events[1][-1]-events[0][-1]
        print(sys.argv[1],"held (ms):",round(elapsed*1000))
        assert .20<elapsed<.60,events
    elif switch:
        assert [e[:4] for e in events]==[("target",target,256,70),("lost",target,257,70)],events
        assert events[-1][-1]<1,events
        print("Release after focus loss (ms):",round(events[-1][-1]*1000))
    elif policy=="continue":
        assert [e[:4] for e in events]==[(None,target,256,70),(None,target,257,70)],events
    elif resume:
        assert [e[:4] for e in events]==[("resume",target,256,70),("resume",target,257,70)],events
        assert events[0][-1] >= .28,events
    else:
        assert not events,events
    db = sqlite3.connect(root/"library.sqlite3")
    status = db.execute("SELECT status FROM runs").fetchall()
    if limited or mid_key:
        assert status==[("unknown",)],status
        data=json.loads(db.execute("SELECT details FROM runs").fetchone()[0])
        reason="目标窗口失焦" if mid_key else "最长运行时间"
        assert reason in data["error"] and [e["id"] for e in data["trace"]]==["long"],data
        assert data["trace"][0]["unknown"],data
    else:
        assert status==[("success" if resume or policy=="continue" else "stopped",)],status
    if policy=="stop" or switch:
        data = db.execute("SELECT details FROM runs").fetchone()[0]
        assert "目标窗口失焦" in data,data
        if switch and not mid_key:
            assert [e["id"] for e in json.loads(data)["trace"]]==["down","wait"],data
    db.close()
    print(sys.argv[1], status, "Target events:",len(events), "after refocus (s):",[round(e[-1],3) for e in events] if resume else "-")
finally:
    user.DestroyWindow(target)
    user.DestroyWindow(other)
