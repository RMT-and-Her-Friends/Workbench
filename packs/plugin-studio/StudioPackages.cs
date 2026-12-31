// Plugin Studio 1.0.2. Windows inbox .NET Framework, Workbench service protocol v1.
// Accept only in-memory UI sources. Never run project code or accept a filesystem path.
using System;
using System.Text;
using System.IO;
using System.IO.Compression;
using System.Collections.Generic;
using System.Text.RegularExpressions;
using System.Web.Script.Serialization;
using System.Windows.Forms;
using Dict = System.Collections.Generic.Dictionary<string,object>;

partial class StudioPackages {
    const int Budget=262144;
    static readonly UTF8Encoding Utf=new UTF8Encoding(false,true);
    static readonly JavaScriptSerializer Json=new JavaScriptSerializer { MaxJsonLength=1500000, RecursionLimit=48 };
    static object Value(Dict d,string key) { object v; return d!=null && d.TryGetValue(key,out v)?v:null; }
    static void Assert(bool ok,string message) { if(!ok) throw new InvalidDataException(message); }
    static bool Allowed(string file) {
        return file=="plugin.json" || file=="style.css" || file=="layout.html" ||
               Regex.IsMatch(file,@"\A[A-Za-z0-9_-]{1,80}\.js\z");
    }
    static string Validate(Dict files) {
        Assert(files!=null && files.Count<=72,"仅支持最多 72 个平铺文件的界面插件。");
        int total=0;
        var names=new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach(var p in files) {
            Assert(Allowed(p.Key) && names.Add(p.Key) && p.Value is string,"包含不支持或重名的文件。");
            total+=Utf.GetByteCount((string)p.Value);
            Assert(total<=Budget,"项目超过助手的 256 KiB 限制。");
        }
        Assert(files.ContainsKey("main.js") && files.ContainsKey("plugin.json"),"根目录必须有 plugin.json 与 main.js。");
        var doc=Json.Deserialize<Dict>((string)files["plugin.json"]);
        var ext=Value(Value(doc,"extensions") as Dict,"local.rmt.workbench") as Dict;
        var frontend=Value(ext,"frontend") as Dict;
        Assert(frontend!=null && Value(ext,"runtimeService")==null && Value(ext,"workbench")==null && Value(frontend,"window")==null,"仅支持普通界面和独立工作区。");
        string id=Value(doc,"name") as string, version=Value(doc,"version") as string;
        Assert(id!=null && Regex.IsMatch(id,@"\A[a-z][a-z0-9_-]{0,62}\z"),"插件标识无效。");
        Assert(version!=null && Regex.IsMatch(version,@"\A(?:0|[1-9][0-9]{0,7})(?:\.(?:0|[1-9][0-9]{0,7})){2}\z"),"版本格式应为 1.0.0。");
        return id+"-"+version+".zip";
    }
    static Dict Import(string data) {
        Assert(data!=null && data.Length<=524288,"ZIP 文件超过 384 KiB。");
        var files=new Dict();
        int left=Budget;
        using(var zip=new ZipArchive(new MemoryStream(Convert.FromBase64String(data)),ZipArchiveMode.Read)) {
            Assert(zip.Entries.Count<=72,"文件过多。");
            foreach(var e in zip.Entries) {
                Assert(Allowed(e.FullName) && !files.ContainsKey(e.FullName),"不支持含目录、二进制或重名文件的包。");
                Assert(e.Length<=left,"解压内容超过 256 KiB。");
                byte[] dataBytes=new byte[(int)e.Length];
                using(var stream=e.Open()) {
                    int n=0;
                    while(n<dataBytes.Length) {
                        int count=stream.Read(dataBytes,n,dataBytes.Length-n);
                        Assert(count>0,"ZIP 文件内容不完整。"); n+=count;
                    }
                    Assert(stream.ReadByte()<0,"ZIP 文件长度不匹配。");
                }
                left-=dataBytes.Length;
                files.Add(e.FullName,Utf.GetString(dataBytes).TrimStart('\uFEFF'));
            }
        }
        Validate(files);
        return files;
    }
    static byte[] Archive(Dict files) {
        Validate(files);
        using(var buf=new MemoryStream()) {
            using(var zip=new ZipArchive(buf,ZipArchiveMode.Create,true)) {
                foreach(var p in files) {
                    var entry=zip.CreateEntry(p.Key,CompressionLevel.Optimal);
                    using(var output=entry.Open()) {
                        byte[] text=Utf.GetBytes((string)p.Value);
                        output.Write(text,0,text.Length);
                    }
                }
            }
            return buf.ToArray();
        }
    }
    static object Save(Dict files) {
        string name=Validate(files);
        byte[] bytes=Archive(files);
        // The host launches providers with a minimal environment. Shell components
        // expand SystemDrive when looking up caches. Keep their cwd away from
        // the installed package, whose exact contents are checked on startup.
        if(String.IsNullOrEmpty(Environment.GetEnvironmentVariable("SystemDrive"))) {
            string root=Path.GetPathRoot(Environment.SystemDirectory);
            Environment.SetEnvironmentVariable("SystemDrive",root.TrimEnd('\\'));
        }
        string work=Environment.GetEnvironmentVariable("PLUGIN_DATA");
        if(String.IsNullOrEmpty(work) || !Path.IsPathRooted(work) || !Directory.Exists(work))work=Path.GetTempPath();
        Environment.CurrentDirectory=Directory.Exists(work)?work:Environment.SystemDirectory;
        using(var dialog=new SaveFileDialog()) {
            dialog.InitialDirectory=Environment.GetFolderPath(Environment.SpecialFolder.MyDocuments);
            dialog.Title="插件开发助手 · 导出 ZIP";
            dialog.FileName=name; dialog.Filter="界面插件包 (*.zip)|*.zip";
            dialog.AddExtension=true; dialog.DefaultExt="zip";
            dialog.OverwritePrompt=false; dialog.CheckPathExists=true; dialog.RestoreDirectory=true;
            if(dialog.ShowDialog()!=DialogResult.OK)return new {cancelled=true};
            string dest=dialog.FileName;
            Assert(Path.GetExtension(dest).Equals(".zip",StringComparison.OrdinalIgnoreCase) && Path.GetFileName(dest).IndexOf(':')<0,"请选择 ZIP 文件名。");
            try {
                using(var output=new FileStream(dest,FileMode.CreateNew,FileAccess.Write,FileShare.None)) {
                    output.Write(bytes,0,bytes.Length);output.Flush(true);
                }
            } catch(IOException) {
                throw new InvalidDataException("无法新建文件。若同名 ZIP 已存在，请改名或升级插件版本后再导出。");
            }
            return new {path=dest,size=bytes.Length,count=files.Count};
        }
    }
    static void Reply(object value){Console.WriteLine(Json.Serialize(value));Console.Out.Flush();}
    [STAThread] static void Main(string[] args) {
#if TRIAL
        if(args.Length>1 && args[0]=="--trial"){TrialConsole(args);return;}
        try { Serve(args); } finally { StopTrial(); }
#else
        Serve(args);
#endif
    }
    static void Serve(string[] args) {
        if(args.Length!=1 || args[0]!="--serve")return;
        Console.InputEncoding=new UTF8Encoding(false);Console.OutputEncoding=new UTF8Encoding(false);
        string line=Console.ReadLine();
        if(line==null)return;
        var hello=Json.Deserialize<Dict>(line);
        if(!Object.Equals(Value(hello,"api"),1) || !Object.Equals(Value(hello,"service"),"studiozip"))return;
        Reply(new {op="ready",api=1,service="studiozip"});
        while((line=Console.ReadLine())!=null) {
            object id=null;
            try {
                var msg=Json.Deserialize<Dict>(line);
                if(msg.ContainsKey("shutdown"))return;
                id=Value(msg,"id"); if(id==null)continue;
                var p=Value(msg,"params") as Dict;
                string method=Value(msg,"method") as string;
                object value;
                switch(method) {
#if TRIAL
                    case "studiozip.trial": value=StartTrial(new[]{Archive(Value(p,"files") as Dict)});break;
                    case "studiozip.stop": StopTrial();value=true;break;
#endif
                    case "studiozip.pack": value=Save(Value(p,"files") as Dict); break;
                    case "studiozip.unpack": value=Import(Value(p,"data") as string); break;
                    case "studiozip.check": value=new {available=true}; break;
                    case "runtime.idle": value=true;break;
                    case "runtime.hide": case "runtime.background":value=null;break;
                    default: throw new InvalidDataException("不支持的打包操作。");
                }
                Reply(new {id=id,value=value});
            } catch(Exception ex) {
                if(id==null)return;
                var detail=ex is InvalidDataException || ex is UnauthorizedAccessException?ex.Message:"无法处理插件包，请检查清单、文件格式和保存位置。";
                Reply(new {id=id,error=new {code="service",detail=detail}});
            }
        }
    }
}
