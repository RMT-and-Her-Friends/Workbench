using System;
using System.IO;
using System.Diagnostics;
using System.Text;
using System.Text.RegularExpressions;
using System.Security.Cryptography;
using System.Collections.Generic;
using Dict=System.Collections.Generic.Dictionary<string,object>;

partial class StudioPackages {
    static readonly string[] Sources={"plugin.json","main.js"};
    static string Hash(string text){
        using(var h=SHA256.Create())return BitConverter.ToString(h.ComputeHash(Utf.GetBytes(text))).Replace("-","").ToLowerInvariant();
    }
    static string Revision(Dict files){
        return Hash("[[\"main.js\",\""+Hash((string)files["main.js"])+"\"],[\"plugin.json\",\""+
            Hash((string)files["plugin.json"])+"\"]]");
    }
    static string LocalRoot(){
        string path=Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        Assert(Path.IsPathRooted(path),"没有本地资料目录");
        return path;
    }
    static void Ordinary(FileSystemInfo item){
        Assert(item.Exists&&(item.Attributes&FileAttributes.ReparsePoint)==0,"只接续本地普通目录和文件。");
    }
    static string SourceFolder(string value){
        Assert(value!=null&&Regex.IsMatch(value,@"^[A-Za-z]:\\")&&value.IndexOf(':',2)<0&&
            value==Path.GetFullPath(value)&&value.Length<=180,"请填写本地项目的完整目录。");
        var dir=new DirectoryInfo(value);
        for(var d=dir;d!=null;d=d.Parent){
            Ordinary(d);
            Assert(!d.Name.Equals("plugins",StringComparison.OrdinalIgnoreCase)&&!d.Name.Equals(".git",StringComparison.OrdinalIgnoreCase),
                "请使用独立源码目录，不要选择安装目录或 Git 数据。");
        }
        Assert(dir.Parent!=null,"请指定项目目录。");
        return dir.FullName.TrimEnd('\\');
    }
    static string ReadText(string file,int limit){
        var info=new FileInfo(file);
        Ordinary(info);
        Assert(info.Length<=limit,"文件过大。");
        return Utf.GetString(File.ReadAllBytes(file));
    }
    // Only the parser and ZIP need a BOM-free manifest. Snapshots retain
    // the exact source, including the editor's UTF-8 preamble.
    static Dict PackageFiles(Dict files){
        var copy=new Dict(files);
        string text=(string)files["plugin.json"];
        if(text.Length>0&&text[0]=='\uFEFF')copy["plugin.json"]=text.Substring(1);
        return copy;
    }
    static void Meter(Dict files){
        files=PackageFiles(files);
        string name=Validate(files);
        var doc=Json.Deserialize<Dict>((string)files["plugin.json"]);
        var ext=(Dict)((Dict)doc["extensions"])["local.rmt.workbench"];
        var front=(Dict)ext["frontend"];
        var modules=Value(front,"modules") as System.Collections.IList;
        var perms=Value(front,"permissions") as System.Collections.IList;
        Assert(files.Count==2&&name.StartsWith("task-meter-",StringComparison.Ordinal)&&
            (string)doc["name"]=="task-meter"&&Value(front,"layout")==null&&
            (modules==null||modules.Count==0)&&perms!=null&&perms.Count==1&&
            Object.Equals(perms[0],"tasks.summary"),"只支持仅申请任务摘要的双文件 task-meter 项目。");
    }
    static Dict ReadMeter(string folder){
        var files=new Dict();
        foreach(string name in Sources)files[name]=ReadText(Path.Combine(folder,name),Budget);
        Meter(files);
        return files;
    }

    // The project may itself be a Git checkout. Never use its hooks, config,
    // index or branches. Feed only the two explicit UTF-8 blobs to fast-import.
    static string Git(string repo,string args,string input){
        string programs=Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles);
        if(!Path.IsPathRooted(programs))throw new IOException();
        string exe=Path.Combine(programs,"Git","cmd","git.exe");
        var info=new ProcessStartInfo(exe,"-c core.hooksPath=NUL "+args){
            UseShellExecute=false,WorkingDirectory=repo,CreateNoWindow=true,
            RedirectStandardInput=true,RedirectStandardOutput=true,RedirectStandardError=true
        };
        info.EnvironmentVariables.Clear();
        foreach(string key in new[]{"SystemRoot","TEMP","TMP"})info.EnvironmentVariables[key]=Environment.GetEnvironmentVariable(key);
        info.EnvironmentVariables["GIT_CONFIG_NOSYSTEM"]="1";
        info.EnvironmentVariables["GIT_CONFIG_GLOBAL"]="NUL";
        using(var p=Process.Start(info)){
            var output=p.StandardOutput.ReadToEndAsync();
            p.StandardError.ReadToEndAsync();
            byte[] bytes=Utf.GetBytes(input);
            p.StandardInput.BaseStream.Write(bytes,0,bytes.Length);
            p.StandardInput.Close();
            if(!p.WaitForExit(6000)){p.Kill();throw new IOException();}
            if(p.ExitCode!=0)throw new IOException();
            return output.Result.Trim();
        }
    }
    static string Commit(string history,Dict files){
        string repo=Path.Combine(history,"history.git");
        if(!File.Exists(Path.Combine(repo,"HEAD"))){
            Directory.CreateDirectory(repo);
            Git(repo,"init --bare --template= --quiet .","");
        }
        string branch="refs/heads/checkpoints";
        string stream="commit "+branch+"\ncommitter Workbench <local@invalid> "+
            DateTimeOffset.UtcNow.ToUnixTimeSeconds()+" +0000\ndata 10\ncheckpoint\n";
        if(File.Exists(Path.Combine(repo,"refs","heads","checkpoints")))stream+="from "+branch+"^0\n";
        foreach(string name in Sources){
            string source=(string)files[name];
            stream+="M 100644 inline "+name+"\ndata "+Utf.GetByteCount(source)+"\n"+source+"\n";
        }
        Git(repo,"fast-import --quiet --done",stream+"\ndone\n");
        return Git(repo,"rev-parse "+branch,"");
    }
    static string[] History(string root){
        string[] entries=Directory.GetFiles(root,"*.json");
        Array.Sort(entries,StringComparer.Ordinal);
        Array.Reverse(entries);
        return entries;
    }
    static Dict Snapshot(string file){
        var item=Json.Deserialize<Dict>(ReadText(file,2000000));
        var files=(Dict)item["files"];
        Meter(files);
        Assert((string)item["revision"]==Revision(files),"检查点内容已变化。");
        return item;
    }
    static void Remember(string root,Dict files){
        string revision=Revision(files);
        var entries=History(root);
        if(entries.Length>0&&(string)Snapshot(entries[0])["revision"]==revision)return;
        string commit=null;
        try {commit=Commit(root,files);}
        catch(Exception){ /* A Git installation is optional. Keep a local snapshot too. */ }
        string id=DateTime.UtcNow.ToString("yyyyMMdd-HHmmss-fffffff")+"-"+Guid.NewGuid().ToString("N");
        string dest=Path.Combine(root,id+".json");
        File.WriteAllText(dest+".tmp",Json.Serialize(new {revision=revision,files=files,commit=commit}),Utf);
        File.Move(dest+".tmp",dest);
    }
    static Dict State(string root,string folder,Dict files){
        var items=new List<object>();
        string latest=null;
        foreach(string file in History(root)){
            var item=Snapshot(file);
            if(latest==null)latest=(string)item["revision"];
            items.Add(new {id=Path.GetFileNameWithoutExtension(file),revision=item["revision"],commit=item["commit"]});
            if(items.Count==50)break;
        }
        string revision=Revision(files);
        return new Dict{{"folder",folder},{"files",files},{"revision",revision},{"history",items},{"dirty",latest!=revision}};
    }
    static void Replace(string folder,Dict before,Dict after){
        // A concurrent edit must survive even if it lands between validation
        // and replacement. Keep the displaced bytes until both files match.
        var backups=new Dictionary<string,string>();
        try{
            foreach(string name in Sources){
                if(Object.Equals(before[name],after[name]))continue;
                string file=Path.Combine(folder,name);
                string backup=file+"."+Guid.NewGuid().ToString("N")+".bak";
                File.WriteAllText(backup+".tmp",(string)after[name],Utf);
                File.Replace(backup+".tmp",file,backup);
                backups[file]=backup;
                Assert(ReadText(backup,Budget)==(string)before[name],"文件已被修改。");
            }
            Assert(Revision(ReadMeter(folder))==Revision(after),"源码发生冲突。");
        }catch{
            foreach(var pair in backups){
                if(ReadText(pair.Key,Budget)==(string)after[Path.GetFileName(pair.Key)])
                    File.Replace(pair.Value,pair.Key,null);
            }
            throw new InvalidDataException("源码发生冲突，请重新打开目录并核对原件和备份。");
        }
        foreach(string backup in backups.Values)File.Delete(backup);
    }
    static Dict Project(Dict p){
        string folder=SourceFolder(Value(p,"folder") as string);
        string action=Value(p,"action") as string;
        string root=Path.Combine(LocalRoot(),"RMT-Checkpoints",Hash(folder.ToUpperInvariant()));
        Directory.CreateDirectory(root);
        using(var guard=new FileStream(Path.Combine(root,"lock"),FileMode.OpenOrCreate,FileAccess.Write,FileShare.None)){
            var files=ReadMeter(folder);
            var state=State(root,folder,files);
            if(action=="open")return state;
            if(!Object.Equals(Value(p,"revision"),state["revision"])){
                state["conflict"]=true;
                return state;
            }
            Dict next=files;
            if(action=="compare"||action=="restore"){
                string id=Value(p,"id") as string;
                Assert(id!=null&&Regex.IsMatch(id,@"\A[0-9a-f-]{56}\z"),"检查点编号无效。");
                next=(Dict)Snapshot(Path.Combine(root,id+".json"))["files"];
                if(action=="compare"){state["target"]=next;return state;}
                Assert(Revision(next)==Value(p,"target") as string,"请重新比较检查点。");
            }else if(action=="save"){
                next=Value(p,"files") as Dict;
                Meter(next);
            }else Assert(action=="keep","不支持的项目操作。");
            if(action!="keep"&&(bool)state["dirty"]){
                state["conflict"]=true;
                return state;
            }
            Remember(root,files);
            if(Revision(files)!=Revision(next)){
                Replace(folder,files,next);
                Remember(root,next);
            }
            return State(root,folder,next);
        }
    }
}
