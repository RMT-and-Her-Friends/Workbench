using System;
using System.IO;
using System.Text;
using Dict=System.Collections.Generic.Dictionary<string,object>;

class CheckpointEntry {
    static int Main(){return StudioPackages.Checkpoint();}
}

partial class StudioPackages {
    public static int Checkpoint(){
        try{
            Console.SetIn(new StreamReader(Console.OpenStandardInput(),Utf));
            Console.SetOut(new StreamWriter(Console.OpenStandardOutput(),Utf){AutoFlush=true});
            var input=Json.Deserialize<Dict>(Console.ReadLine());
            var files=(Dict)input["files"];
            var state=Project(new Dict{{"folder",input["folder"]},{"action","keep"},{"revision",Revision(files)}});
            if(state.ContainsKey("conflict"))return 2;
            Reply(((System.Collections.IList)state["history"])[0]);
            return 0;
        }catch(Exception){return 2;}
    }
}
