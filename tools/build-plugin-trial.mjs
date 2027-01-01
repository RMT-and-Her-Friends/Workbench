import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {copyFileSync,mkdirSync,readFileSync,writeFileSync} from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {workspaceAssets} from './build/workspace-assets.mjs'
import {packageUI} from './stage-plugins.mjs'
import {machine,runtimeFiles} from './build/windows-runtime.mjs'
import {zipFiles} from './plugin-kit/zip.mjs'
import {contractDigest} from '../sdk/service.mjs'

if(process.platform!=='win32')throw Error('真实试运行需要 Windows 和 WebView2')
const root=fileURLToPath(new URL('../',import.meta.url))
const target=path.resolve(root,process.env.CARGO_TARGET_DIR||'target')
const output=path.join(target,'plugin-trial')
const studio=path.join(root,'packs/plugin-studio')
const work=path.join(output,'kit')
const bin=path.join(work,'bin')
mkdirSync(bin,{recursive:true})
const inventory={}
const shell=packageUI(path.join(root,'tools/trial-shell'),work,
  {name:'trial-shell',files:['plugin.json','index.html'],inventory})
const manifest=path.join(work,'distribution.json')
const options={cwd:root,windowsHide:true,stdio:'inherit'}
const cargo=process.env.CARGO||'cargo'
const metadata=JSON.parse(execFileSync(cargo,['metadata','--locked','--no-deps','--format-version','1'],{cwd:root}))
const host=metadata.packages.find(p=>p.name==='rmt-workbench').version
writeFileSync(manifest,JSON.stringify({schema:1,host,os:'windows',pluginTrial:true,plugins:{},
  workbench:{name:'trial-shell',...inventory['trial-shell']}}))
execFileSync(cargo,['build','--locked','--profile','plugin-trial','-p','rmt-workbench','--bin','rmt-workbench'],
  {...options,env:{...process.env,RMT_DISTRIBUTION_MANIFEST:manifest}})
const exe=path.join(output,'rmt-workbench.exe')
const resources=[exe,path.join(work,shell),...runtimeFiles(machine(exe))]
const runner=path.join(bin,'packager.exe')
function compile(targetFile,extra=[]){
  execFileSync(path.join(process.env.SystemRoot,'Microsoft.NET/Framework64/v4.0.30319/csc.exe'),
  ['/nologo','/target:exe','/utf8output','/codepage:65001','/define:TRIAL','/r:System.Web.Extensions.dll',
   '/r:System.IO.Compression.dll','/r:System.Windows.Forms.dll','/r:System.Drawing.dll','/out:'+targetFile,...extra,
   ...resources.map(f=>'/resource:'+f+','+path.basename(f)),path.join(studio,'StudioPackages.cs'),path.join(studio,'Trial.cs')],options)
}
compile(runner)
const doc=JSON.parse(readFileSync(path.join(studio,'plugin.json')))
const files=['plugin.json','main.js','layout.html','style.css',...doc.extensions['local.rmt.workbench'].frontend.modules]
for(const file of files)copyFileSync(path.join(studio,file),path.join(work,file))
const dist=path.join(root,'dist')
mkdirSync(dist,{recursive:true})
zipFiles(work,path.join(dist,'plugin-studio-'+doc.version+'.zip'),[...files,'bin/packager.exe'])
const agent=path.join(root,'packs/plugin-agent')
const project=path.join(output,'agent')
mkdirSync(path.join(project,'bin'),{recursive:true})
const manifestAgent=JSON.parse(readFileSync(path.join(agent,'plugin.json')))
const contract=manifestAgent.extensions['local.rmt.workbench'].runtimeService.contract
const registration=path.join(output,'AgentContract.cs')
writeFileSync(registration,'partial class StudioPackages { const string AgentDigest="'+contractDigest(contract)+'"; }\n')
compile(path.join(project,'bin/agent.exe'),['/main:AgentEntry','/r:System.Runtime.Caching.dll',registration,
  path.join(agent,'Agent.cs'),path.join(agent,'MacroDraft.cs'),path.join(agent,'Projects.cs')])
const sources=['plugin.json','layout.html','style.css','main.js',...manifestAgent.extensions['local.rmt.workbench'].frontend.modules]
const shared=workspaceAssets(agent,manifestAgent.extensions['local.rmt.workbench'].frontend)
for(const file of sources)writeFileSync(path.join(project,file),shared.get(file)??readFileSync(path.join(agent,file)))
zipFiles(project,path.join(dist,'plugin-agent-'+manifestAgent.version+'.zip'),[...sources,'bin/agent.exe'])
const checkpoint=path.join(bin,'checkpoint.exe')
execFileSync(path.join(process.env.SystemRoot,'Microsoft.NET/Framework64/v4.0.30319/csc.exe'),
  ['/nologo','/target:exe','/utf8output','/codepage:65001','/r:System.Web.Extensions.dll',
   '/r:System.IO.Compression.dll','/r:System.Windows.Forms.dll','/r:System.Drawing.dll','/out:'+checkpoint,
   '/main:CheckpointEntry',path.join(agent,'Projects.cs'),path.join(studio,'StudioPackages.cs'),
   path.join(root,'tools/plugin-kit/Checkpoint.cs')],options)
execFileSync(process.execPath,['tools/build-plugin-kit.mjs','--trial',runner,
  createHash('sha256').update(readFileSync(runner)).digest('hex'),checkpoint,createHash('sha256').update(readFileSync(checkpoint)).digest('hex')],options)
