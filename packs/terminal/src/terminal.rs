//! Explicitly approved program launches and PowerShell invocations. The job limits the
//! lifetime of child processes. It does not sandbox a command's side effects.
use base64::prelude::*;
use rmt_local_path::{MAX_PATH, check, open_path, validate_path};
use rmt_mcp_server::ToolError;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env,
    ffi::{OsStr, OsString},
    io::{self, PipeReader, Read, Write, pipe},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{
            ERROR_BROKEN_PIPE, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0,
            WAIT_TIMEOUT,
        },
        System::{
            JobObjects::{
                CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject,
            },
            Pipes::{CreatePipe, PeekNamedPipe},
            SystemInformation::GetSystemDirectoryW,
            Threading::{
                CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
                DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess,
                InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST,
                PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW,
                UpdateProcThreadAttribute, WaitForSingleObject,
            },
        },
    },
    core::{PCWSTR, PWSTR},
};

const BAD_ARGS: &str = "工具参数格式不正确。";
const MAX_COMMAND: usize = 4096;
const OUTPUT_LIMIT: usize = 16 * 1024;
const TIMEOUT: Duration = Duration::from_secs(20);
const READ_ERROR: &str = "无法读取程序输出。";

pub(super) fn catalog() -> Vec<Value> {
    let mut tools = vec![
        json!({
            "name":"run_command","risk":"openWrite", "title":"PowerShell", "group":"terminal",
            "description":"每次须经用户确认。以当前用户权限在指定本机绝对目录执行一条非交互 Windows PowerShell 命令。命令可更改系统，停止无法撤销已生效的操作。限时 20 秒，stdout 和 stderr 各返回前 16 KiB，检查 exit_code 和 truncated。",
            "approval":true, "confirm":"once",
            "parameters":{
                "type":"object", "additionalProperties":false, "required":["cwd","command"],
                "properties":{
                    "cwd":{"type":"string","minLength":1,"maxLength":MAX_PATH},
                    "command":{"type":"string","minLength":1,"maxLength":MAX_COMMAND}
                }
            }
        }),
        super::program::spec(),
    ];
    tools.extend(super::process::catalog());
    tools
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Action {
    cwd: String,
    command: String,
}

fn prepare(name: &str, arguments: &str) -> Result<Action, String> {
    if name != "run_command"
        || arguments.len() > 16 * 1024
        || !arguments.trim_start().starts_with('{')
    {
        return Err(BAD_ARGS.into());
    }
    let action: Action = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
    validate_path(&action.cwd, true)?;
    if action.command.trim().is_empty() || action.command.chars().count() > MAX_COMMAND {
        return Err("请提供 1 到 4096 个字符的有效命令。".into());
    }
    // Do not rewrite the command between approval and execution. Allow ordinary
    // line breaks and indentation, but reject misleading preview characters.
    let invisible = |c: char| {
        matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' |
            '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
        )
    };
    if action.cwd.chars().any(invisible)
        || action
            .command
            .replace("\r\n", "\n")
            .chars()
            .any(|c| invisible(c) || c.is_control() && !matches!(c, '\n' | '\t'))
    {
        return Err("命令或目录含有影响预览的控制字符，请移除后重试。".into());
    }
    Ok(action)
}

pub(super) fn execute(
    name: &str,
    arguments: &str,
    cancelled: &AtomicBool,
) -> Result<Value, ToolError> {
    check(cancelled)?;
    match name {
        "run_command" => prepare(name, arguments)?.execute(cancelled),
        "run_program" => super::program::execute(arguments, cancelled),
        _ => super::process::execute(name, arguments, cancelled).map_err(Into::into),
    }
}

impl Action {
    fn execute(&self, cancelled: &AtomicBool) -> Result<Value, ToolError> {
        check(cancelled)?;
        let _parents = open_path(Path::new(&self.cwd), true, cancelled)?;
        let exe = system_dir()
            .map_err(|_| "无法获取系统目录。")?
            .join(r"WindowsPowerShell\v1.0\powershell.exe");
        let line = command_line(exe.as_os_str(), &self.command);
        run(&exe, line, &self.cwd, "", cancelled).map(|(_, value)| value)
    }
}

pub(super) fn run(
    exe: &Path,
    line: Vec<u16>,
    cwd: &str,
    stdin: &str,
    cancelled: &AtomicBool,
) -> Result<(u32, Value), ToolError> {
    let deadline = Instant::now() + TIMEOUT;
    let check_time = || -> Result<(), ToolError> {
        check(cancelled)?;
        if Instant::now() >= deadline {
            return Err(ToolError::Timeout(
                "命令运行超过 20 秒，已停止进程树。已产生的更改无法撤销。".into(),
            ));
        }
        Ok(())
    };
    let job = new_job().map_err(|_| "无法创建受控进程，未执行命令。")?;
    check_time()?;
    let (process, pid, out, err) =
        spawn(&job, exe, line, cwd, stdin).map_err(|e| format!("无法启动程序：{e}"))?;
    let mut stdout = Output::default();
    let mut stderr = Output::default();
    let mut drain = || -> Result<bool, ToolError> {
        check_time()?;
        // Always give both pipes a turn. A busy stdout must never block stderr.
        let a = stdout.poll(&out).map_err(|_| READ_ERROR)?;
        let b = stderr.poll(&err).map_err(|_| READ_ERROR)?;
        Ok(a || b)
    };
    loop {
        let busy = drain()?;
        // SAFETY: process owns a live process handle until this function returns.
        match unsafe { WaitForSingleObject(raw(&process), if busy { 0 } else { 15 }) } {
            WAIT_OBJECT_0 => break,
            WAIT_TIMEOUT => continue,
            _ => return Err("无法等待命令结束，已停止进程树。".into()),
        }
    }
    // PowerShell can exit while a child still owns one of the pipes. Closing
    // the job first prevents detached children or an unbounded wait for EOF.
    drop(job);
    while drain()? {}
    let mut code = 0;
    // SAFETY: the process has signalled and code is writable.
    unsafe { GetExitCodeProcess(raw(&process), &mut code) }.map_err(|_| "无法读取命令退出码。")?;
    Ok((
        pid,
        json!({
            "exit_code":code,
            "stdout":stdout.text(), "stderr":stderr.text(),
            "stdout_bytes":stdout.total, "stderr_bytes":stderr.total,
            "truncated":stdout.total > OUTPUT_LIMIT as u64 || stderr.total > OUTPUT_LIMIT as u64,
        }),
    ))
}

#[derive(Default)]
struct Output {
    bytes: Vec<u8>,
    total: u64,
}

impl Output {
    fn push(&mut self, bytes: &[u8]) {
        self.total += bytes.len() as u64;
        self.bytes
            .extend_from_slice(&bytes[..bytes.len().min(OUTPUT_LIMIT - self.bytes.len())]);
    }

    fn text(&self) -> String {
        let mut bytes = self.bytes.as_slice();
        if self.total > bytes.len() as u64
            && let Err(e) = std::str::from_utf8(bytes)
            && e.error_len().is_none()
        {
            bytes = &bytes[..e.valid_up_to()];
        }
        String::from_utf8_lossy(bytes).into_owned()
    }

    fn poll(&mut self, mut pipe: &PipeReader) -> io::Result<bool> {
        let mut available = 0;
        // SAFETY: only this thread reads this anonymous pipe. The writer never
        // inherits the read end, so a bounded read cannot race a second reader.
        let peek = unsafe { PeekNamedPipe(raw(pipe), None, 0, None, Some(&mut available), None) };
        match peek {
            Err(e) if e.code() == ERROR_BROKEN_PIPE.to_hresult() => return Ok(false),
            Err(e) => return Err(e.into()),
            Ok(()) if available == 0 => return Ok(false),
            Ok(()) => {}
        }
        let mut buf = [0; 8192];
        let len = buf.len().min(available as usize);
        let n = pipe.read(&mut buf[..len])?;
        self.push(&buf[..n]);
        Ok(n > 0)
    }
}

fn raw(handle: &impl AsRawHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

fn new_job() -> io::Result<OwnedHandle> {
    // SAFETY: an anonymous, non-inheritable job. Transfer its unique handle
    // immediately so every error, cancellation or unwind releases the tree.
    let handle = unsafe { CreateJobObjectW(None, PCWSTR::null())? };
    let job = unsafe { OwnedHandle::from_raw_handle(handle.0) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: limits matches the selected information class and remains live.
    unsafe {
        SetInformationJobObject(
            raw(&job),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )?;
    }
    Ok(job)
}

fn system_dir() -> io::Result<PathBuf> {
    let mut buf = vec![0u16; 32768];
    // SAFETY: the API receives the actual length of this writable buffer.
    let n = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    if n == 0 || n >= buf.len() {
        return Err(io::Error::last_os_error());
    }
    Ok(OsString::from_wide(&buf[..n]).into())
}

// Build a sorted, double-NUL-terminated Unicode environment block. Application
// credentials, debugger settings and PowerShell profile overrides stay out.
fn environment(system: &Path) -> io::Result<Vec<u16>> {
    let root = system
        .parent()
        .ok_or_else(|| io::Error::other("系统目录无效"))?;
    let mut vars = BTreeMap::new();
    for name in [
        "APPDATA",
        "COMMONPROGRAMFILES",
        "HOMEDRIVE",
        "HOMEPATH",
        "LOCALAPPDATA",
        "NUMBER_OF_PROCESSORS",
        "OS",
        "PATH",
        "PATHEXT",
        "PROCESSOR_ARCHITECTURE",
        "PROGRAMDATA",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "PUBLIC",
        "SYSTEMDRIVE",
        "TEMP",
        "TMP",
        "USERPROFILE",
    ] {
        if let Some(value) = env::var_os(name) {
            vars.insert(name, value);
        }
    }
    vars.insert("COMSPEC", system.join("cmd.exe").into_os_string());
    vars.insert("SYSTEMROOT", root.as_os_str().to_owned());
    vars.insert("WINDIR", root.as_os_str().to_owned());
    let mut block = Vec::new();
    for (key, value) in vars {
        block.extend(key.encode_utf16());
        block.push(b'=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

// Windows PowerShell's documented UTF-16LE input avoids a second round of
// quoting/parsing by the Windows command-line parser. Do not interpolate the
// working directory into the script. CreateProcessW receives it separately.
fn command_line(exe: &OsStr, command: &str) -> Vec<u16> {
    // Module auto-loading emits CLIXML progress on stderr even for a successful
    // command. Suppress progress only. Warnings and errors remain visible.
    let prefix = concat!(
        "[Console]::OutputEncoding = $OutputEncoding = [System.Text.UTF8Encoding]::new($false)\r\n",
        "$ProgressPreference = 'SilentlyContinue'\r\n",
    );
    let source: Vec<u8> = prefix
        .encode_utf16()
        .chain(command.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    let mut line = OsString::from("\"");
    line.push(exe);
    line.push("\" -NoLogo -NoProfile -NonInteractive -OutputFormat Text -EncodedCommand ");
    line.push(BASE64_STANDARD.encode(source));
    line.encode_wide().chain([0]).collect()
}

struct Attributes(LPPROC_THREAD_ATTRIBUTE_LIST);

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: built only after successful initialization. The list's
        // backing buffer and both handle arrays still live in spawn().
        unsafe { DeleteProcThreadAttributeList(self.0) };
    }
}

pub(super) fn launch(exe: &Path, mut line: Vec<u16>, cwd: &str) -> io::Result<u32> {
    let program: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let cwd: Vec<u16> = cwd.encode_utf16().chain([0]).collect();
    let env = environment(&system_dir()?)?;
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    // No shell, inherited plugin handles or inherited plugin environment.
    unsafe {
        CreateProcessW(
            PCWSTR(program.as_ptr()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
            Some(env.as_ptr().cast()),
            PCWSTR(cwd.as_ptr()),
            &startup,
            &mut info,
        )?;
        drop(OwnedHandle::from_raw_handle(info.hThread.0));
        drop(OwnedHandle::from_raw_handle(info.hProcess.0));
    }
    Ok(info.dwProcessId)
}

fn stdin_pipe(text: &str) -> io::Result<OwnedHandle> {
    let (mut read, mut write) = (HANDLE::default(), HANDLE::default());
    // Reserve room for the bounded input before spawning, then close the
    // writer. A child that never reads stdin cannot block cancellation.
    let (reader, mut writer) = unsafe {
        CreatePipe(&mut read, &mut write, None, 8192)?;
        (
            OwnedHandle::from_raw_handle(read.0),
            std::fs::File::from_raw_handle(write.0),
        )
    };
    writer.write_all(text.as_bytes())?;
    Ok(reader)
}

fn spawn(
    job: &OwnedHandle,
    exe: &Path,
    mut line: Vec<u16>,
    cwd: &str,
    stdin: &str,
) -> io::Result<(OwnedHandle, u32, PipeReader, PipeReader)> {
    let system = system_dir()?;
    let program: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let cwd: Vec<u16> = cwd.encode_utf16().chain([0]).collect();
    let env = environment(&system)?;

    let input = stdin_pipe(stdin)?;
    let (out, stdout_writer) = pipe()?;
    let (err, stderr_writer) = pipe()?;
    let inherited = [raw(&input), raw(&stdout_writer), raw(&stderr_writer)];
    let jobs = [raw(job)];

    // Both attributes are applied at process creation. No child instruction
    // runs before assignment to the kill-on-close job, even if the app exits.
    let mut bytes = 0;
    // SAFETY: this first call only queries the required size.
    let _ = unsafe { InitializeProcThreadAttributeList(None, 2, None, &mut bytes) };
    if bytes == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut storage = vec![0u128; bytes.div_ceil(size_of::<u128>())];
    let list = LPPROC_THREAD_ATTRIBUTE_LIST(storage.as_mut_ptr().cast());
    // SAFETY: storage is aligned, large enough, and outlives the list.
    unsafe { InitializeProcThreadAttributeList(Some(list), 2, None, &mut bytes)? };
    let attrs = Attributes(list);
    // SAFETY: the handles remain owned until after process creation. Only
    // these three pipe ends can be inherited, never the job or readback ends.
    unsafe {
        for handle in inherited {
            SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)?;
        }
        for (key, handles) in [
            (PROC_THREAD_ATTRIBUTE_HANDLE_LIST, inherited.as_slice()),
            (PROC_THREAD_ATTRIBUTE_JOB_LIST, jobs.as_slice()),
        ] {
            UpdateProcThreadAttribute(
                attrs.0,
                0,
                key as usize,
                Some(handles.as_ptr().cast()),
                size_of_val(handles),
                None,
                None,
            )?;
        }
    }
    let startup = STARTUPINFOEXW {
        StartupInfo: STARTUPINFOW {
            cb: size_of::<STARTUPINFOEXW>() as u32,
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: inherited[0],
            hStdOutput: inherited[1],
            hStdError: inherited[2],
            ..Default::default()
        },
        lpAttributeList: attrs.0,
    };
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: all strings are NUL-terminated, line is writable, and startup's
    // extended attributes plus the Unicode environment stay live for the call.
    unsafe {
        CreateProcessW(
            PCWSTR(program.as_ptr()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            true,
            CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
            Some(env.as_ptr().cast()),
            PCWSTR(cwd.as_ptr()),
            &startup.StartupInfo,
            &mut info,
        )?;
        // Windows transferred both handles. We only need the process handle.
        drop(OwnedHandle::from_raw_handle(info.hThread.0));
        Ok((
            OwnedHandle::from_raw_handle(info.hProcess.0),
            info.dwProcessId,
            out,
            err,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The runner's TEMP may contain an 8.3 alias. These commands only need a
    // readable local directory, so use the package's absolute source path.
    const TEST_CWD: &str = env!("CARGO_MANIFEST_DIR");

    fn args(cwd: &str, command: &str) -> String {
        json!({"cwd":cwd,"command":command}).to_string()
    }

    #[test]
    fn preserves_the_approved_command_without_inspecting_the_directory() {
        let script = "  $x = '中文 \"字符\"'\r\nWrite-Output $x  ";
        let cwd = r"Z:\尚未创建的目录";
        let action = prepare("run_command", &args(cwd, script)).unwrap();
        assert_eq!(action.cwd, cwd);
        assert_eq!(action.command, script);
        assert_eq!(
            action.execute(&AtomicBool::new(true)).unwrap_err(),
            ToolError::Failure("已取消".into())
        );
        let spec = &catalog()[0];
        assert_eq!(spec["approval"], true);
        assert_eq!(spec["confirm"], "once");
        assert_eq!(spec["group"], "terminal");
    }

    #[test]
    fn reject_ambiguous_parameters_and_nonlocal_paths() {
        let cwd = r"C:\Work";
        for path in [
            "",
            "relative",
            r"C:temp",
            r"\\server\share",
            r"\\?\C:\temp",
            r"C:\Work\..",
            r"C:\Work\.ssh",
            r"C:\Users\RUNNER~1\AppData\Local\Temp",
        ] {
            assert!(prepare("run_command", &args(path, "pwd")).is_err());
        }
        for command in [
            "  \r\n",
            "a\0b",
            "a\rb",
            "a\u{1b}b",
            "a\u{61c}b",
            "a\u{202e}b",
            "a\u{2068}b",
            "a\u{200b}b",
            &"a".repeat(MAX_COMMAND + 1),
        ] {
            assert!(prepare("run_command", &args(cwd, command)).is_err());
        }
        for raw in [
            r#"["C:\\Work","pwd"]"#,
            r#"{"cwd":"C:\\Work","command":"pwd","command":"dir"}"#,
            r#"{"cwd":"C:\\Work","command":"pwd","elevate":true}"#,
        ] {
            assert!(prepare("run_command", raw).is_err());
        }
        assert!(prepare("not_a_command", &args(cwd, "pwd")).is_err());
    }

    #[test]
    fn powershell_captures_utf8_and_nonzero_exit_without_merging_streams() {
        let action = prepare(
            "run_command",
            &args(
                TEST_CWD,
                "[Console]::Out.Write('中文'); [Console]::Error.Write('提示'); exit 7",
            ),
        )
        .unwrap();
        let result = action.execute(&AtomicBool::new(false)).unwrap();
        assert_eq!(result["exit_code"], 7);
        assert_eq!(result["stdout"], "中文");
        assert_eq!(result["stderr"], "提示");
        assert_eq!(result["stdout_bytes"], 6);
        assert_eq!(result["stderr_bytes"], 6);
        assert_eq!(result["truncated"], false);
    }

    #[test]
    fn cancellation_interrupts_a_silent_command() {
        let action = prepare("run_command", &args(TEST_CWD, "Start-Sleep -Seconds 30")).unwrap();
        let cancel = AtomicBool::new(false);
        let start = Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(200));
                cancel.store(true, std::sync::atomic::Ordering::Release);
            });
            assert_eq!(
                action.execute(&cancel).unwrap_err(),
                ToolError::Failure("已取消".into())
            );
        });
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn large_stderr_is_drained_and_a_child_cannot_outlive_the_shell() {
        use windows::Win32::{
            Foundation::ERROR_INVALID_PARAMETER,
            System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE},
        };

        // Avoid Start-Process and Start-Sleep module discovery on cold CI hosts.
        // The child itself writes its PID to inherited stdout before signalling.
        // Only then may the parent exit, with the child still holding the pipes.
        let command = r#"$ErrorActionPreference = 'Stop'
$env:RMT_TEST_READY = [Guid]::NewGuid().ToString()
$ready = [Threading.EventWaitHandle]::new($false, 'ManualReset', $env:RMT_TEST_READY)
$start = [Diagnostics.ProcessStartInfo]::new("$PSHOME\powershell.exe")
$start.UseShellExecute = $false
$start.Arguments = '-NoLogo -NoProfile -NonInteractive -Command "[Console]::Out.Write($PID); [void][Threading.EventWaitHandle]::OpenExisting($env:RMT_TEST_READY).Set(); [Threading.Thread]::Sleep(30000)"'
$child = [Diagnostics.Process]::Start($start)
if (!$ready.WaitOne(10000)) { throw 'Child did not signal readiness' }
[Console]::Error.Write(('x' * 65536))
if ($child.HasExited) { throw 'Child exited before the shell' }"#;
        let action = prepare("run_command", &args(TEST_CWD, command)).unwrap();
        let result = action.execute(&AtomicBool::new(false)).unwrap();
        assert_eq!(result["exit_code"], 0, "{result}");
        assert_eq!(result["stderr_bytes"], 65536);
        assert_eq!(result["stderr"].as_str().unwrap().len(), OUTPUT_LIMIT);
        assert_eq!(result["truncated"], true);

        let pid = result["stdout"].as_str().unwrap().trim().parse().unwrap();
        // SAFETY: request only the right to wait for the test subprocess.
        match unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
            Ok(handle) => {
                // SAFETY: take ownership of the returned handle until after the wait.
                let child = unsafe { OwnedHandle::from_raw_handle(handle.0) };
                assert_eq!(
                    unsafe { WaitForSingleObject(raw(&child), 2000) },
                    WAIT_OBJECT_0
                );
            }
            // Its process object may already have been released by Windows.
            Err(e) => assert_eq!(e.code(), ERROR_INVALID_PARAMETER.to_hresult()),
        }
    }

    #[test]
    fn output_cap_preserves_unicode_and_total_bytes() {
        let mut out = Output::default();
        out.push(&vec![b'x'; OUTPUT_LIMIT - 1]);
        out.push("汉字".as_bytes());
        out.push(b"trailing");
        assert_eq!(out.bytes.len(), OUTPUT_LIMIT);
        assert_eq!(out.total, (OUTPUT_LIMIT + 13) as u64);
        assert_eq!(out.text(), "x".repeat(OUTPUT_LIMIT - 1));
        assert!(!out.text().contains("trailing"));
    }

    #[test]
    fn unicode_command_line_and_environment_match_the_contract() {
        let exe = OsStr::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
        let command = "Write-Output '你好'; Write-Output \"$env:TEMP\"";
        let line = command_line(exe, command);
        assert!(line.len() < 32768);
        let text = String::from_utf16(line.strip_suffix(&[0]).unwrap()).unwrap();
        let (flags, payload) = text.split_once(" -EncodedCommand ").unwrap();
        assert!(flags.ends_with("-NoProfile -NonInteractive -OutputFormat Text"));
        let bytes = BASE64_STANDARD.decode(payload).unwrap();
        let words: Vec<_> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect();
        assert!(String::from_utf16(&words).unwrap().ends_with(command));

        let block = environment(Path::new(r"C:\Windows\System32")).unwrap();
        assert!(block.ends_with(&[0, 0]));
        let env = String::from_utf16_lossy(&block);
        let mut names = env
            .split('\0')
            .filter_map(|s| s.split_once('=').map(|pair| pair.0));
        assert!(names.clone().is_sorted());
        assert!(names.clone().any(|key| key == "SYSTEMROOT"));
        assert!(!names.any(|key| key.starts_with("RMT_")
            || key.contains("DEBUG")
            || key.starts_with("WEBVIEW2_")));
    }
}
