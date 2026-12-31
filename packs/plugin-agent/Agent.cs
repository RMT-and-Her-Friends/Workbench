using System;
using System.IO;
using System.Net;
using System.Text;
using System.Collections.Generic;
using Dict=System.Collections.Generic.Dictionary<string,object>;

[assembly: System.Runtime.Versioning.TargetFramework(".NETFramework,Version=v4.8")]

class AgentEntry {
    static void Main(string[] args) {
        if(args.Length==1 && args[0]=="--serve")StudioPackages.Agent();
    }
}

partial class StudioPackages {
    const string Instruction="为若梦兔任务计数插件设计显示。已有标题栏按钮、tasks.summary 订阅和可选 tasks.navigation v1。"+
        "只返回 JSON 对象，例如 {\"kind\":\"tasks\",\"format\":\"进行中 {count}\",\"hideIdle\":false}。"+
        "format 最多60字符且包含一个 {count}。根据上版和本次需求选择格式。"+
        "遇到重大取舍、额外权限、敏感数据、付费操作或不支持的功能，只返回 {\"ask\":\"需要用户决定的事项及影响\"}。不要返回代码。";

    static object Plan(Dict p) {
        Uri url;
        if(!Uri.TryCreate(Value(p,"endpoint") as string,UriKind.Absolute,out url)||
            (url.Scheme!="https"&&!(url.Scheme=="http"&&(url.Host=="127.0.0.1"||url.Host=="localhost"||url.Host=="[::1]")))||
            url.UserInfo!=""||url.Query!=""||url.Fragment!="")
            return new {error="请使用 HTTPS 或本机 HTTP 完整地址，地址中不能带凭据、查询或片段。"};
        var body=Utf.GetBytes(Json.Serialize(new {
            model=Value(p,"model"),messages=new[]{
                new {role="system",content=Instruction},
                new {role="user",content=Json.Serialize(new {previous=Value(p,"previous"),request=Value(p,"prompt")})}
            }
        }));
        ServicePointManager.SecurityProtocol=SecurityProtocolType.SystemDefault;
        var req=(HttpWebRequest)WebRequest.Create(url);
        req.Method="POST";
        req.ContentType="application/json; charset=utf-8";
        req.AllowAutoRedirect=false;
        req.Timeout=35000;
        req.ReadWriteTimeout=10000;
        if(url.IsLoopback)req.Proxy=null;
        string key=Value(p,"key") as string;
        if(!String.IsNullOrEmpty(key))req.Headers[HttpRequestHeader.Authorization]="Bearer "+key;
        req.ContentLength=body.Length;
        try {
            using(var stream=req.GetRequestStream())stream.Write(body,0,body.Length);
            using(var response=(HttpWebResponse)req.GetResponse()) {
                if(response.StatusCode!=HttpStatusCode.OK)return new {error="模型接口未返回成功，不跟随重定向。"};
                using(var input=response.GetResponseStream())
                using(var buf=new MemoryStream()) {
                    byte[] chunk=new byte[4096];
                    int count;
                    while((count=input.Read(chunk,0,chunk.Length))>0){
                        if(buf.Length+count>65536)return new {error="模型回复超过 64 KiB。"};
                        buf.Write(chunk,0,count);
                    }
                    var data=Json.Deserialize<Dict>(Utf.GetString(buf.ToArray()));
                    var choices=(System.Collections.IList)data["choices"];
                    var msg=(Dict)((Dict)choices[0])["message"];
                    return new {plan=Json.Deserialize<Dict>((string)msg["content"])};
                }
            }
        } catch(WebException e) {
            using(var response=e.Response as HttpWebResponse) {
                return new {error=response==null?"模型连接失败或超时，请检查服务和网络。":
                    "模型不可用，HTTP "+(int)response.StatusCode+"。请核对地址、模型、密钥和额度。"};
            }
        } catch(Exception) { return new {error="模型返回格式错误，需要 Chat Completions 和 JSON 显示方案。"}; }
    }

    static object Build(Dict files) {
        Meter(files);
        string folder=Path.Combine(LocalRoot(),"RMT-Projects","meter-"+Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(folder);
        foreach(string file in Sources) {
            using(var output=new FileStream(Path.Combine(folder,file),FileMode.CreateNew))
            using(var writer=new StreamWriter(output,Utf))writer.Write((string)files[file]);
        }
        return Continue(new Dict{{"folder",folder},{"action","keep"},{"revision",Revision(files)}});
    }

    static object Continue(Dict p){
        var state=Project(p);
        string action=(string)p["action"];
        if(state.ContainsKey("conflict")||action=="open"||action=="compare")return state;
        var files=PackageFiles((Dict)state["files"]);
        var bytes=Archive(files);
        string folder=(string)state["folder"];
        string zip=Path.Combine(folder,Validate(files));
        if(File.Exists(zip))zip=Path.Combine(folder,Path.GetFileNameWithoutExtension(zip)+"-"+Guid.NewGuid().ToString("N")+".zip");
        using(var output=new FileStream(zip,FileMode.CreateNew))output.Write(bytes,0,bytes.Length);
        state["zip"]=zip;
        try { state["trial"]=StartTrial(new[]{bytes}); }
        catch(Exception) { /* Keep source and ZIP available without WebView2. */ }
        return state;
    }

    public static void Agent() {
        Console.SetIn(new StreamReader(Console.OpenStandardInput(),Utf));
        Console.SetOut(new StreamWriter(Console.OpenStandardOutput(),Utf){AutoFlush=true});
        var hello=Json.Deserialize<Dict>(Console.ReadLine());
        if(!Object.Equals(Value(hello,"api"),1)||!Object.Equals(Value(hello,"service"),"pluginagent"))return;
        Reply(new {op="ready",api=1,service="pluginagent"});
        try {
            string line;
            while((line=Console.ReadLine())!=null){
                var msg=Json.Deserialize<Dict>(line);
                if(msg.ContainsKey("shutdown"))return;
                var id=Value(msg,"id");
                if(id==null)continue;
                var p=Value(msg,"params") as Dict;
                object value;
                try {
                    switch(Value(msg,"method") as string){
                        case "pluginagent.project": value=Continue(p);break;
                        case "pluginagent.plan": value=Plan(p);break;
                        case "pluginagent.build": value=Build(Value(p,"files") as Dict);break;
                        case "pluginagent.stop": StopTrial();value=true;break;
                        case "runtime.idle": value=child==null;break;
                        case "runtime.hide": case "runtime.background": value=null;break;
                        default: throw new InvalidDataException();
                    }
                } catch(InvalidDataException e) {
                    value=new {error=e.Message};
                } catch(Exception) {
                    Reply(new {id=id,error=new {code="service",detail="请检查项目文件、磁盘和试运行环境。"}});
                    continue;
                }
                Reply(new {id=id,value=value});
            }
        } finally { StopTrial(); }
    }
}
