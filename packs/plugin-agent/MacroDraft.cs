using System;
using System.Runtime.Caching;
using System.Text.RegularExpressions;
using Dict=System.Collections.Generic.Dictionary<string,object>;

partial class StudioPackages {
    const string MacroInstruction="仅为本机文件归档拟定宏名和触发建议。只返回 JSON 对象，name 是简短名称，time 是每天的 HH:mm，手动时为空字符串。不得提供路径、工具、授权或执行指令。不支持的需求返回空对象。";
    const string TimePattern=@"(?:[01][0-9]|2[0-3]):[0-5][0-9]";

    static bool ReviewLine(string text,int limit) {
        return !String.IsNullOrWhiteSpace(text)&&text.Length<=limit&&
            !Regex.IsMatch(text,@"[\p{Cc}\p{Cf}\u2028\u2029]");
    }

    static string MacroPrompt(Dict p) {
        string prompt=Value(p,"prompt") as string;
        Assert(ReviewLine(prompt,160),"请用不超过 160 字的一行文字描述归档需求。");
        return prompt;
    }

    static object MacroDraft(Dict p) {
        string prompt=MacroPrompt(p);
        Assert(p.Count==1&&prompt.Contains("归档")&&!Regex.IsMatch(prompt,"不要|禁止|取消|删除|上传|压缩"),
            "本机草稿仅支持文件归档，请在编辑器里另行选择来源和目标。");
        bool daily=Regex.IsMatch(prompt,"每天|每日");
        var times=Regex.Matches(prompt,@"(?<![0-9:])"+TimePattern+@"(?![0-9:])");
        Assert(!Regex.IsMatch(prompt,"每周|每月|每年|每小时|工作日|周末|间隔|[0-9]点")&&
            (daily?times.Count==1&&!prompt.Contains("手动"):!Regex.IsMatch(prompt,@"[:：]|定时|自动")),
            "请选择手动归档，或给出一个每天执行的时间，例如「每天 20:00 归档」。");
        return new {plan=new {name=prompt.Contains("下载")?"下载文件归档":"文件归档",time=daily?times[0].Value:""}};
    }

    static object MacroExplain(Dict p) {
        string advice;
        Assert(p!=null&&p.Count==1,"仅接受待解释的步骤状态。");
        switch(Value(p,"state") as string) {
            case "blocked": advice="工具已禁用。请核对该步骤的工具及提供方，确认是否需要它，或改用可用工具。不会自动启用或重试。";break;
            case "disabled": advice="插件已停用。请先核对插件来源和版本，再决定是否启用并重新检查依赖。";break;
            case "unknown": advice="结果未知。先核对原运行记录、回执和目标是否已发生变化，避免重复执行。不要直接重试。";break;
            case "changed": advice="工具定义已变化。请比较原参数和当前定义，核对目标及影响后再决定是否重新绑定。";break;
            case "failed": advice="请查看失败步骤的参数、依赖和原运行记录。核对已产生的影响后再决定如何修正。";break;
            default: return new {error="没有此步骤状态的建议。"};
        }
        return new {advice};
    }

    // Keep at most the latest immutable request for each host-issued page scope.
    // No prompt, key or response is persisted with the Agent project.
    sealed class Proposal {
        internal readonly string Ticket=Guid.NewGuid().ToString("N");
        internal readonly Uri Endpoint;
        internal readonly string Model,Key,Prompt;

        internal Proposal(Dict p) {
            Endpoint=ModelEndpoint(p);
            Prompt=MacroPrompt(p);
            Model=Value(p,"model") as string;
            Key=p.ContainsKey("key")?p["key"] as string:"";
            Assert(p.Count==(p.ContainsKey("key")?4:3)&&ReviewLine(Endpoint.AbsoluteUri,160)&&ReviewLine(Model,100),
                "请核对模型地址和名称，地址最多 160 字，名称最多 100 字。");
            Assert(Key!=null&&Key.Length<=4096&&!Regex.IsMatch(Key,@"[^\x21-\x7e]"),"本次密钥格式无效。");
            Assert(Key.Length==0||!Endpoint.AbsoluteUri.Contains(Key)&&!Model.Contains(Key)&&!Prompt.Contains(Key),
                "请勿在接收方、模型名或需求中填写密钥。");
        }

        internal string[] Summary() {
            return new[]{"接收方　"+Endpoint.AbsoluteUri,"模型　"+Model,
                Key.Length==0?"鉴权　无":"鉴权　使用本次填写的密钥（Bearer）",
                "需求　"+Prompt,"固定说明　"+MacroInstruction};
        }

        internal object Accept(Dict plan) {
            string name=Value(plan,"name") as string,time=Value(plan,"time") as string;
            if(plan==null||plan.Count!=2||name==null||name!=name.Trim()||
                !Regex.IsMatch(name,@"\A[\p{L}\p{Nd} _-]{1,60}\z")||
                time==null||time!=""&&!Regex.IsMatch(time,@"\A"+TimePattern+@"\z")||
                Key.Length!=0&&name.Contains(Key))
                return new {error="未获得有效的归档建议。只接受宏名和每天的 HH:mm 时间，手动时留空。"};
            return new {plan=new {name,time}};
        }
    }

    static void RequirePage(string scope) {
        Assert(scope!=null&&Regex.IsMatch(scope,@"\A[a-f0-9]{64}\z"),"请从当前工作区重新核对。");
    }

    static object MacroPreview(Dict p,string scope) {
        RequirePage(scope);
        var proposal=new Proposal(p);
        MemoryCache.Default.Set(scope,proposal,DateTimeOffset.UtcNow.AddMinutes(3));
        return new {review=new {ticket=proposal.Ticket,summary=proposal.Summary()}};
    }

    static object ConsumePreview(Dict p,string scope,bool send) {
        RequirePage(scope);
        var pending=MemoryCache.Default;
        var proposal=pending.Get(scope) as Proposal;
        Assert(proposal!=null&&p!=null&&p.Count==1&&proposal.Ticket==Value(p,"ticket") as string&&
            Object.ReferenceEquals(pending.Remove(scope),proposal),"本次预览已失效，请重新核对。");
        if(!send)return true;
        return Chat(proposal.Endpoint,proposal.Model,proposal.Key,MacroInstruction,proposal.Prompt,proposal.Accept);
    }
}
