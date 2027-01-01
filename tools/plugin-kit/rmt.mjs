import {lstatSync,mkdirSync,mkdtempSync,readdirSync,readFileSync,rmSync,writeFileSync} from 'node:fs'
import {spawn,spawnSync} from 'node:child_process'
import {catalog,failedInput,identity,outcome,sha256} from './agent.mjs'
import {randomUUID} from 'node:crypto'
import {createInterface} from 'node:readline'
import {fileURLToPath} from 'node:url'
import {tmpdir} from 'node:os'
import path from 'node:path'
import projects from './projects.mjs'
import {compareActions} from './actions.mjs'
import {check} from './check.mjs'
import {create,templates} from './templates.mjs'
import {zipFiles} from './zip.mjs'

const argv=process.argv.slice(2)
const machine=argv[0]==='--json'
if(machine)argv.shift()
let phase='arguments',project
function emit(data){
  process.exitCode=data.status==='unknown'?3:data.status==='blocked'?2:0
  console.log(JSON.stringify({command:['init','check','checkpoint','capabilities','compare-actions','pack','trial','docs'].includes(argv[0])?argv[0]:null,...data}))
}

function packageSnapshot(files,zip){
  const temp=mkdtempSync(path.join(tmpdir(),'rmt-package-'))
  try{
    for(const [name,data] of files){
      const bytes=name==='plugin.json'||name==='mcp.json'?new TextDecoder().decode(data):data
      writeFileSync(path.join(temp,name),bytes,{flag:'wx'})
    }
    zipFiles(temp,zip,[...files.keys()])
  }finally{
    rmSync(temp,{recursive:true,force:true})
  }
}

function checkpoint(source,{files,report,uiOnly}){
  if(!uiOnly||report.name!=='task-meter'||files.size!==2)return
  const exe=fileURLToPath(new URL('./checkpoint.exe',import.meta.url))
  if(process.platform!=='win32'||!lstatSync(exe,{throwIfNoEntry:false})?.isFile()||
    sha256(readFileSync(exe))!==readFileSync(new URL('./checkpoint.sha256',import.meta.url),'utf8'))return
  const input=JSON.stringify({folder:path.resolve(source),files:Object.fromEntries([...files].map(([k,v])=>[k,v.toString('utf8')]))})
  const result=spawnSync(exe,[],{input,encoding:'utf8',windowsHide:true,timeout:30000})
  if(result.status===0)return JSON.parse(result.stdout)
}

async function trial(sources){
  phase='runner'
  const exe=fileURLToPath(new URL('./trial.exe',import.meta.url))
  const unavailable='缺少已核验的 Windows 试运行工具。请使用完整开发工具包，仍可 check 和 pack。'
  if(process.platform!=='win32'||!lstatSync(exe,{throwIfNoEntry:false})?.isFile()||
    sha256(readFileSync(exe))!==readFileSync(new URL('./trial.sha256',import.meta.url),'utf8'))
    throw Error(unavailable)
  if(sources.length>8)throw Error('每次最多 8 个界面包')
  const temp=mkdtempSync(path.join(tmpdir(),'rmt-input-'))
  const inputs=sources.map((_,i)=>path.join(temp,i+'.zip'))
  const commands=createInterface({input:process.stdin})
  const lines=commands[Symbol.asyncIterator]()
  let child,done,replies,inputsInfo,attemptId
  try{
    const reload=async()=>{
      inputsInfo=[]
      let primary
      attemptId=randomUUID()
      phase='check'
      for(const [i,source] of sources.entries()){
        const stat=lstatSync(source)
        if(stat.isDirectory()){
          const checked=check(source)
          if(i===0)primary=checked
          const {files,uiOnly}=checked
          inputsInfo.push(identity(checked))
          if(machine&&catalog([checked]).plugins[0].status==='unauthorized'){
            phase='authorize'
            throw Error('超出试运行范围')
          }
          if(!uiOnly)throw Error('仅支持普通界面项目，不自动启动本机程序')
          phase='pack'
          packageSnapshot(files,inputs[i])
          phase='check'
        }else if(stat.isFile()&&/\.zip$/i.test(source)&&stat.size<=8*1024*1024){
          const bytes=readFileSync(source)
          inputsInfo.push({revision:sha256(bytes)})
          writeFileSync(inputs[i],bytes)
        }else throw Error('请选择项目目录或 8 MiB 以内的 ZIP')
      }
      phase='runner'
      if(!child){
        const env=Object.fromEntries(Object.entries(process.env).filter(([key])=>
          /^(SystemRoot|WINDIR|TEMP|TMP|ProgramFiles(\(x86\))?|SystemDrive|LOCALAPPDATA|APPDATA|USERPROFILE)$/i.test(key)))
        child=spawn(exe,['--trial',...inputs],{cwd:temp,env,windowsHide:true,stdio:['pipe','pipe',machine?'ignore':'inherit']})
        done=new Promise(resolve=>{
          child.on('error',e=>{if(!machine)console.error(e.message);commands.close();resolve(1)})
          child.on('exit',code=>{commands.close();resolve(code)})
        })
        child.stdin.on('error',()=>commands.close())
        if(machine)replies=createInterface({input:child.stdout})[Symbol.asyncIterator]()
        else child.stdout.pipe(process.stdout,{end:false})
      }
      child.stdin.write('run\n')
      if(machine){
        phase='response'
        const result=JSON.parse((await replies.next()).value)
        const receipt=outcome(result)
        if(receipt.status==='activated'&&primary?.report.name==='task-meter'){
          try{receipt.checkpoint=checkpoint(sources[0],primary)??null}
          catch{receipt.checkpoint=null}
        }
        emit({attemptId,inputs:inputsInfo,...receipt})
      }
    }
    if(!machine)console.log('真实试运行 · 仅允许工作区、临时存储和任务摘要。回车重载，q 退出。')
    while(true){
      try{await reload()}
      catch(error){
        if(!machine)console.error('检查受阻，未重载 · '+error.message)
        else{
          if(error.snapshot)inputsInfo.push(failedInput(error.snapshot))
          const unknown=phase==='response'
          emit({attemptId,inputs:inputsInfo,phase,status:unknown?'unknown':'blocked'})
          if(unknown)break
        }
      }
      const line=await lines.next()
      if(line.done||line.value.trim()==='q')break
    }
  }finally{
    commands.close()
    child?.stdin.end()
    if(done&&await done!==0){
      if(!machine)process.exitCode=1
      else if(process.exitCode!==3)emit({attemptId,phase:'shutdown',status:'unknown'})
    }
    rmSync(temp,{recursive:true,force:true})
  }
}

async function run([cmd,folder='.',...args]){
  if(cmd==='trial')return trial([folder,...args])
  if(cmd==='checkpoint'){
    phase='check'
    const checked=check(path.resolve(folder))
    project=identity(checked)
    phase='checkpoint'
    const point=checkpoint(folder,checked)
    if(!point)throw Error('无法保留检查点。请核对 Windows 完整工具包、双文件任务计数源码和目录变动。')
    return emit({status:'saved',project,checkpoint:point})
  }
  if(cmd==='compare-actions'){
    phase='check'
    if(args.length!==1)throw Error('请指定原工程和目标工程')
    const pair=[folder,args[0]].map(dir=>check(path.resolve(dir)))
    const [before,after]=pair.map(p=>JSON.parse(new TextDecoder().decode(p.files.get('plugin.json'))))
    const {sameContract,changes,lines}=compareActions(before,after)
    if(machine)return emit({status:'checked',projects:pair.map(identity),sameContract,changes,execution:'notRun'})
    return console.log(lines.join('\n'))
  }
  if(cmd==='capabilities'){
    phase='check'
    return emit({status:'checked',...catalog([folder,...args].map(source=>check(path.resolve(source))))})
  }
  const kind=args[0]??'tasks'
  const root=path.resolve(folder)
  if(cmd==='init'){
    phase='init'
    const template=templates.find(([key])=>key===kind)
    if(!template&&!Object.hasOwn(projects,kind))throw Error('模板可选 '+[...templates.map(t=>t[0]),...Object.keys(projects)].join(', '))
    mkdirSync(root,{recursive:true})
    if(readdirSync(root).length)throw Error('请使用空目录，打开已有项目请用 check')
    if(!template){
      for(const file of projects[kind]){
        const target=path.join(root,file)
        mkdirSync(path.dirname(target),{recursive:true})
        writeFileSync(target,readFileSync(new URL('./examples/'+kind+'/'+file,import.meta.url)),{flag:'wx'})
      }
      if(machine)return emit({status:'created',template:kind})
      if(kind==='typed')console.log('进入项目执行 npm ci --ignore-scripts 和 npm run build，再对 dist 运行 check、pack 或 trial。')
      return
    }
    for(const [name,data] of Object.entries(create(kind,template[3],template[1])))
      writeFileSync(path.join(root,name),data,{flag:'wx'})
    if(machine)return emit({status:'created',template:kind})
  }else if(cmd==='docs'){
    const lines=readFileSync(new URL('./README.md',import.meta.url),'utf8').split(/\r?\n/)
    const hits=lines.filter(line=>folder==='.'||line.toLowerCase().includes(folder.toLowerCase()))
    if(machine)return emit({status:'ok',hits})
    return console.log(hits.join('\n')||'没有匹配项，运行 docs 查看全部说明')
  }else if(!['check','pack'].includes(cmd)){
    if(machine)return emit({status:['help','--help'].includes(cmd)?'ok':'blocked',phase,commands:['init','check','checkpoint','capabilities','compare-actions','pack','trial','docs']})
    console.log('node rmt.mjs [--json] init [空目录] [tasks|counter|note|blank|typed|custom|tool|service-provider|service-client|action|action-alt] | check [目录] | checkpoint [目录] | capabilities [目录...] | compare-actions 原工程 目标工程 | pack [目录] | trial [目录或 ZIP] [测试依赖...] | docs [关键词]')
    if(cmd&&!['help','--help'].includes(cmd))process.exitCode=1
    return
  }
  phase='check'
  const checked=check(root)
  const {report,files,uiOnly,toolPack,servicePack}=checked
  project=identity(checked)
  if(machine&&cmd==='check')return emit({status:'checked',project,permissions:report.permissions,
    tools:report.tools.map(id=>({id,status:'unauthorized'})),macroActions:report.macroActions.map(id=>({id,status:'unauthorized'})),
    discovery:report.discovery?'unknown':undefined,
    contracts:report.contracts,execution:'notRun'})
  if(!machine)console.log(JSON.stringify({status:'结构检查通过，未运行',...report,files:uiOnly||toolPack||servicePack?[...files.keys()]:undefined},null,2))
  if(cmd!=='pack')return
  phase='pack'
  if(!uiOnly&&!toolPack&&!servicePack)throw Error('pack 支持普通界面插件、tool、action 和 service-provider 模板，不能省略其他入口打包')
  const zip=path.join(root,report.name+'-'+report.version+'.zip')
  packageSnapshot(files,zip)
  if(machine)return emit({status:'packed',project,file:path.basename(zip),sha256:sha256(readFileSync(zip))})
  console.log(zip)
}
try{await run(argv)}
catch(error){
  if(machine)emit({status:'blocked',phase,project:project??failedInput(error.snapshot)})
  else{console.error(error.message);process.exitCode=1}
}
