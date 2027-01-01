// Parse and link only. Never evaluate project modules during inspection.
import {isBuiltin} from 'node:module'
import {SourceTextModule,SyntheticModule} from 'node:vm'
import {readFileSync} from 'node:fs'

const tool=process.argv[2]==='main.mjs'
const modules=new Map()
try{
  for(const [file,source] of Object.entries(JSON.parse(readFileSync(0,'utf8')))){
    try{modules.set('./'+file,new SourceTextModule(source,{identifier:file}))}
    catch(error){throw Error(file+' '+error.message)}
  }
  const entry=new SourceTextModule(tool?"import {activate} from './main.mjs'":"import {activate} from './main.js'")
  const resolve=async(name,ref)=>{
    if(tool&&name.startsWith('node:')&&isBuiltin(name)&&!modules.has(name)){
      const builtin=await import(name)
      modules.set(name,new SyntheticModule(Object.keys(builtin),()=>{}))
    }
    if(!modules.has(name))throw Error(ref.identifier+' 缺少 '+name+(tool?'，请把本地依赖合并到 main.mjs':'，请核对 frontend.modules'))
    return modules.get(name)
  }
  for(const mod of [entry,...modules.values()])if(mod.status==='unlinked')await mod.link(resolve)
}catch(error){
  console.error(error.message)
  process.exitCode=1
}
