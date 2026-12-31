// Parse and link only. Never evaluate project modules during inspection.
import {SourceTextModule} from 'node:vm'
import {readFileSync} from 'node:fs'

const modules=new Map()
try{
  for(const [file,source] of Object.entries(JSON.parse(readFileSync(0,'utf8')))){
    try{modules.set('./'+file,new SourceTextModule(source,{identifier:file}))}
    catch(error){throw Error(file+' '+error.message)}
  }
  const entry=new SourceTextModule("import {activate} from './main.js'")
  const resolve=(name,ref)=>{
    if(!modules.has(name))throw Error(ref.identifier+' 缺少 '+name+'，请核对 frontend.modules')
    return modules.get(name)
  }
  for(const mod of [entry,...modules.values()])if(mod.status==='unlinked')await mod.link(resolve)
}catch(error){
  console.error(error.message)
  process.exitCode=1
}
