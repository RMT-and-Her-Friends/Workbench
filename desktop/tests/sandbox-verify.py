"""Check the closed guest database without running any code from the sandbox."""
from pathlib import Path
import hashlib
import json
import sqlite3
import sys
import zipfile

root=Path(sys.argv[1])
out=root/"out"
events=[row.split(":") for row in (out/"keys.txt").read_text(encoding="utf-8-sig").splitlines()]
assert [(name,msg) for name,msg,_ in events]==[("RmtOfflineTarget","256"),("RmtOfflineTarget","257")]*3,events
times=[int(t) for _,_,t in events]
assert times==sorted(times) and times[0]>=200, times
assert all(times[n+1]-times[n]>=490 for n in (1,3)),times

db=sqlite3.connect(":memory:")
db.deserialize((out/"library.sqlite3").read_bytes())
db.execute("PRAGMA trusted_schema=OFF")
assert db.execute("PRAGMA quick_check").fetchall()==[("ok",)]
doc=json.loads(db.execute("SELECT document FROM library").fetchone()[0])
main,child=doc["items"]
assert main["enabled"] and not child["enabled"]
assert main["target"]["title"]=="RmtOfflineTarget"
assert doc["workspace"]["active"]==main["id"]
assert main["id"]!="parent" and child["id"]!="child"
assert main["steps"][2]["callee"]==child["id"]
assert main["rules"][0]["button"]=="F6" and main["delay"]=="200"
assert main["steps"][1]["children"][1]["value"]=="=$基础延时 * 2"
asset=main["steps"][0]["source"]
assert len(asset)==64 and all(ch in "0123456789abcdef" for ch in asset)
png=(out/(asset+".png")).read_bytes()
assert hashlib.sha256(png).hexdigest()==asset
with zipfile.ZipFile(root/"input"/"export.rmtp") as archive:
    assert archive.read("resources/"+asset+".png")==png
    payload=json.loads(archive.read("manifest.json"))["payload"]
    assert "runs" not in payload and "target" not in payload["document"]["items"][0]
[(macro,status,raw)]=db.execute("SELECT macro_id,status,details FROM runs").fetchall()
assert macro==main["id"] and status=="success"
details=json.loads(raw)
trace=details["trace"]
assert details["source"]=="F6" and trace[0]["output"]["命中"] is True
assert trace[0]["variables"]["基础延时"]==250
assert [e["value"] for e in trace[1:8]]==[3,"F",500,"F",500,"F",500]
assert all(e["elapsed"]>=500 for e in trace if e["value"]==500)
assert trace[-1]["macroId"]==child["id"] and trace[-1]["value"]==750
print("Offline default library OK. F key down/up (ms):",times)
print("Wait durations (ms):",[e["elapsed"] for e in trace if e["value"]==500])
db.deserialize((out/"optin.sqlite3").read_bytes())
db.execute("PRAGMA trusted_schema=OFF")
again=json.loads(db.execute("SELECT document FROM library").fetchone()[0])
original,first_child,copy,second_child=again["items"]
assert original==main and first_child==child
assert copy["enabled"] and not second_child["enabled"] and copy["target"] is None
assert copy["name"]=="补给测试_2" and second_child["name"]=="等待测试_2"
assert copy["steps"][2]["callee"]==second_child["id"]!=child["id"]
assert copy["rules"][0]["button"]=="F6" and copy["rules"][0]["id"]!=main["rules"][0]["id"]
assert db.execute("SELECT count(*) FROM runs").fetchone()==(1,)
print("Explicit opt-in and duplicate import OK.")
