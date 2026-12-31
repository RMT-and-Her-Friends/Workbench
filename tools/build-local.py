"""Build the Windows x64 local kit and installer without uploading either."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from datetime import datetime
import zipfile
from io import BytesIO

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives import serialization as fmt
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey

ROOT = Path(__file__).resolve().parents[1]
PIN = (ROOT / "tools/release/workbench-release.pub").read_text("ascii").strip()
PUBLIC = Ed25519PublicKey.from_public_bytes(base64.b64decode(PIN, validate=True))
OFFICIAL = {"rmt-browser", "rmt-reader", "rmt-spreadsheet"}
MARKER = b"RMTPLUGIN1\n"


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def configured_key():
    # Read only this setting. Never evaluate .env or export it to build tools.
    value = os.environ.get("RMT_SIGNING_KEY", "").strip()
    config = ROOT / ".env"
    if not value and config.is_file():
        for line in config.read_text(encoding="utf-8-sig").splitlines():
            name, sep, raw = line.partition("=")
            if sep and name.strip() == "RMT_SIGNING_KEY":
                value = raw.strip()
    if value[:1] in ('"', "'"):
        require(len(value) >= 2 and value[-1] == value[0], "私钥路径的引号未闭合。")
        value = value[1:-1]
    if not value:
        return None
    require("PRIVATE KEY" not in value and "\n" not in value and "\r" not in value,
            "RMT_SIGNING_KEY 只接受私钥文件路径。")
    return ROOT / Path(os.path.expandvars(value)).expanduser()


def verify_notices(data, name):
    text = data.decode("utf-8").replace("\r\n", "\n")
    require((ROOT / "LICENSE").read_text("utf-8").strip() in text
            and "https://github.com/RMT-and-Her-Friends/Workbench" in text,
            "缺少 MPL-2.0 许可或源码地址 " + name)
    require("https://crates.io/api/v1/crates/" in text, "缺少第三方软件声明 " + name)


def verify(archive, signed=True, *, check_notices=False):
    raw = archive.read_bytes()
    checksum = Path(str(archive) + ".sha256").read_text("ascii").split()[0]
    require(hashlib.sha256(raw).hexdigest() == checksum, "整包 SHA-256 不匹配")
    if signed:
        PUBLIC.verify(Path(str(archive) + ".sig").read_bytes(), raw)
    with zipfile.ZipFile(archive) as z:
        require(not z.testzip(), "压缩包校验失败")
        names = z.namelist()
        if check_notices:
            verify_notices(z.read("packs/README.md"), "工作台")
        require(len(names) == len(set(names)), "压缩包条目重复")
        meta = json.loads(z.read("rmt-version.json"))
        require(meta.get("local") and not meta.get("test") and not meta.get("draft")
                and meta["arch"] == "x64", "构建类型不符")
        for exe in ("rmt-workbench.exe", "rmt-updater.exe"):
            binary = z.read(exe)
            require(PIN.encode() in binary and b"RMT-LOCAL-PACKAGE-V1" in binary,
                    exe + " 未内置正确的发布公钥或构建标记")
        extras = [name for name in names if name.startswith("plugins/") and name.count("/") == 1
                  and name.endswith(("-windows-x64.zip", "-windows-x64.rmtplugin"))]
        require(len(extras) == 4, "可选插件数量不正确")
        for plugin in sorted(OFFICIAL | {"text-utils"}):
            official = signed and plugin in OFFICIAL
            ext = ".rmtplugin" if official else ".zip"
            items = [f for f in extras if f.startswith("plugins/" + plugin + "-") and f.endswith(ext)]
            require(len(items) == 1, "可选插件缺失或格式不符 " + plugin)
            data = z.read(items[0])
            if official:
                require(data.startswith(MARKER), "插件包标记错误")
                PUBLIC.verify(data[-64:], data[:-64])
                data = data[len(MARKER):-64]
            with zipfile.ZipFile(BytesIO(data)) as package:
                if check_notices and plugin in OFFICIAL:
                    verify_notices(package.read("THIRD-PARTY-NOTICES.txt"), plugin)
                elif check_notices:
                    require(package.read("LICENSE") == (ROOT / "packs/examples/LICENSE").read_bytes(),
                            "示例插件的 MIT 许可不匹配 " + plugin)
                require(json.loads(package.read("plugin.json"))["name"] == plugin and not package.testzip(),
                        "插件内容不符 " + plugin)
    print("整包和三个官方可选插件均已通过 Ed25519 验签。" if signed else "未签名包结构及哈希校验通过。")


def build(args):
    require(sys.platform == "win32", "请在 Windows x64 上运行。")
    for tool in ("node", "cargo", "pwsh", "tar"):
        require(shutil.which(tool), "未找到 " + tool)
    require(int(subprocess.check_output(["node", "-p", "process.versions.node.split('.')[0]"])) >= 24,
            "需要 Node.js 24 或更新版本")
    # Validate the release inputs before requesting a key or starting a build.
    subprocess.run(["node", "tools/check-release-versions.mjs"], cwd=ROOT, check=True)
    subprocess.run(["node", "tools/check-release-versions.mjs", "--bundle"], cwd=ROOT, check=True)
    key = None
    if not args.unsigned:
        from local_signing import select_key
        key = select_key(PUBLIC, args.key, args.change_key)
    # Keep private material out of all build tools. Only the signing command
    # receives a key, using an anonymous pipe instead of a file or argument.
    env = dict(os.environ)
    for name in list(env):
        if name.startswith("CARGO_PROFILE_RELEASE_") or name in (
                "RMT_PRIVATE_DRAFT", "RMT_DISTRIBUTION_URL", "RELEASE_PRIVATE_KEY",
                "RELEASE_PUBLIC_KEY", "RMT_SIGNING_KEY", "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS"):
            del env[name]
    env["RMT_RELEASE_PUBLIC_KEY"] = PIN
    env["CARGO_TARGET_DIR"] = str(ROOT / "target/local-package")
    # stage-plugins uses the native target root. Reject cross-compilation.
    env.pop("CARGO_BUILD_TARGET", None)
    require("host: x86_64-pc-windows-msvc" in subprocess.check_output(
        ["rustc", "-vV"], env=env, text=True), "需要 x64 MSVC Rust 工具链")

    def run(*cmd, stdin=None):
        subprocess.run(cmd, env=env, input=stdin, check=True)

    print("开始本地 Release 构建，使用 Cargo.toml 的优化配置。", flush=True)
    browser = ROOT / "packs/browser"
    expected = json.loads((browser / "package-lock.json").read_bytes())["packages"]["node_modules/playwright-core"]["version"]
    installed = browser / "node_modules/playwright-core/package.json"
    if not installed.exists() or json.loads(installed.read_bytes())["version"] != expected:
        run("npm.cmd", "ci", "--prefix", "packs/browser", "--omit=dev", "--ignore-scripts",
            "--no-audit", "--no-fund", *(["--offline"] if args.offline else []))
    run("cargo", "build", "--workspace", "--release", "--locked", "--features", "local-package",
        *(["--offline"] if args.offline else []))
    stamp = datetime.now().strftime("%Y%m%d-%H%M%S-%f")
    stage = ROOT / "dist" / ("local-input-" + stamp)
    run("node", "tools/package-windows.mjs", "--local", "--out=" + stage.name)
    run("node", "tools/package-windows.mjs", "--optional", "--out=" + stage.name)
    version = json.loads((stage / "rmt-version.json").read_bytes())["version"]
    if key:
        for plugin in sorted(OFFICIAL):
            files = list((stage / "plugins").glob(plugin + "-*-windows-x64.zip"))
            require(len(files) == 1, "缺少唯一的官方插件 " + plugin)
            source = files[0]
            dest = source.with_suffix(".rmtplugin")
            run("node", "tools/sign-release.mjs", "plugin", source, "-", dest,
                stdin=key.private_bytes(fmt.Encoding.PEM, fmt.PrivateFormat.PKCS8, fmt.NoEncryption()))
            content = dest.read_bytes()
            PUBLIC.verify(content[-64:], content[:-64])
            require(content[:-64] == MARKER + source.read_bytes(), "签名插件内容发生变化")
    kind = "signed" if key else "unsigned"
    name = "RMT-Workbench-" + version + "-local-x64"
    target = stage / "deliver"
    target.mkdir()
    run("node", "tools/build/local-kit.mjs", stage, target / name, *(["--signed"] if key else []))
    package = target / (name + ".zip")
    if key:
        Path(str(package) + ".sig").write_bytes(key.sign(package.read_bytes()))
    verify(package, signed=bool(key), check_notices=True)
    if args.smoke:
        run("node", "tests/distribution/local-kit-windows.mjs", package)
    final = ROOT / "dist/local" / (version + "-" + kind + "-" + stamp)
    final.parent.mkdir(parents=True, exist_ok=True)
    target.rename(final)
    if key and not args.zip_only:
        # Pin this run's verified archive, even if another build finishes first.
        archive = final / package.name
        print("绿色版已生成，正在制作同版本 Windows 安装程序。", archive, flush=True)
        run(sys.executable, "-I", "-B", "-X", "utf8", "tools/installer/build.py",
            archive, "--beside-archive")
    print("已完成，交付目录为", final, flush=True)
    if not args.no_open:
        os.startfile(final)


def main():
    parser = argparse.ArgumentParser(description="若梦兔工作台本地制包与验签")
    actions = parser.add_mutually_exclusive_group()
    actions.add_argument("--key", type=Path, help="指定仓库外的 Ed25519 私钥文件")
    actions.add_argument("--change-key", action="store_true", help="重新选择或粘贴匹配的私钥")
    actions.add_argument("--unsigned", action="store_true", help="明确生成未签名包")
    actions.add_argument("--verify", type=Path, help="只验证已有整包及插件签名")
    parser.add_argument("--offline", action="store_true", help="仅使用本机缓存依赖")
    parser.add_argument("--zip-only", action="store_true", help="仅制作绿色版，跳过 Windows 安装程序")
    parser.add_argument("--smoke", action="store_true", help="启动隔离窗口做本地安装回归")
    parser.add_argument("--no-open", action="store_true", help="完成后不打开输出文件夹")
    args = parser.parse_args()
    if args.verify:
        verify(args.verify.resolve())
        return
    if not (args.unsigned or args.change_key or args.key):
        args.key = configured_key()
    if args.key:
        args.key = args.key.resolve()
        require(not args.key.is_relative_to(ROOT), "私钥请保存在仓库外。")
    os.chdir(ROOT)
    sys.path.insert(0, str(ROOT / "tools" / "release"))
    build(args)


if __name__ == "__main__":
    try:
        main()
    except InvalidSignature:
        sys.exit("验签失败，请勿使用此包。")
    except subprocess.CalledProcessError as exc:
        sys.exit(f"步骤失败，退出码 {exc.returncode}。请查看上方报错。")
    except (OSError, ValueError, zipfile.BadZipFile, KeyError, ImportError) as exc:
        sys.exit(f"未完成。{exc}")
