"""布局 A 桌面回归。默认测试独立工作台，--prototype 只检查浏览器交互。"""

import json
import os
from pathlib import Path
import socket
import subprocess as sp
import sys
import tempfile
import time
import unittest
import urllib.request as http

import websocket

root = Path(__file__).resolve().parents[2]
native = True


def launch(native, tmp, ps):
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    flags = [
        "--force-device-scale-factor=1.25",
        "--remote-debugging-port=" + str(port),
        "--no-first-run",
        "--disable-background-networking",
    ]
    env = os.environ.copy()
    if native:
        env["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"] = " ".join(flags)
        env["WEBVIEW2_USER_DATA_FOLDER"] = str(tmp / "view")
        cmd = [
            str(root / "desktop/target/debug/workbench-windows.exe"),
            "--portable",
            str(tmp / "data"),
        ]
    else:
        cmd = [
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            "--headless=new",
            "--window-size=1280,800",
            "--user-data-dir=" + str(tmp / "edge"),
            *flags,
            (root / "docs/prototype/index.html").as_uri() + "?variant=A",
        ]
    ps.append(
        sp.Popen(
            cmd,
            env=env,
            stdout=sp.DEVNULL,
            stderr=sp.DEVNULL,
            creationflags=sp.CREATE_NO_WINDOW,
        )
    )
    pages = []
    for _ in range(90):
        time.sleep(0.1)
        try:
            pages = json.load(
                http.urlopen(f"http://127.0.0.1:{port}/json/list", timeout=1)
            )
        except OSError:
            continue
        page = next(
            (
                x
                for x in pages
                if x["type"] == "page"
                and ("index.html" in x["url"] or x["url"] == "http://tauri.localhost/")
            ),
            None,
        )
        if page:
            break
    else:
        raise Exception(str([x["url"] for x in pages]))
    ws = websocket.create_connection(
        page["webSocketDebuggerUrl"], suppress_origin=True, timeout=5
    )

    def call(method, **params):
        ws.send(json.dumps(dict(id=1, method=method, params=params)))
        while True:
            v = json.loads(ws.recv())
            if v.get("id") == 1:
                if "error" in v:
                    raise RuntimeError(v["error"])
                return v["result"]

    call(
        "Emulation.setDeviceMetricsOverride",
        width=1280,
        height=800,
        deviceScaleFactor=1.25,
        mobile=False,
    )
    if not native:
        call("Page.reload", ignoreCache=True)
    return call, ws


def js(c, exp):
    r = c("Runtime.evaluate", expression=exp, returnByValue=True, awaitPromise=True)
    if "exceptionDetails" in r:
        raise Exception(str(r)[:300])
    return r["result"].get("value")


class WorkspaceTests(unittest.TestCase):
    def setUp(self):
        self.ps = []
        self.tmp = Path(
            tempfile.mkdtemp(prefix="layout-test-", dir=root / "desktop/target")
        )
        print(self.tmp, flush=True)
        self.addCleanup(self.stop)
        self.start()
        self.run_js(
            "createNew(false);nc.n[0]='回归测试';ncDraw();ncMake();if(!window.workspaceStore)cur().storedSteps=true;flowInsert(3);true"
        )

    def stop(self):
        if hasattr(self, "ws"):
            self.ws.close()
        for p in self.ps:
            if p.poll() is None:
                p.terminate()
                p.wait(timeout=6)

    def start(self):
        self.c, self.ws = launch(native, self.tmp, self.ps)
        ready = (
            'window.workspaceStore && typeof wsReady!=="undefined" && wsReady'
            if native
            else "typeof wsReady!=='undefined' && wsReady && !!document.querySelector('#app')"
        )
        for _ in range(100):
            time.sleep(0.1)
            if self.run_js(ready):
                return
        self.fail("工作台启动超时")

    def run_js(self, script):
        return js(self.c, script)

    def restart(self):
        self.run_js("deskWindow.close();true")
        self.ps[-1].wait(timeout=8)
        self.ws.close()
        self.start()

    def read(self):
        raw = self.run_js("""window.__TAURI__.core.invoke('load_workspace')
            .then(x=>x.items.find(i=>i.name==='回归测试')?.instructions||[])""")
        return [json.loads(r) for r in raw]

    def saved(self, expected):
        # 关闭窗口也会保存，必须在关闭前从公开接口读到新值。
        for _ in range(60):
            time.sleep(0.1)
            rows = self.read()
            if expected(rows):
                return rows
        self.fail(f"自动保存超时 {rows!r}")

    def mixed(self, rows, index):
        rows[index]["unknown"] = 9007199254740995
        rows.extend(
            [
                dict(id="text", kind="text", value="你好"),
                dict(
                    id="loop",
                    kind="loop",
                    value="2",
                    children=[
                        dict(
                            kind="extension",
                            id="plugin",
                            instruction="demo:test",
                            params=dict(n=9007199254740993),
                        )
                    ],
                ),
            ]
        )
        instructions = [dict(id=x["id"], raw=json.dumps(x)) for x in rows]
        self.run_js(
            """(async()=>{
            const invoke=window.__TAURI__.core.invoke;
            let x=await invoke('load_workspace');
            for(let i of x.items)delete i.instructions;
            x.items.find(i=>i.name==='回归测试').instructions="""
            + json.dumps(instructions)
            + """;
            return invoke('save_workspace',{revision:x.revision,changes:x})
        })()"""
        )
        self.c("Page.reload")
        for _ in range(80):
            time.sleep(0.1)
            if self.run_js(f"!!document.querySelector('#line{len(rows) - 1}')"):
                return
        self.fail("混合宏加载超时")

    def change(self, sel, v):
        self.run_js(f"""(()=>{{
          const el=document.querySelector({json.dumps(sel)});
          el.focus(); el.value={json.dumps(v)};
          el.dispatchEvent(new Event(el.tagName==='SELECT'?'change':'input',{{bubbles:true}}));
          el.blur();
          if(el.tagName==='INPUT'&&el.defaultValue!==el.value)el.dispatchEvent(new FocusEvent('blur'))
        }})()""")

    @unittest.skipUnless(native, "持久化只在工作台验证")
    def test_content_state(self):
        self.run_js("cmOpen(cur().p); cm.sel=cmRows(); cmEnable(false); true")
        self.restart()
        self.assertIn("已停用", self.run_js("document.querySelector('main').innerText"))
        self.run_js("cm.sel=cmRows(); cmEnable(true); true")
        self.restart()
        self.assertNotIn("已停用", self.run_js("document.querySelector('main').innerText"))

    @unittest.skipUnless(native, "持久化只在工作台验证")
    def test_local_clipboard(self):
        rows = self.saved(lambda r: len(r) == 1)
        rows[0]["value"] = "$基础延时"
        self.mixed(rows, 0)
        self.run_js("cur().localNames=['基础延时'];$('#line0 .cmdBody').click();bmAct('copy');bmAct('paste');true")
        self.assertEqual(self.run_js("S().length"), 4)
        self.run_js("createNew(false);ncMake();bmAct('paste');true")
        self.assertIn("局部变量", self.run_js("$('#toast').textContent"))
        self.assertEqual(self.run_js("S().length"), 0)

    @unittest.skipUnless(native, "持久化只在工作台验证")
    def test_manual_order(self):
        self.run_js("cmRoot();cm.sel=cmRows();cmOp('复制',-1);cmCommit();true")
        self.run_js("""cm.drag=[cmRows()[1]];
            cmDrop({preventDefault(){},currentTarget:{dataset:{drop:'before'}}},cmRows()[0]);true""")
        first = "db[cmRows()[0]].n"
        self.assertEqual(self.run_js(first), "我的自动化 (2)")
        self.restart()
        self.assertEqual(self.run_js(first), "我的自动化 (2)")

    @unittest.skipUnless(native, "持久化只在工作台验证")
    def test_copy_tree(self):
        self.run_js("cmRoot();cm.sel=cmRows();cmOp('复制',-1);cmCommit();true")
        self.restart()
        self.assertIn("我的自动化 (2)", self.run_js("document.querySelector('main').innerText"))
        self.run_js("cmOpen(cmRows().find(i=>db[i].n==='我的自动化 (2)'));cmOpen(cmRows()[0]);true")
        self.assertIn("500 ms", self.run_js("document.querySelector('main').innerText"))

    def test_workspace(self):
        self.change(".pp input[data-f=v]", "1000")
        for action, count in [
            ("bmAct('dup')", 2),
            ("bmAct('up')", 2),
            ("bmAct('del')", 1),
            ("back(false)", 2),
            ("back(true)", 1),
        ]:
            self.assertEqual(self.run_js(action + ";S().length"), count, action)
        self.assertEqual(self.run_js("S()[0][1]"), "1000 ms")
        if not native:
            return
        saved = self.saved(lambda rows: len(rows) == 1 and rows[0]["value"] == "1000")
        self.restart()
        self.assertEqual(self.read(), saved)
        self.assertEqual(self.run_js("S()[0][1]"), "1000 ms")
        self.run_js("flowInsert(3);bmAct('up');true")
        self.restart()
        moved = self.read()
        self.assertEqual(moved[1:], saved)
        self.assertEqual(moved[0]["value"], "500")
        self.assertEqual(self.run_js("S().map(x=>x[1])"), ["500 ms", "1000 ms"])
        self.assertIn("暂不支持", self.run_js("flowInsert(0);$('.svState').innerText"))
        self.restart()
        self.assertEqual(self.read(), moved)

    def test_text(self):
        value = '若梦兔 "A&B" <测试> 🐇'
        self.run_js("flowInsert(5);true")
        self.change('.pp input[aria-label="输入内容"]', value)
        self.assertEqual(self.run_js("$('#line1 .editChip').textContent"), value)
        self.assertNotIn("暂不支持", self.run_js("$('.svState').innerText"))
        if not native:
            return
        rows = self.saved(lambda r: len(r) == 2 and r[1].get("value") == value)
        self.assertEqual(rows[1]["kind"], "text")
        self.restart()
        self.assertEqual(self.read(), rows)
        self.assertEqual(
            self.run_js(
                """$('#line1 .cmdBody').click();$('.pp input[aria-label="输入内容"]')?.value"""
            ),
            value,
        )

    def test_edit_mixed_text(self):
        if not native:
            self.skipTest("需要桌面工作区读写接口")
        rows = self.saved(lambda r: len(r) == 1)
        rows.extend(
            [
                dict(id="key", kind="press", value="F"),
                dict(id="mouse", kind="click", value="1,2", button="right"),
                dict(
                    id="message",
                    kind="text",
                    value="原文",
                    note="保留",
                    foreground=True,
                ),
            ]
        )
        self.mixed(rows, 3)
        self.run_js("$('#line3 .cmdBody').click();true")
        self.change('.pp input[aria-label="输入内容"]', "更新后的文字")
        rows[3]["value"] = "更新后的文字"
        self.saved(lambda r: r == rows)
        self.restart()
        self.assertEqual(self.read(), rows)
        self.assertEqual(
            self.run_js("$('#line3 .editChip').textContent"), "更新后的文字"
        )

    def test_keyboard(self):
        def state():
            return self.run_js(
                """[$('.ppCap')?.innerText.trim(),$('.pp select')?.value,$('.pp input[data-f=hold]')?.value,$('.pp details input[type=checkbox]')?.checked]"""
            )

        self.run_js("flowInsert(4);true")
        assert state() == ["F", "单击", "50", False], state()
        self.run_js(
            """$('.ppCap').click();window.dispatchEvent(new KeyboardEvent('keydown',{key:'k',bubbles:true}));$('.pp details summary').click();$('.pp details input[type=checkbox]').click();let kbMode=$('.pp select');kbMode.value='按下';kbMode.dispatchEvent(new Event('change'));true"""
        )
        self.change(".pp input[data-f=hold]", "137")
        expected = ["K", "按下", "137", True]
        assert state() == expected
        for k in [8, 9, 10]:
            self.run_js(f"flowInsert({k});true")
        if not native:
            assert "暂不支持" not in self.run_js("$('.svState').innerText")
        if native:
            rows = self.saved(lambda r: len(r) == 5)
            assert [x["kind"] for x in rows] == [
                "wait",
                "press",
                "chord",
                "press",
                "press",
            ]
            assert (
                rows[1]["value"] == "K"
                and rows[1]["duration"] == "137"
                and rows[1]["keyMode"] == "down"
                and rows[1]["sides"]
            )
            self.restart()
            self.run_js("$('#line1 .cmdBody').click();true")
            assert state() == expected and self.read() == rows
            self.mixed(rows, 1)
            self.run_js(
                """$('#line1 .cmdBody').click();$('.pp details summary').click();true"""
            )
            self.change(".pp input[data-f=v]", "F9")
            rows[1]["value"] = "F9"

            self.saved(lambda r: r == rows)
            self.restart()
            self.run_js("$('#line1 .cmdBody').click();true")
            assert state() == ["F9", "按下", "137", True] and self.read() == rows, (
                state()
            )

    def test_mouse(self):
        def field(key, v):
            self.change(".pp input[data-f=" + key + "]", v)

        def choose(key, v):
            self.change('.pp select[onchange*="' + key + ':"]', v)

        def state(j):
            return self.run_js(
                f"""$('#line{j} .cmdBody').click();[...document.querySelectorAll('.pp input[data-f],.pp select,#param')].map(x=>x.value)"""
            )

        self.run_js("flowInsert(4);flowInsert(2);true")
        field("xx", "120")
        field("yy", "343")
        choose("button", "右键")
        choose("count", "双击")
        choose("base", "屏幕坐标")
        self.run_js("$('.pp details summary').click();true")
        field("dx", "-2")
        field("dy", "5")
        self.run_js("flowInsert(6);true")
        field("xx", "-45")
        field("yy", "68")
        choose("base", "相对当前位置")
        self.run_js("flowInsert(7);true")
        self.change("#param", "向上 6 格")
        self.run_js("$('.properties .pri')?.click();true")

        states = [state(j) for j in (2, 3, 4)]
        assert "双击" in states[0] and "-45" in states[1] and "向上 6 格" in states[2]
        if not native:
            assert "暂不支持" not in self.run_js(
                "document.querySelector('.svState').innerText"
            )
        if native:
            rows = self.saved(lambda r: len(r) == 5)

            assert [r["kind"] for r in rows] == [
                "wait",
                "press",
                "click",
                "move",
                "scroll",
            ]
            assert (
                rows[2]["button"] == "right"
                and rows[2]["offset"] == "-2,5"
                and rows[2]["space"] == "screen"
            )
            assert rows[3]["space"] == "cursor" and rows[4]["delta"] == "6"
            self.restart()
            assert [state(j) for j in (2, 3, 4)] == states and self.read() == rows
            rows[4].update(value="$位置", horizontal=True, delta="-4", space="window")
            rows.append(dict(id="drag", kind="drag", value="30,40", end="50,60"))
            rows.append(dict(id="legacy", kind="scroll", value="60,70"))
            self.mixed(rows, 2)
            assert "向左 4 格" in state(4)
            self.change("#param", "向下 8 格")
            self.run_js("$('.properties .pri')?.click();true")
            state(2)
            choose("button", "侧键 1")
            choose("count", "松开")
            choose("base", "继承宏目标窗口")
            rows[2].update(button="x1", clickMode="up")
            del rows[2]["space"]
            rows[4].update(horizontal=False, delta="-8")

            self.saved(lambda r: r == rows)
            self.restart()
            assert (
                "侧键 1" in state(2) and "松开" in state(2) and "向下 8 格" in state(4)
            )
            assert self.read() == rows


if __name__ == "__main__":
    if "--prototype" in sys.argv:
        native = False
        sys.argv.remove("--prototype")
    unittest.main(verbosity=2)
