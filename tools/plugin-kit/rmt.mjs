import {mkdirSync,mkdtempSync,readdirSync,readFileSync,rmSync,writeFileSync} from 'node:fs'
import {tmpdir} from 'node:os'
import path from 'node:path'
import {check} from './check.mjs'
import {create,templates} from './templates.mjs'
import {zipFiles} from './zip.mjs'

function run([cmd,folder='.',kind='tasks']){
  const root=path.resolve(folder)
  if(cmd==='init'){
    const template=templates.find(([key])=>key===kind)
    if(!template)throw Error('模板可选 '+templates.map(t=>t[0]).join(', '))
    mkdirSync(root,{recursive:true})
    if(readdirSync(root).length)throw Error('请使用空目录，打开已有项目请用 check')
    for(const [name,data] of Object.entries(create(kind,template[3],template[1])))
      writeFileSync(path.join(root,name),data,{flag:'wx'})
  }else if(cmd==='docs'){
    const lines=readFileSync(new URL('./README.md',import.meta.url),'utf8').split(/\r?\n/)
    const hits=lines.filter(line=>folder==='.'||line.toLowerCase().includes(folder.toLowerCase()))
    return console.log(hits.join('\n')||'没有匹配项，运行 docs 查看全部说明')
  }else if(!['check','pack'].includes(cmd)){
    console.log('node rmt.mjs init [空目录] [tasks|counter|note|blank] | check [目录] | pack [目录] | docs [关键词]')
    if(cmd&&!['help','--help'].includes(cmd))process.exitCode=1
    return
  }
  const {report,files,uiOnly}=check(root)
  console.log(JSON.stringify({status:'结构检查通过，未运行',...report,files:uiOnly?[...files.keys()]:undefined},null,2))
  if(cmd!=='pack')return
  if(!uiOnly)throw Error('pack 仅支持普通界面插件，不能省略其他入口打包')
  const zip=path.join(root,report.name+'-'+report.version+'.zip')
  const temp=mkdtempSync(path.join(tmpdir(),'rmt-ui-'))
  try{
    for(const [name,data] of files)writeFileSync(path.join(temp,name),data,{flag:'wx'})
    zipFiles(temp,zip,[...files.keys()])
    console.log(zip)
  }finally{
    rmSync(temp,{recursive:true,force:true})
  }
}
try{run(process.argv.slice(2))}
catch(error){console.error(error.message);process.exitCode=1}
