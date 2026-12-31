"""在独立目录验证安装、修复与卸载，快捷方式只写入临时目录。"""
import hashlib
import json
from pathlib import Path
import runpy
import subprocess
import tempfile
import winreg
import zipfile

api = runpy.run_path(str(Path(__file__).with_name("build.py")))
root = api["ROOT"]
source = max((root / "dist/local").glob("*-signed-*/*-local-x64.zip"),
             key=lambda p: p.stat().st_mtime_ns)
key = r"Software\RMT\InstallerSmoke\Workbench"


def registry():
    try:
        return winreg.OpenKey(winreg.HKEY_CURRENT_USER, key, 0,
                              winreg.KEY_READ | winreg.KEY_WOW64_64KEY)
    except FileNotFoundError:
        return None


def run(*cmd):
    rc = subprocess.run(cmd, timeout=45, creationflags=subprocess.CREATE_NO_WINDOW).returncode
    problem = test / "failure.txt"
    print(cmd[0].name, rc, problem.read_text(encoding="utf-16le") if problem.exists() else "",
          list(p.name for p in (test/"Start").glob("*")), flush=True)
    problem.unlink(missing_ok=True)
    return rc


assert registry() is None, "Existing smoke test registration"
with tempfile.TemporaryDirectory(dir=root/"target", prefix="installer-smoke-") as folder:
    test = Path(folder)
    app = test / "Programs/RMT-Workbench"
    profile = app.with_suffix(".data")
    exe = api["build"](source, test)
    with zipfile.ZipFile(source) as z:
        version = json.loads(z.read("rmt-version.json"))["version"]
        old = test / "Desktop" / f"RMT-Workbench-{version}-local-x64.data/macros/library.json"
        old.parent.mkdir(parents=True)
        portable = b'{"version":1,"items":[]}'
        old.write_bytes(portable)
        (test/"Start").mkdir()
        assert run(exe, "/S") == 0
        if registry() is None:
            print("Windows denied registration, testing local uninstall fallback")
            assert (app/"Uninstall.exe").exists() and (app/"RMT-Install.ini").exists()
        else:
            with registry() as record:
                assert winreg.QueryValueEx(record, "InstallLocation")[0] == str(app)
                assert winreg.QueryValueEx(record, "DisplayVersion")[0] == version
            print("PASS registration")
        for name in z.namelist():
            assert (app/name).read_bytes() == z.read(name), name
        print("PASS", len(z.namelist()), "files")
    links = [test / place / "若梦兔工作台.lnk" for place in ("Desktop", "Start")]
    assert all(p.is_file() for p in links)
    assert old.read_bytes() == portable
    assert not (profile / "macros/library.json").exists()
    # 安装器不打开服务数据。用发行版宏服务的真实归属路径检查修复和卸载。
    name = "rmt-macro-service"
    owner = hashlib.sha256(json.dumps(["plugin-data/v1", name, ["release", ""], ""],
                                      separators=(",", ":")).encode()).hexdigest()
    library = profile / "plugin-data" / f"v1-{name}" / owner / "service/data/macros/library.json"
    library.parent.mkdir(parents=True)
    saved = b'{"version":1,"items":[]}\n'
    library.write_bytes(saved)
    private = app/"user-file.txt"
    private.write_text("keep")
    with (profile/"session.lock").open("wb") as lock:
        assert run(exe, "/S") != 0
    plugin = app / "plugins/rmt-input/bin/rmt-input.exe"
    original = plugin.read_bytes()
    plugin.write_bytes(b"repair")
    assert run(exe, "/S") == 0
    assert plugin.read_bytes() == original
    assert library.read_bytes() == saved
    print("PASS session lock, reinstall, data preservation")
    assert run(app/"Uninstall.exe", "/S", "_?="+str(app)) == 0
    assert registry() is None
    assert all(not p.exists() for p in links)
    assert library.read_bytes() == saved and private.read_text()=="keep"
    assert old.read_bytes() == portable
    assert not (profile / "macros/library.json").exists()
    assert not plugin.exists() and not (app/"rmt-workbench.exe").exists()
    print("PASS uninstall, shortcuts, unrelated file and profile kept")
