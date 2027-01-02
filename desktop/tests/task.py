"""Exercise the actual webview and count posted key events at two owned HWNDs."""
import ctypes as c
from ctypes import wintypes as w
import json
from pathlib import Path
import sqlite3
import subprocess
import time
import uuid

here = Path(__file__).resolve().parent
nonce = str(uuid.uuid4())
root = here.parent / "target" / ("task-" + nonce)
root.mkdir()
import runpy
receiver_api = runpy.run_path(str(here/"receiver.py"))
user, receiver = receiver_api["user"], receiver_api["receiver"]

def exercise():
    import sys
    import hashlib
    from PIL import Image, ImageDraw, ImageFont
    sample = Image.new("RGBA", (480,100), "white")
    ImageDraw.Draw(sample).text((18,10),"12345678",fill="black",font=ImageFont.truetype("arial.ttf",60))
    resource=root/"resources"
    resource.mkdir()
    sample.save(root/"sample.png")
    data=(root/"sample.png").read_bytes()
    digest=hashlib.sha256(data).hexdigest()
    (resource/(digest+".png")).write_bytes(data)
    item = dict(id="test", kind="macro", name="补给测试", parent=None, delay="200",
                target={"class":"Static","title":nonce,"process":Path(sys.executable).name},
                variables=[dict(name="基础延时", value="250")],
                steps=[dict(id="repeat", kind="loop", value="3", children=[
                    dict(id="key", kind="press", value="F"),
                    dict(id="delay", kind="wait", value="=$基础延时 * 2", breakpoint=True)])])
    flow = dict(id="flow", kind="macro", name="流程测试", parent=None, target=item["target"],
                variables=[dict(name="次数",value="0")],steps=[
        dict(id="pre",kind="loop",mode="while",value="=$次数 < 0",children=[
            dict(id="skipKey",kind="press",value="F")]),
        dict(id="post",kind="loop",mode="until",value="=$次数 >= 3",children=[
            dict(id="increment",kind="set",variable="次数",value="=$次数 + 1"),
            dict(id="if",kind="if",value="=$次数 == 1",children=[
                dict(id="skip",kind="continue",value="")],alternates=[
                dict(id="second",kind="elif",value="=$次数 == 2",children=[
                    dict(id="inner",kind="loop",mode="forever",value="",children=[
                        dict(id="break",kind="break",value="")])]),
                dict(id="otherwise",kind="else",value="",children=[
                    dict(id="finalKey",kind="press",value="F")])])
        ])])
    child = dict(id="child",kind="macro",name="计算",parent=None,
        variables=[dict(id="n",name="次数",value="0",parameter=True,output=True)],steps=[
            dict(id="add",kind="set",variable="次数",value="=$次数+1"),
            dict(id="exit",kind="return",value=""),
            dict(id="never",kind="set",variable="次数",value="99")])
    worker = dict(id="worker",kind="macro",name="后台等待",parent=None,
        steps=[dict(id="hold",kind="wait",value="20000")])
    flow["variables"].extend([
        dict(id="other",name="对照外框",type="region",value="0,0,1,1"),
        dict(id="bounds",name="外框",type="region",value="0,0,1,1"),
        dict(id="recognized",name="识别文字",type="text",value=""),
        dict(id="frame",name="画面",type="image",value=""),
        dict(id="patch",name="局部",type="image",value=""),
        dict(id="matched",name="匹配",type="boolean",value="false")])
    flow["steps"].extend([
        dict(id="ready",kind="waitWindow",value="",timeout="500"),
        dict(id="reposition",kind="moveWindow",value="100,100"),
        dict(id="resize",kind="resizeWindow",value="320,200"),
        dict(id="other",kind="windowInfo",target={**item["target"],"title":"control-"+nonce},value="",variable="对照外框"),
        dict(id="bounds",kind="windowInfo",value="",variable="外框"),
        dict(id="verify",kind="waitCondition",value="=$外框.width == 320",timeout="300"),
        dict(id="ocr",kind="ocr",source=digest,value="",variable="识别文字"),
        dict(id="capture",kind="capture",value="",variable="画面"),
        dict(id="crop",kind="capture",source="$画面",region="0,0,20,20",value="",variable="局部"),
        dict(id="match",kind="findImage",value="$局部",source="$画面",similarity=100,variable="匹配"),
        dict(id="type",kind="text",value="若梦兔"),
        dict(id="move",kind="move",value="10,12"),
        dict(id="click",kind="click",value="8,9",offset="2,3"),
        dict(id="wheel",kind="scroll",value="10,12",delta="-2"),
        dict(id="calc",kind="call",callee="child",bindings={"n":"$次数"},outputs={"n":"全局.结果"},value=""),
        dict(id="down",kind="press",keyMode="down",value="G"),
        dict(id="start",kind="trigger",callee="worker",value=""),
        dict(id="pause",kind="wait",value="120"),
        dict(id="stop",kind="stop",callee="worker",value=""),
        dict(id="settle",kind="wait",value="220"),
        dict(id="up",kind="press",keyMode="up",value="G")])
    hooks = [dict(id=name,kind="macro",name=name,parent=None,steps=[dict(id=name,kind="wait",value="1")])
             for name in ("prepare","done","cancelled","forbidden")]
    flow.update(onStart="prepare",onEnd="done",onStop="forbidden")
    worker["steps"].insert(0,dict(id="shared",kind="press",keyMode="down",value="G"))
    worker.update(target=item["target"],onStop="cancelled",onEnd="forbidden")
    emergency = dict(id="emergency",kind="macro",name="急停测试",parent=None,
                     onStop="forbidden",onEnd="forbidden",steps=[dict(id="long",kind="wait",value="20000")])
    emergency["target"]=item["target"]
    emergency["steps"].insert(0,dict(id="held",kind="press",keyMode="down",value="H"))
    doc = dict(version=1, items=[item,flow,child,worker,emergency,*hooks],globals=[dict(id="result",name="结果",value="0",persistent=True)],workspace=dict(tabs=["test"], active="test"))
    db = sqlite3.connect(root / "library.sqlite3")
    # Seed an isolated version 1 workspace. The separate workspace test starts empty.
    db.execute("CREATE TABLE library(id INTEGER PRIMARY KEY, revision INTEGER,document TEXT)")
    db.execute("CREATE TABLE runs(id TEXT PRIMARY KEY,macro_id TEXT,started INTEGER,status TEXT,snapshot TEXT,details TEXT)")
    db.execute("INSERT INTO library VALUES(1,0,?)", (json.dumps(doc),))
    db.execute("PRAGMA user_version=1")
    db.commit()
    db.close()
    held={target:[],other:[]}
    events = {target:[], other:[]}
    inputs = {target:[], other:[]}
    cmd = ["pwsh", "-NoProfile", "-File", str(here/"workspace.ps1"), "-Fixture", nonce]
    with subprocess.Popen(cmd) as proc:
        msg = w.MSG()
        while proc.poll() is None:
            while user.PeekMessageW(c.byref(msg), None, 0, 0, 1):
                if msg.hWnd in events and msg.message in (256,257) and msg.wParam == 70:
                    events[msg.hWnd].append((msg.message, time.monotonic()))
                if msg.hWnd in held and msg.message in (256,257) and msg.wParam in (71,72):
                    held[msg.hWnd].append((msg.message,msg.wParam,time.monotonic()))
                if msg.hWnd in inputs and msg.message in (258,513,514,522):
                    inputs[msg.hWnd].append((msg.message,msg.wParam,msg.lParam))
                user.DispatchMessageW(c.byref(msg))
            time.sleep(.002)
    db = sqlite3.connect(root / "library.sqlite3")
    results = [(s,json.loads(d)) for s,d in db.execute("SELECT status,details FROM runs ORDER BY rowid")]
    original = json.loads(db.execute("SELECT snapshot FROM runs ORDER BY rowid LIMIT 1").fetchone()[0])
    current = json.loads(db.execute("SELECT document FROM library").fetchone()[0])["items"][0]
    saved = db.execute("SELECT value FROM persistent_values WHERE id='result'").fetchone()
    ids = [r[0] for r in db.execute("SELECT macro_id FROM runs ORDER BY rowid")]
    db.close()
    print([(s,d.get("error"),d.get("elapsed")) for s,d in results])
    print(inputs)
    assert proc.returncode == 0
    assert original["steps"][0]["value"] == "3" and current["steps"][0]["value"] == "4"
    assert current["pins"]
    assert ids[:4]==["test","test","flow","worker"] and sorted(ids[4:6])==["cancelled","done"] and ids[6:]==["emergency"],ids
    assert [s for s,_ in results] == ["success","stopped","success","stopped","success","success","stopped"]
    assert saved == ("4",), saved
    assert not held[other] and [(m,k) for m,k,_ in held[target]]==[(256,71),(257,71),(256,72),(257,72)],held
    assert held[target][1][2]-held[target][0][2]>=.31,held
    assert results[3][1]["trace"][0]["id"]=="shared"
    assert not events[other]
    assert not inputs[other]
    assert ''.join(chr(wp) for m,wp,_ in inputs[target] if m==258)=="若梦兔"
    assert [(m,lp) for m,_,lp in inputs[target] if m in (513,514)]==[(513,12*65536+10),(514,12*65536+10)]
    assert [c.c_short(wp>>16).value for m,wp,_ in inputs[target] if m==522]==[-240]
    assert [k for k,_ in events[target]] == [256,257]*6, events[target]
    waits = [e for e in results[0][1]["trace"] if e["id"]=="delay"]
    assert [e["value"] for e in waits] == [500]*3
    assert [e["path"] for e in waits] == [f"1[{i}].2" for i in range(1,4)]
    assert [e["variables"]["当前轮次"] for e in waits] == [1,2,3]
    assert all(e["elapsed"]>=500 for e in waits)
    assert results[0][1]["elapsed"]>=1950
    trace=results[2][1]["trace"]
    assert [e["id"] for e in trace] == [
        "prepare","pre","post","increment","if","skip","increment","if","inner","break","increment","if","finalKey",
        "ready","reposition","resize","other","bounds","verify","ocr","capture","crop","match","type","move","click","wheel","calc","add","exit","down","start","pause","stop","settle","up"]
    assert trace[-1]["variables"]["对照外框"]["width"]==280
    assert trace[-1]["variables"]["外框"]==dict(x=100,y=100,width=320,height=200)
    assert ''.join(trace[-1]["variables"]["识别文字"].split())=="12345678", trace[-1]["variables"]["识别文字"]
    assert trace[-1]["variables"]["匹配"] is True
    assert trace[-9]["arguments"]=={"次数":3} and trace[-9]["output"]=={"全局.结果":4}
    assert trace[-1]["variables"]["全局.结果"]==4
    assert trace[-1]["variables"]["次数"]==3
    print("Target received 3 normal, 2 debug and 1 conditional pairs, control received none.")

target = receiver(nonce, 80)
other = receiver("control-"+nonce, 380)
try:
    exercise()
finally:
    user.DestroyWindow(target)
    user.DestroyWindow(other)
