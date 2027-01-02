"""Build the primary macro through the desktop UI, starting with no database."""
import ctypes as c
from ctypes import wintypes as w
import json, runpy, sqlite3, subprocess, sys, time, uuid
from pathlib import Path

here=Path(__file__).resolve().parent
api=runpy.run_path(str(here/"receiver.py"))
user=api["user"]
nonce=str(uuid.uuid4())
root=here.parent/"target"/("task-"+nonce)
root.mkdir()
if sys.argv[1:]==["--variables"]:
    (root/"variables").touch()
    child=dict(id="child",name="计算延时",kind="macro",parent=None,
        variables=[dict(id="base",name="基础延时",value="10",parameter=True,output=True)],
        steps=[dict(id="double",kind="set",variable="基础延时",value="=$基础延时 * 2")])
    caller=dict(id="caller",name="调用测试",kind="macro",parent=None,
        variables=[dict(name="等待值",value="250")],
        steps=[dict(id="invoke",kind="call",callee="child",value="",bindings={"base":"$等待值"},outputs={"base":"等待值"}),
               dict(id="wait",kind="wait",value="$等待值")])
    db=sqlite3.connect(root/"library.sqlite3")
    db.execute("CREATE TABLE library(id INTEGER PRIMARY KEY,revision INTEGER,document TEXT)")
    db.execute("CREATE TABLE runs(id TEXT PRIMARY KEY,macro_id TEXT,started INTEGER,status TEXT,snapshot TEXT,details TEXT)")
    db.execute("INSERT INTO library VALUES(1,0,?)",(json.dumps(dict(version=1,items=[child,caller],workspace=dict(tabs=["child"],active="child"))),))
    db.execute("PRAGMA user_version=1")
    db.commit()
    db.close()
    subprocess.run(["pwsh","-NoProfile","-File",str(here/"workspace.ps1"),"-Fixture",nonce,"-Compose"],check=True)
    db=sqlite3.connect(root/"library.sqlite3")
    child,caller=json.loads(db.execute("SELECT document FROM library").fetchone()[0])["items"]
    assert child["variables"][0]["name"]==child["steps"][0]["variable"]=="单次延时"
    assert child["steps"][0]["value"]=="=$单次延时 * 2"
    [(status,details)]=db.execute("SELECT status,details FROM runs").fetchall()
    assert status=="success" and json.loads(details)["trace"][-1]["value"]==500,details
    db.close()
    print("Parameter rename, undo, redo and caller result 250 -> 500 passed.")
    sys.exit()
if sys.argv[1:]==["--folders"]:
    (root/"folders").touch()
    subprocess.run(["pwsh","-NoProfile","-File",str(here/"workspace.ps1"),"-Fixture",nonce,"-Compose"],check=True)
    db=sqlite3.connect(root/"library.sqlite3")
    doc=json.loads(db.execute("SELECT document FROM library").fetchone()[0])
    assert sorted(i["name"] for i in doc["items"])==sorted(["临时分组","任务甲","任务乙"])
    assert all(i["parent"] is None for i in doc["items"]) and not doc.get("trash")
    db.close()
    print("Selected both macros, moved to root, filtered, recycled and restored both.")
    sys.exit()
if sys.argv[1:]==["--paste"]:
    (root/"paste").touch()
    subprocess.run(["pwsh","-NoProfile","-File",str(here/"workspace.ps1"),"-Fixture",nonce,"-Compose"],check=True)
    db=sqlite3.connect(root/"library.sqlite3")
    source,copy=json.loads(db.execute("SELECT document FROM library").fetchone()[0])["items"]
    assert source["steps"][0]["id"]!=copy["steps"][0]["id"]
    assert copy["steps"][0]["children"][1]["value"]=="=$基础延时 * 2"
    assert [(v["name"],v["value"]) for v in copy["variables"]]==[("基础延时","250")]
    db.close()
    print("Cross-macro copy, paste, undo, redo and variable readback passed.")
    sys.exit()
record=sys.argv[1:]==["--record"]
if record:
    (root/"record").touch()
target=api["receiver"]("compose-"+nonce,80)
other=api["receiver"]("other-"+nonce,380)
events=[]
try:
    with subprocess.Popen(["pwsh","-NoProfile","-File",str(here/"workspace.ps1"),"-Fixture",nonce,"-Compose"]) as proc:
        msg=w.MSG()
        while proc.poll() is None:
            while user.PeekMessageW(c.byref(msg),None,0,0,1):
                if msg.hWnd in (target,other) and msg.message in (256,257) and msg.wParam==70:
                    events.append((msg.hWnd,msg.message))
                user.DispatchMessageW(c.byref(msg))
            time.sleep(.003)
    assert proc.returncode==0
    assert events==[(target,256),(target,257)]*(2 if record else 6),events
    db=sqlite3.connect(root/"library.sqlite3")
    doc=json.loads(db.execute("SELECT document FROM library").fetchone()[0])
    [item]=doc["items"]
    if record:
        assert [s["kind"] for s in item["steps"]]==["press","wait","press"]
        assert item["steps"][1]["value"]=="250"
        assert db.execute("SELECT status FROM runs").fetchall()==[("success",)]
        db.close()
        print("Recording, review, insert, undo/redo, edit and replay passed. Two F pairs, no control input.")
        sys.exit()
    assert item["name"]=="补给测试" and item["delay"]=="200"
    assert item["rules"][0]["button"]=="F6" and item["rules"][0]["enabled"]
    assert item["steps"][0]["children"][1]["value"]=="=$基础延时 * 2"
    runs=db.execute("SELECT status,details FROM runs ORDER BY rowid").fetchall()
    assert [status for status,_ in runs]==["success","success","stopped"]
    for (_,raw),source in zip(runs,["触发测试","调试"]):
        record=json.loads(raw)
        assert record["source"]==source
        assert [e["value"] for e in record["trace"]]==[3,"F",500,"F",500,"F",500]
    assert (root/"supply.rmtp").is_file()
    print("Created from blank, trigger test + debug, six F pairs, control received none. Stop, restart, export OK.")
    db.close()
finally:
    user.DestroyWindow(target)
    user.DestroyWindow(other)
