"""User-operated local Ed25519 key selection. Never send private material to GitHub."""
import os
from pathlib import Path
import tempfile

from cryptography.exceptions import InvalidSignature, UnsupportedAlgorithm
from cryptography.hazmat.primitives import serialization as fmt
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey


def read_key(raw, public, password=None):
    raw = raw.strip()
    loader = fmt.load_ssh_private_key if raw.startswith(b"-----BEGIN OPENSSH PRIVATE KEY-----") else fmt.load_pem_private_key
    try:
        key = loader(raw, password=password)
    except (TypeError, ValueError, UnsupportedAlgorithm) as exc:
        raise ValueError("密钥格式或口令不正确，请使用完整的 Ed25519 OpenSSH 或 PKCS#8 私钥。") from exc
    if not isinstance(key, Ed25519PrivateKey):
        raise ValueError("需要 Ed25519 发布密钥。")
    try:
        public.verify(key.sign(b"RMT local release key check"), b"RMT local release key check")
    except InvalidSignature:
        raise ValueError("私钥与工作台的发布公钥不匹配。") from None
    return key


def key_file(path):
    if path.resolve().is_relative_to(Path(__file__).resolve().parents[2]):
        raise ValueError("请将私钥保存在项目目录以外。")
    if not path.is_file() or path.stat().st_size > 16384:
        raise ValueError("请选择有效的密钥文件。")
    return path.read_bytes()


def save_key(key, path):
    import win32crypt
    raw = key.private_bytes(fmt.Encoding.PEM, fmt.PrivateFormat.PKCS8, fmt.NoEncryption())
    protected = win32crypt.CryptProtectData(raw, "RMT Workbench release", None, None, None, 1)
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as f:
        f.write(protected)
    os.replace(f.name, path)


def prompt(public, cache):
    import tkinter as tk
    from tkinter import filedialog, ttk, messagebox

    root = tk.Tk()
    root.title("若梦兔工作台 · 本地发布签名")
    root.resizable(False, False)
    panel = ttk.Frame(root, padding=20)
    panel.grid()
    ttk.Label(panel, text="选择或粘贴工作台专用的 Ed25519 私钥", font=("Microsoft YaHei UI", 12, "bold")).grid(
        row=0, column=0, columnspan=2, sticky="w")
    ttk.Label(panel, text="支持 Bitwarden 的 OpenSSH 格式和 PKCS#8。仅在本机签名，不上传。").grid(
        row=1, column=0, columnspan=2, sticky="w", pady=(6, 14))
    secret = ttk.Entry(panel, width=48, show="●")
    secret.grid(row=2, column=0, sticky="ew", padx=(0, 10))

    def load_file():
        filename = filedialog.askopenfilename(parent=root, title="选择仓库外的发布私钥文件")
        if filename:
            try:
                data = key_file(Path(filename)).decode("ascii")
                secret.delete(0, "end")
                secret.insert(0, data)
            except (OSError, ValueError):
                messagebox.showerror("无法读取", "请在仓库外选择有效的发布密钥文件。", parent=root)

    ttk.Button(panel, text="选择文件", command=load_file).grid(row=2, column=1)
    ttk.Label(panel, text="密钥口令（无口令请留空）").grid(row=3, column=0, sticky="w", pady=(12, 4))
    password = ttk.Entry(panel, width=48, show="●")
    password.grid(row=4, column=0, sticky="ew", padx=(0, 10))
    remember = tk.BooleanVar(value=False)
    ttk.Checkbutton(panel, variable=remember, text="用当前 Windows 账户加密保存，以后双击即可签名").grid(
        row=5, column=0, columnspan=2, sticky="w", pady=(14, 4))
    ttk.Label(panel, text="仅在个人可信电脑上勾选。同一账户运行的程序也可能解密，请保留原始备份。").grid(
        row=6, column=0, columnspan=2, sticky="w")
    result = []

    def confirm():
        try:
            key = read_key(secret.get().encode(), public, password.get().encode() or None)
            if remember.get():
                save_key(key, cache)
        except ValueError as exc:
            messagebox.showerror("检查失败", str(exc), parent=root)
            return
        except Exception:
            messagebox.showerror("无法保存", "Windows 加密保存失败。请检查 pywin32 或取消勾选后重试。", parent=root)
            return
        secret.delete(0, "end")
        password.delete(0, "end")
        result.append(key)
        root.destroy()

    ttk.Button(panel, text="取消", command=root.destroy).grid(row=7, column=0, sticky="e", padx=10, pady=(16, 0))
    ttk.Button(panel, text="核对并打包", command=confirm).grid(row=7, column=1, pady=(16, 0))
    secret.focus_set()
    root.mainloop()
    if not result:
        raise SystemExit("用户取消，未生成新包。")
    return result[0]


def select_key(public, key_path, change):
    if key_path:
        return read_key(key_file(key_path), public)
    path = Path(os.environ["LOCALAPPDATA"]) / "RMT" / "WorkbenchSigning" / "release.ed25519.dpapi"
    if not change and path.is_file():
        try:
            import win32crypt
            raw = win32crypt.CryptUnprotectData(path.read_bytes(), None, None, None, 1)[1]
            return read_key(raw, public)
        except Exception:
            raise ValueError("已保存的密钥无法使用。请用 --change-key 重新核对。") from None
    return prompt(public, path)
