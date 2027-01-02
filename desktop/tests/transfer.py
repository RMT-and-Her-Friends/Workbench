"""Native picker round trip, confined to two generated portable libraries."""
import ctypes as c
from ctypes import wintypes as w
import runpy
import time
import hashlib
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import uuid
import zipfile
from PIL import Image

here=Path(__file__).resolve().parent
if sys.argv[1:2]==["--verify"]:
    path=here.parent/"target"/("task-"+str(uuid.UUID(sys.argv[2])))/"destination"/"library.sqlite3"
    db=sqlite3.connect(path.as_uri()+"?mode=ro",uri=True)
    doc=json.loads(db.execute("SELECT document FROM library").fetchone()[0])
    parent,child=doc["items"]
    assert parent["enabled"] and not child["enabled"]
    assert parent["target"]["title"]=="port-"+sys.argv[2]
    assert parent["id"]!="parent" and child["id"]!="child"
    assert parent["steps"][2]["callee"]==child["id"]
    assert db.execute("SELECT count(*) FROM runs").fetchone()==(1,)
    status,details=db.execute("SELECT status,details FROM runs").fetchone()
    trace=json.loads(details)["trace"]
    assert status=="success" and trace[0]["output"]["命中"] is True
    assert json.loads(details)["source"]=="触发测试"
    assert [e["value"] for e in trace if e["value"]==500]==[500]*3
    assert trace[-1]["macroId"]==child["id"] and trace[-1]["value"]==750
    db.close()
    sys.exit()
nonce=str(uuid.uuid4())
root=here.parent/"target"/("task-"+nonce)
source=root/"source"
destination=root/"destination"
resource=source/"resources"
resource.mkdir(parents=True)
Image.new("RGBA",(30,20),"red").save(root/"red.png")
data=(root/"red.png").read_bytes()
asset=hashlib.sha256(data).hexdigest()
(resource/(asset+".png")).write_bytes(data)
base=dict(version=1,workspace=dict(active="@archive",tabs=["@archive"]),items=[])
for folder in [source,destination]:
    folder.mkdir(exist_ok=True)
    doc=dict(base)
    if folder==source:
        doc["items"]=[
            dict(id="parent",parent=None,kind="macro",name="补给测试",enabled=True,delay="200",target=dict(title="old",process="old",**{"class":"Static"}),
                rules=[dict(id="f6",kind="device",button="F6",enabled=True,action="press")],
                variables=[dict(name="基础延时",value="250"),dict(id="hit",name="命中",type="boolean",value="false")],steps=[
                dict(id="search",kind="findColor",value="#FF0000",source=asset,variable="命中"),
                dict(id="repeat",kind="loop",value="3",children=[
                    dict(id="key",kind="press",value="F"),
                    dict(id="delay",kind="wait",value="=$基础延时 * 2")]),
                dict(id="call",kind="call",callee="child",value="")]),
            dict(id="child",parent=None,kind="macro",name="等待测试",enabled=False,steps=[dict(id="s",kind="wait",value="750")])]
    db=sqlite3.connect(folder/"library.sqlite3")
    db.execute("CREATE TABLE library(id INTEGER PRIMARY KEY,revision INTEGER,document TEXT)")
    db.execute("CREATE TABLE runs(id TEXT PRIMARY KEY,macro_id TEXT,started INTEGER,status TEXT,snapshot TEXT,details TEXT)")
    db.execute("INSERT INTO library VALUES(1,0,?)",(json.dumps(doc),))
    db.execute("PRAGMA user_version=1")
    db.commit()
    db.close()
api=runpy.run_path(str(here/"receiver.py"))
user=api["user"]
target=api["receiver"]("port-"+nonce,80)
other=api["receiver"]("other-"+nonce,380)
events={target:[],other:[]}
try:
    with subprocess.Popen(["pwsh","-NoProfile","-File",str(here/"workspace.ps1"),"-Fixture",nonce,"-Transfer"]) as proc:
        msg=w.MSG()
        while proc.poll() is None:
            while user.PeekMessageW(c.byref(msg),None,0,0,1):
                if msg.hWnd in events and msg.message in (256,257):
                    events[msg.hWnd].append((msg.message,msg.wParam))
                user.DispatchMessageW(c.byref(msg))
            time.sleep(.002)
    assert proc.returncode==0
    assert events[target]==[(256,70),(257,70)]*3 and not events[other],events
finally:
    user.DestroyWindow(target)
    user.DestroyWindow(other)
with zipfile.ZipFile(root/"export.rmtp") as share:
    assert share.read("resources/"+asset+".png")==data
    manifest=json.loads(share.read("manifest.json"))
    assert manifest["kind"]=="scheme" and "target" not in manifest["payload"]["document"]["items"][0]
db=sqlite3.connect(destination/"library.sqlite3")
loaded=json.loads(db.execute("SELECT document FROM library").fetchone()[0])
assert [i["id"] for i in loaded["items"]]==["parent","child"]
assert db.execute("SELECT count(*) FROM runs").fetchone()[0]==0
assert (destination/"resources"/(asset+".png")).read_bytes()==data
for folder in [source,destination]:
    [copy]=(folder/"recovery").glob("v1-*.sqlite3")
    old=sqlite3.connect(copy.as_uri()+"?mode=ro",uri=True)
    assert old.execute("PRAGMA user_version").fetchone()==(1,)
    assert old.execute("PRAGMA quick_check").fetchone()==("ok",)
    assert old.execute("SELECT revision FROM library").fetchone()==(0,)
    old.close()
assert db.execute("PRAGMA user_version").fetchone()==(3,)
print("Native upgrade, archive transfer and backup restore passed.")
db.close()
if sys.argv[1:2]==["--sandbox"]:
    print(str(root/"export.rmtp"))
