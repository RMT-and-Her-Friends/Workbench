// The only executable launched here is the development host embedded at build time.
using System;
using System.Diagnostics;
using System.IO;
using System.Text;
using System.Threading;
using System.Reflection;
using System.Collections.Generic;

partial class StudioPackages {
    static Process child;
    static string installation;
    static readonly object SessionLock=new object();

    static void StopTrial() {
        lock(SessionLock) { CloseTrial(); }
    }
    static void CloseTrial() {
        if(child!=null) {
            if(!child.HasExited) {
                child.StandardInput.Close();
                if(!child.WaitForExit(8000))throw new InvalidDataException("旧工作台尚未结束，不能重载。");
            }
            child.Dispose();
            child=null;
        }
        if(installation==null)return;
        for(int i=0;i<40;i++) {
            try {
                Directory.Delete(installation,true);
                installation=null;
                return;
            } catch(IOException) { Thread.Sleep(100); }
              catch(UnauthorizedAccessException) { Thread.Sleep(100); }
        }
        throw new InvalidDataException("无法清理临时安装，请关闭试运行后重试。");
    }

    static object StartTrial(byte[][] packages) {
        lock(SessionLock) { return LaunchTrial(packages); }
    }
    static object LaunchTrial(byte[][] packages) {
        CloseTrial();
        Assert(packages.Length>=1 && packages.Length<=8,"每次最多 8 个界面包。");
        string dir=Path.Combine(Path.GetTempPath(),"rmt-ui-trial-"+Guid.NewGuid().ToString("N"));
        Assert(!Directory.Exists(dir),"临时安装已被占用。");
        Directory.CreateDirectory(dir);
        installation=dir;
        try {
            string plugins=Directory.CreateDirectory(Path.Combine(dir,"plugins")).FullName;
            var assembly=Assembly.GetExecutingAssembly();
            foreach(string name in assembly.GetManifestResourceNames()) {
                string target=Path.Combine(name=="trial-shell.zip"?plugins:dir,name);
                using(var input=assembly.GetManifestResourceStream(name))
                using(var output=new FileStream(target,FileMode.CreateNew,FileAccess.Write))input.CopyTo(output);
            }
            for(int i=0;i<packages.Length;i++)File.WriteAllBytes(Path.Combine(dir,i+".zip"),packages[i]);
            var info=new ProcessStartInfo(Path.Combine(dir,"rmt-workbench.exe"),packages.Length.ToString()) {
                UseShellExecute=false,WorkingDirectory=dir,RedirectStandardInput=true,
                RedirectStandardOutput=true,RedirectStandardError=true,CreateNoWindow=true,
                StandardOutputEncoding=Utf,StandardErrorEncoding=Utf
            };
            info.EnvironmentVariables.Clear();
            foreach(string key in new[]{"SystemRoot","WINDIR","ProgramFiles","ProgramFiles(x86)","SystemDrive","ComSpec","USERPROFILE","LOCALAPPDATA","APPDATA"}) {
                string value=Environment.GetEnvironmentVariable(key);
                if(!String.IsNullOrEmpty(value))info.EnvironmentVariables[key]=value;
            }
            info.EnvironmentVariables["PATH"]=Environment.SystemDirectory;
            info.EnvironmentVariables["TEMP"]=info.EnvironmentVariables["TMP"]=dir;
            child=Process.Start(info);
            child.Exited+=(sender,e)=>ThreadPool.QueueUserWorkItem(delegate {
                lock(SessionLock) {
                    if(Object.ReferenceEquals(child,sender)) {
                        try { CloseTrial(); } catch(InvalidDataException) { /* Retry on stop. */ }
                    }
                }
            });
            child.EnableRaisingEvents=true;
            var errors=child.StandardError.ReadToEndAsync();
            var result=child.StandardOutput.ReadLineAsync();
            Assert(result.Wait(30000),"加载超时，请检查 WebView2 和隔离环境。");
            if(result.Result==null) {
                string reason=errors.Wait(1500)?errors.Result.Trim():"";
                throw new InvalidDataException("加载受阻。"+(reason.StartsWith("Error: ")&&reason.Length<300?reason:"请检查隔离环境和界面包。"));
            }
            var report=Json.Deserialize<Dictionary<string,object>>(result.Result);
            report["session"]=Path.GetFileName(dir);
            return report;
        } catch {
            StopTrial();
            throw;
        }
    }

    // Only the standalone command line accepts package paths. The service
    // accepts in-memory files and has no method for selecting an executable.
    static void TrialConsole(string[] args) {
        Console.InputEncoding=new UTF8Encoding(false);
        Console.OutputEncoding=new UTF8Encoding(false);
        try {
            string command;
            while((command=Console.ReadLine())!=null && command=="run") {
                try {
                    Assert(args.Length<=9,"测试依赖过多");
                    var packages=new byte[args.Length-1][];
                    for(int i=1;i<args.Length;i++) {
                        Assert(new FileInfo(args[i]).Length<=8*1024*1024,"ZIP 超过 8 MiB");
                        packages[i-1]=File.ReadAllBytes(args[i]);
                    }
                    Reply(StartTrial(packages));
                } catch(InvalidDataException e) { Reply(new {stage="受阻",detail=e.Message}); }
                  catch(Exception) { Reply(new {stage="受阻",detail="请检查独立安装、包和 WebView2。"}); }
            }
        } finally { StopTrial(); }
    }
}
