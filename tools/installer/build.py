"""Turn an existing signed local kit into a per-user NSIS setup."""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile
import zipfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
spec = importlib.util.spec_from_file_location("kit", HERE.parent / "build-local.py")
kit = importlib.util.module_from_spec(spec)
spec.loader.exec_module(kit)


def compiler():
    choices = [os.environ.get("MAKENSIS"), shutil.which("makensis"),
               Path.home() / "AppData/Local/tauri/NSIS/makensis.exe"]
    for var in ("ProgramFiles(x86)", "ProgramFiles"):
        if var in os.environ:
            choices.append(Path(os.environ[var]) / "NSIS/makensis.exe")
    for exe in choices:
        if exe and Path(exe).is_file():
            return str(Path(exe).resolve())
    raise SystemExit("需要 NSIS 3。可用 MAKENSIS 指定 makensis.exe。")


def rabbit(dest):
    # The same ellipses and BGRA palette as src/tray.rs, at shortcut sizes.
    sizes = (16, 24, 32, 48, 64)
    header = bytearray(struct.pack("<HHH", 0, 1, len(sizes)))
    images = bytearray()
    for n in sizes:
        dib = bytearray(struct.pack("<IiiHH6I", 40, n, n*2, 1, 32, 0, 0, 0, 0, 0, 0))
        mask = bytearray(((n+31)//32)*4*n)
        for j in range(n):
            y = 31.5 - (j+.5)*32/n
            for i in range(n):
                x = abs((i+.5)*32/n - 16)
                ear = ((x-8+(y-8)*.45)/3.1)**2 + ((y-8)/7.7)**2
                head = (x/12.6)**2 + ((y-20)/10.2)**2
                if min(ear, head) <= 1:
                    dib.extend(b"\x2c\x36\x14\xff" if abs(x-4.5)<1.1 and 18<=y<=21
                               else b"\xbf\xdb\x8b\xff")
                else:
                    dib.extend(bytes(4))
                    mask[j*((n+31)//32)*4+i//8] |= 128 >> (i%8)
        dib.extend(mask)
        header.extend(struct.pack("<4BHHII", n, n, 0, 0, 1, 32, len(dib),
                                  6 + 16*len(sizes) + len(images)))
        images.extend(dib)
    dest.write_bytes(header + images)


def build(archive, test=None, *, beside_archive=False):
    archive = archive.resolve()
    outdir = test or (archive.parent if beside_archive else ROOT / "dist" / "installer")
    outdir.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=outdir) as temp:
        work = Path(temp)
        # Verify the exact snapshot being compiled, never the unpacked user folder.
        for suffix in ("", ".sig", ".sha256"):
            shutil.copyfile(str(archive)+suffix, work / ("kit.zip"+suffix))
        source = work / "kit.zip"
        kit.verify(source)
        payload = work / "payload"
        with zipfile.ZipFile(source) as z:
            version = json.loads(z.read("rmt-version.json"))["version"]
            if not re.fullmatch(r"\d{1,4}\.\d{1,4}\.\d{1,4}", version):
                raise ValueError("无效的版本号")
            for name in z.namelist():
                if any(not re.fullmatch(r"[\w. -]+", p) or p.endswith((".", " "))
                       for p in name.split("/")):
                    raise ValueError("无效的发行包文件名")
            z.extractall(payload)
        rabbit(payload / "RMT.ico")
        files = sorted(p.relative_to(payload) for p in payload.rglob("*") if p.is_file())
        dirs = sorted({d for p in files for d in p.parents if d.parts},
                      key=lambda d: len(d.parts), reverse=True)
        # Only delete shipped names. Never recursively remove an installation tree.
        manifest = [f'Delete "$INSTDIR\\{p}"' for p in files]
        manifest.extend(f'RMDir "$INSTDIR\\{p}"' for p in dirs)
        (work / "remove.nsh").write_text("\n".join(manifest)+"\n", encoding="utf-8-sig")
        size = sum((payload / name).stat().st_size for name in files)
        shutil.copyfile(HERE / "setup.nsi", work / "setup.nsi")
        args = [compiler(), "/V2", "/INPUTCHARSET", "UTF8", "/DVERSION="+version,
                "/DSIZE="+str((size+1023)//1024)]
        if test:
            args.append("/DTEST_ROOT="+str(test.resolve()))
        subprocess.run([*args, "setup.nsi"], cwd=work, check=True)
        output = outdir / ("test-setup.exe" if test else f"RMT-Workbench-{version}-Setup-x64.exe")
        (work / "RMT-Installer.exe").replace(output)
        digest = hashlib.sha256(output.read_bytes()).hexdigest()
        output.with_suffix(".exe.sha256").write_text(f"{digest}  {output.name}\n", encoding="ascii")
        print(output, digest, flush=True)
        return output


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="从已签名的本地 ZIP 制作若梦兔安装程序")
    parser.add_argument("archive", nargs="?", type=Path)
    parser.add_argument("--beside-archive", action="store_true", help="安装程序与输入 ZIP 放在同一目录")
    args = parser.parse_args()
    source = args.archive or max((ROOT/"dist/local").glob("*-signed-*/*-local-x64.zip"),
                                 key=lambda p: p.stat().st_mtime_ns, default=None)
    if not source:
        parser.error("未找到已签名的本地版，请先运行 tools\\本地打包.cmd。")
    build(source, beside_archive=args.beside_archive)
