"""#70 实机回归。仅通过新版工作台控件和可见记录验收。"""

import base64
import json
from pathlib import Path
import tempfile
import time
import unittest

from test_workspace import js, launch, root


class WaitRun(unittest.TestCase):
    def setUp(self):
        self.ps = []
        self.tmp = Path(
            tempfile.mkdtemp(prefix="wait-run-", dir=root / "desktop/target")
        )
        print(self.tmp, flush=True)
        self.addCleanup(self.close)
        self.start()
        self.button("新建")
        self.click("#ncSubmit")
        self.click('.libEntry[data-k="3"] .cmdPick')
        self.button("编辑所选")
        self.change(1500)

    def start(self):
        self.call, self.ws = launch(True, self.tmp, self.ps)
        self.until(
            "!!document.querySelector('.wsWelcome')"
            if len(self.ps) == 1
            else "!!document.querySelector('.stMacro') && document.body.innerText.includes('未命名自动化')"
        )

    def close(self):
        if hasattr(self, "ws"):
            self.ws.close()
        for p in self.ps:
            if p.poll() is None:
                p.terminate()
                p.wait(timeout=6)

    def ui(self, expr):
        return js(self.call, expr)

    def until(self, expr, seconds=5):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if self.ui(expr):
                return
            time.sleep(0.05)
        self.fail(expr + " " + self.ui("document.body.innerText.slice(-350)"))

    def hit(self, expr):
        self.until("!!(" + expr + ")")
        self.ui("(" + expr + ").click();true")

    def button(self, label):
        self.hit(
            "[...document.querySelectorAll('button')].find(b=>b.offsetWidth && b.innerText.trim()==="
            + json.dumps(label)
            + ")"
        )

    def click(self, selector):
        self.hit("document.querySelector(" + json.dumps(selector) + ")")

    def change(self, ms):
        field = """document.querySelector('.pp input[data-f="v"]')"""
        self.until("!!" + field)
        self.ui(f"""(()=>{{let el={field};el.focus();el.value='{ms}';
        el.dispatchEvent(new Event('input',{{bubbles:true}}));el.blur()}})()""")

    def screenshot(self, name):
        (self.tmp / (name + ".png")).write_bytes(
            base64.b64decode(self.call("Page.captureScreenshot", format="png")["data"])
        )

    def restart(self):
        self.click(".winButtons .exit")
        self.button("退出工作台")
        self.ps[-1].wait(timeout=10)
        self.ws.close()
        self.start()

    def test_stop(self):
        self.change(8000)
        self.button("试运行")
        self.until("document.body.innerText.includes('真实运行中')")
        self.button("停止")
        self.until("document.body.innerText.includes('真实运行已停止')", 2)
        self.restart()
        self.button("运行记录")
        self.until(
            "document.body.innerText.includes('真实运行已停止') && document.body.innerText.includes('8000 ms')"
        )
        self.screenshot("stopped")

    def test_emergency_background(self):
        import ctypes
        from ctypes import wintypes

        user = ctypes.windll.user32
        user.GetForegroundWindow.restype = wintypes.HWND

        def owner(hwnd):
            pid = wintypes.DWORD()
            user.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
            return pid.value

        windows = []

        @ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
        def find(hwnd, _):
            if owner(hwnd) == self.ps[-1].pid and user.IsWindowVisible(hwnd):
                windows.append(hwnd)
            return True

        user.EnumWindows(find, 0)
        self.change(20000)
        self.button("试运行")
        self.until("document.body.innerText.includes('真实运行中')")
        self.until("document.body.innerText.includes('R + M + T')", 1)
        self.click('.winButtons button[title="最小化到托盘"]')
        time.sleep(0.35)
        hidden = [h for h in windows if not user.IsWindowVisible(h)]
        self.assertTrue(hidden)
        self.assertNotEqual(owner(user.GetForegroundWindow()), self.ps[-1].pid)
        # 空白窗口仅用于隔离快捷键，不接收或统计工作台输出。
        import tkinter

        blank = tkinter.Tk()
        self.addCleanup(blank.destroy)
        blank.title("工作台后台急停 · 空白桌面窗口")
        blank.geometry("420x180+180+180")
        blank.attributes("-topmost", True)
        blank.update()
        blank.focus_force()
        user.GetAncestor.restype = wintypes.HWND
        target = user.GetAncestor(blank.winfo_id(), 2)
        if user.GetForegroundWindow() != target:
            point = wintypes.POINT(blank.winfo_rootx() + 50, blank.winfo_rooty() + 50)
            user.WindowFromPoint.restype = wintypes.HWND
            self.assertEqual(user.GetAncestor(user.WindowFromPoint(point), 2), target)
            old = wintypes.POINT()
            user.GetCursorPos(ctypes.byref(old))
            user.SetCursorPos(point.x, point.y)
            user.mouse_event(2, 0, 0, 0, 0)
            user.mouse_event(4, 0, 0, 0, 0)
            time.sleep(0.1)
            blank.update()
            user.SetCursorPos(old.x, old.y)
        keys = list(map(ord, "TMR"))
        for _ in range(60):
            if not any(
                user.GetAsyncKeyState(k) & 0x8000 for k in keys + [16, 17, 18, 91, 92]
            ):
                break
            time.sleep(0.05)
        else:
            self.fail("键盘正被使用，未发送急停组合键")
        pressed = []
        try:
            for key in keys:
                self.assertEqual(user.GetForegroundWindow(), target)
                self.assertTrue(
                    self.ui("document.body.innerText.includes('真实运行中')")
                )
                user.keybd_event(key, 0, 0, 0)
                pressed.append(key)
                time.sleep(0.1)
                blank.update()
        finally:
            for key in reversed(pressed):
                user.keybd_event(key, 0, 2, 0)
            blank.withdraw()
        self.until(
            "document.body.innerText.includes('真实运行已停止') && document.body.innerText.includes('恢复运行')",
            3,
        )
        user.ShowWindow(hidden[0], 5)
        time.sleep(0.3)
        self.screenshot("emergency")
        self.button("试运行")
        self.until("document.body.innerText.includes('已急停')")
        self.restart()
        self.until("document.body.innerText.includes('恢复运行')")
        self.button("恢复运行")
        self.until("!document.body.innerText.includes('恢复运行')")
        self.button("运行记录")
        self.until("document.body.innerText.includes('真实运行已停止')")
        self.assertEqual(
            self.ui("document.querySelector('main').innerText.split('实例 ').length-1"),
            1,
        )

    def test_preflight(self):
        self.button("添加指令")
        self.click('.libEntry[data-k="4"] .cmdPick')
        self.button("试运行")
        self.until(
            "document.querySelector('#trace').innerText.includes('第 2 步') && document.querySelector('#trace').innerText.includes('按下按键')",
            2,
        )
        self.screenshot("blocked")
        self.click("#line1 .cmdBody")
        self.click('.stMacro button[title="更多操作"]')
        self.button("禁用指令")
        self.restart()
        self.button("试运行")
        self.until("document.body.innerText.includes('真实运行已完成')")
        self.button("运行记录")
        self.until("document.querySelector('main').innerText.includes('第 1 步')")
        self.assertNotIn("第 2 步", self.ui("document.querySelector('main').innerText"))

    def test_snapshot_after_close(self):
        self.change(3000)
        self.button("试运行")
        self.until("document.body.innerText.includes('真实运行中')")
        self.change(800)
        self.button("新建")
        self.click('.tab button[title="关闭 未命名自动化"]')
        self.until("document.querySelector('#waitControls').innerText.includes('停止')")
        self.until(
            "!document.querySelector('#waitControls').innerText.includes('停止')"
        )
        self.button("未命名自动化")
        self.button("运行记录")
        self.until("document.querySelector('main').innerText.includes('3000 ms')")
        self.button("编辑")
        self.until("document.querySelector('main').innerText.includes('800 ms')")
        self.button("试运行")
        self.until("document.body.innerText.includes('真实运行已完成')")
        self.button("运行记录")
        self.until(
            "document.querySelector('main').innerText.includes('800 ms') && document.querySelector('main').innerText.includes('3000 ms')"
        )
        self.screenshot("snapshot")

    def test_bad_draft_cannot_run_saved_copy(self):
        self.restart()
        self.click("#line0 .cmdBody")
        self.change(-10)
        self.button("试运行")
        self.until("document.querySelector('#trace').innerText.includes('第 1 步')", 1)
        self.screenshot("invalid")
        self.button("运行记录")
        self.until(
            "document.querySelector('main').innerText.includes('暂无试运行记录')"
        )
        self.button("编辑")
        self.click("#line0 .cmdBody")
        self.click('.stMacro button[title="更多操作"]')
        self.button("删除指令")
        self.button("试运行")
        self.until("document.body.innerText.includes('没有可执行步骤')")

    def test_unsaved_step_blocks_start(self):
        self.restart()
        self.button("添加指令")
        self.click('.libEntry[data-k="0"] .cmdPick')
        self.until("document.body.innerText.includes('未保存')")
        self.button("试运行")
        self.until(
            "document.querySelector('#trace').innerText.includes('未保存') && document.querySelector('#trace').innerText.includes('第 2 步')",
            1,
        )
        self.button("运行记录")
        self.until(
            "document.querySelector('main').innerText.includes('暂无试运行记录')"
        )

    def test_interrupted(self):
        self.change(20000)
        self.button("试运行")
        self.until("document.body.innerText.includes('真实运行中')")
        self.close()
        self.start()
        self.button("运行记录")
        self.until("document.querySelector('main').innerText.includes('真实运行已中断')")
        self.screenshot("interrupted")

    def test_saved_wait(self):
        self.restart()
        self.until("document.body.innerText.includes('1500 ms')")
        start = time.monotonic()
        self.button("试运行")
        self.until("document.body.innerText.includes('真实运行中')", 1)
        self.screenshot("running")
        self.until("document.body.innerText.includes('真实运行已完成')")
        self.assertGreaterEqual(time.monotonic() - start, 1.5)
        self.button("运行记录")
        self.until(
            "document.body.innerText.includes('手动') && document.body.innerText.includes('1500 ms')"
        )
        self.assertNotIn("还没有运行记录", self.ui("document.body.innerText"))
        self.screenshot("history")


if __name__ == "__main__":
    unittest.main(verbosity=2)
