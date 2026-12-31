import {lstatSync,mkdirSync,mkdtempSync,readdirSync,readFileSync,rmSync,writeFileSync} from 'node:fs'
import {spawn} from 'node:child_process'
import {createHash} from 'node:crypto'
import {createInterface} from 'node:readline'
import {fileURLToPath} from 'node:url'
import {tmpdir} from 'node:os'
import path from 'node:path'
import projects from './projects.mjs'
import {check} from './check.mjs'
import {create,templates} from './templates.mjs'
import {zipFiles} from './zip.mjs'

function packageSnapshot(files,zip){
  const temp=mkdtempSync(path.join(tmpdir(),'rmt-ui-'))
  try{
    for(const [name,data] of files)writeFileSync(path.join(temp,name),data,{flag:'wx'})
    zipFiles(temp,zip,[...files.keys()])
  }finally{
    rmSync(temp,{recursive:true,force:true})
  }
}

async function trial(sources){
  const exe=fileURLToPath(new URL('./trial.exe',import.meta.url))
  const unavailable='缺少已核验的 Windows 试运行工具。请使用完整开发工具包，仍可 check 和 pack。'
  if(process.platform!=='win32'||!lstatSync(exe,{throwIfNoEntry:false})?.isFile()||
    createHash('sha256').update(readFileSync(exe)).digest('hex')!==readFileSync(new URL('./trial.sha256',import.meta.url),'utf8'))
    throw Error(unavailable)
  if(sources.length>8)throw Error('每次最多 8 个界面包')
  const temp=mkdtempSync(path.join(tmpdir(),'rmt-input-'))
  const inputs=sources.map((_,i)=>path.join(temp,i+'.zip'))
  const commands=createInterface({input:process.stdin})
  let child,done
  try{
    const reload=async()=>{
      for(const [i,source] of sources.entries()){
        const stat=lstatSync(source)
        if(stat.isDirectory()){
          const {files,uiOnly}=check(source)
          if(!uiOnly)throw Error('仅支持普通界面项目，不自动启动本机程序')
          packageSnapshot(files,inputs[i])
        }else if(stat.isFile()&&/\.zip$/i.test(source)&&stat.size<=8*1024*1024){
          writeFileSync(inputs[i],readFileSync(source))
        }else throw Error('请选择项目目录或 8 MiB 以内的 ZIP')
      }
      if(!child){
        const env=Object.fromEntries(Object.entries(process.env).filter(([key])=>
          /^(SystemRoot|WINDIR|TEMP|TMP|ProgramFiles(\(x86\))?|SystemDrive|LOCALAPPDATA|APPDATA|USERPROFILE)$/i.test(key)))
        child=spawn(exe,['--trial',...inputs],{cwd:temp,env,windowsHide:true,stdio:['pipe','pipe','inherit']})
        done=new Promise(resolve=>{
          child.on('error',e=>{console.error(e.message);commands.close();resolve(1)})
          child.on('exit',code=>{commands.close();resolve(code)})
        })
        child.stdout.pipe(process.stdout,{end:false})
      }
      child.stdin.write('run\n')
    }
    console.log('真实试运行 · 仅允许工作区、临时存储和任务摘要。回车重载，q 退出。')
    const attempt=()=>reload().catch(error=>console.error('检查受阻，未重载 · '+error.message))
    await attempt()
    for await(const line of commands){
      if(line.trim()==='q')break
      await attempt()
    }
  }finally{
    commands.close()
    child?.stdin.end()
    if(done&&await done!==0)process.exitCode=1
    rmSync(temp,{recursive:true,force:true})
  }
}

async function run([cmd,folder='.',...args]){
  if(cmd==='trial')return trial([folder,...args])
  const kind=args[0]??'tasks'
  const root=path.resolve(folder)
  if(cmd==='init'){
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
      if(kind==='typed')console.log('进入项目执行 npm ci --ignore-scripts 和 npm run build，再对 dist 运行 check、pack 或 trial。')
      return
    }
    for(const [name,data] of Object.entries(create(kind,template[3],template[1])))
      writeFileSync(path.join(root,name),data,{flag:'wx'})
  }else if(cmd==='docs'){
    const lines=readFileSync(new URL('./README.md',import.meta.url),'utf8').split(/\r?\n/)
    const hits=lines.filter(line=>folder==='.'||line.toLowerCase().includes(folder.toLowerCase()))
    return console.log(hits.join('\n')||'没有匹配项，运行 docs 查看全部说明')
  }else if(!['check','pack'].includes(cmd)){
    console.log('node rmt.mjs init [空目录] [tasks|counter|note|blank|typed|custom] | check [目录] | pack [目录] | trial [目录或 ZIP] [测试依赖...] | docs [关键词]')
    if(cmd&&!['help','--help'].includes(cmd))process.exitCode=1
    return
  }
  const {report,files,uiOnly}=check(root)
  console.log(JSON.stringify({status:'结构检查通过，未运行',...report,files:uiOnly?[...files.keys()]:undefined},null,2))
  if(cmd!=='pack')return
  if(!uiOnly)throw Error('pack 仅支持普通界面插件，不能省略其他入口打包')
  const zip=path.join(root,report.name+'-'+report.version+'.zip')
  packageSnapshot(files,zip)
  console.log(zip)
}
try{await run(process.argv.slice(2))}
catch(error){console.error(error.message);process.exitCode=1}
