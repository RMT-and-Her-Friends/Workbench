// The architecture regression suite opens real WebViews. Test approvals use a pipe.
// Run this one fixture on a separate Win32 desktop. Never switch the user's
// input desktop. This is display isolation, not a security boundary.
using System;
using System.ComponentModel;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;

static class ArchitectureDesktop
{
    const string Variable = "RMT_ARCHITECTURE_DESKTOP";
    const int UOI_NAME = 2;
    const uint CREATE_NO_WINDOW = 0x08000000;
    const uint STARTF_USESTDHANDLES = 0x100;

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct Startup {
        public int cb;
        public string reserved, desktop, title;
        public int x, y, width, height, columns, rows, fill;
        public uint flags;
        public short show, reservedBytes;
        public IntPtr reservedData, stdin, stdout, stderr;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct Child {
        public IntPtr process, thread;
        public uint processId, threadId;
    }

    [DllImport("user32", CharSet=CharSet.Unicode, SetLastError=true)]
    static extern IntPtr CreateDesktop(string name, IntPtr device, IntPtr mode, int flags, uint access, IntPtr security);
    [DllImport("user32")] static extern bool CloseDesktop(IntPtr handle);
    [DllImport("user32", SetLastError=true)] static extern IntPtr GetThreadDesktop(uint id);
    [DllImport("user32", CharSet=CharSet.Unicode, SetLastError=true)]
    static extern bool GetUserObjectInformation(IntPtr handle, int index, StringBuilder value, int bytes, out int needed);
    [DllImport("kernel32")] static extern uint GetCurrentThreadId();
    [DllImport("kernel32")] static extern IntPtr GetStdHandle(int id);
    [DllImport("kernel32")] static extern uint SetErrorMode(uint mode);
    [DllImport("kernel32", CharSet=CharSet.Unicode, SetLastError=true)]
    static extern bool CreateProcess(string path, StringBuilder cmd, IntPtr processSecurity, IntPtr threadSecurity,
        bool inherit, uint flags, IntPtr environment, string cwd, ref Startup startup, out Child child);
    [DllImport("kernel32", SetLastError=true)] static extern uint WaitForSingleObject(IntPtr handle, uint timeout);
    [DllImport("kernel32", SetLastError=true)] static extern bool GetExitCodeProcess(IntPtr process, out int code);
    [DllImport("kernel32")] static extern bool CloseHandle(IntPtr handle);

    static string DesktopName() {
        var name = new StringBuilder(256);
        int needed;
        var desktop = GetThreadDesktop(GetCurrentThreadId());
        if (desktop == IntPtr.Zero || !GetUserObjectInformation(desktop, UOI_NAME, name, name.Capacity*2, out needed))
            throw new Win32Exception();
        return name.ToString();
    }

    static int Main(string[] args) {
        // Child tools inherit this process-local mode. Report failures through
        // the test log instead of opening a system error dialog.
        SetErrorMode(0x8003);
        try {
            if (args.Length == 1 && args[0] == "--check") {
                var actual = DesktopName();
                if (!actual.StartsWith("RmtArchitecture-", StringComparison.Ordinal) ||
                    actual != Environment.GetEnvironmentVariable(Variable))
                    throw new InvalidOperationException("The private test desktop was not inherited.");
                Console.WriteLine("PASS isolated UI desktop " + actual);
                return 0;
            }
            if (args.Length != 1 || Path.GetFileName(args[0]) != "node.exe" || !File.Exists(args[0]))
                throw new ArgumentException("Expected Node.js for the workbench architecture tests.");
            string name = "RmtArchitecture-" + Guid.NewGuid().ToString("N");
            // DESKTOP_READOBJECTS | DESKTOP_CREATEWINDOW | DESKTOP_WRITEOBJECTS
            var handle = CreateDesktop(name, IntPtr.Zero, IntPtr.Zero, 0, 0x83, IntPtr.Zero);
            if (handle == IntPtr.Zero) throw new Win32Exception();
            try {
                Environment.SetEnvironmentVariable(Variable, name);
                var info = new Startup {
                    cb = Marshal.SizeOf(typeof(Startup)), desktop = name, flags = STARTF_USESTDHANDLES,
                    stdin = GetStdHandle(-10), stdout = GetStdHandle(-11), stderr = GetStdHandle(-12)
                };
                var command = new StringBuilder("\"" + args[0] + "\" tools/verify-service-architecture.mjs --isolated");
                Child child;
                if (!CreateProcess(args[0], command, IntPtr.Zero, IntPtr.Zero, true, CREATE_NO_WINDOW,
                    IntPtr.Zero, Directory.GetCurrentDirectory(), ref info, out child))
                    throw new Win32Exception();
                CloseHandle(child.thread);
                try {
                    int result;
                    if (WaitForSingleObject(child.process, uint.MaxValue) != 0 ||
                        !GetExitCodeProcess(child.process, out result)) throw new Win32Exception();
                    return result;
                } finally { CloseHandle(child.process); }
            } finally { CloseDesktop(handle); }
        } catch (Exception e) {
            Console.Error.WriteLine("Architecture test desktop failed: " + e.Message);
            return 1;
        }
    }
}
